use crate::{
    config::normalize_adaptive,
    diagnostics::{
        cpu_levels, current_limit, gpu_busy, near_thermal_limit, percent, positive, power_limit,
    },
};
use ryzentunerz_common::{
    AdaptiveConfig, AdaptiveDecisionEntry, AdaptiveState, AdaptiveStrategy,
    AdvancedProcessorPowerRequest, HardwareInfo, PowerState, ProcessorBoostMode, TelemetrySnapshot,
    TuningParams, WorkloadClass,
};
use std::{collections::VecDeque, ops::Deref};

#[derive(Clone, Debug)]
pub struct AdaptiveAdjustment {
    pub decision: AdaptiveDecisionEntry,
    pub stapm_mw: Option<u32>,
    pub windows: AdvancedProcessorPowerRequest,
}

impl Deref for AdaptiveAdjustment {
    type Target = AdaptiveDecisionEntry;

    fn deref(&self) -> &Self::Target {
        &self.decision
    }
}

#[derive(Default)]
struct Signals {
    cpu_avg: Option<f32>,
    cpu_peak: Option<f32>,
    cpu_clock: Option<f32>,
    cpu_peak_clock: Option<f32>,
    igpu: Option<f32>,
    igpu_clock: Option<f32>,
    dgpu: Option<f32>,
    gpu_busy: Option<f32>,
    power: Option<f32>,
    package_power: Option<f32>,
    current: Option<f32>,
    memory: Option<f32>,
    frame: Option<f32>,
}

fn smooth(previous: &mut Option<f32>, value: Option<f32>, alpha: f32) {
    *previous = value.map(|value| previous.map_or(value, |old| old + alpha * (value - old)));
}

impl Signals {
    fn sample(&mut self, t: &TelemetrySnapshot, alpha: f32) {
        let (peak, avg) = cpu_levels(t);
        let frame = t
            .frametime_ms
            .filter(|v| positive(*v))
            .or_else(|| t.fps.filter(|v| positive(*v)).map(|fps| 1000. / fps));
        let valid = |value: Option<f32>| value.filter(|v| positive(*v));
        for (previous, value) in [
            (
                &mut self.cpu_avg,
                avg.or_else(|| percent(t.cpu_util_percent)),
            ),
            (&mut self.cpu_peak, peak),
            (&mut self.cpu_clock, valid(t.core_avg_clk_mhz)),
            (&mut self.cpu_peak_clock, valid(t.core_max_clk_mhz)),
            (&mut self.igpu, t.igpu_util_percent.and_then(percent)),
            (&mut self.igpu_clock, valid(t.igpu_clk_mhz)),
            (&mut self.dgpu, t.dgpu_util_percent.and_then(percent)),
            (&mut self.gpu_busy, gpu_busy(t, frame)),
            (&mut self.power, power_limit(t)),
            (&mut self.package_power, valid(t.socket_power_w)),
            (&mut self.current, current_limit(t)),
            (
                &mut self.memory,
                t.memory_pressure_percent.and_then(percent),
            ),
            (&mut self.frame, frame),
        ] {
            smooth(previous, value, alpha);
        }
    }

    fn ready(&self, hw: &HardwareInfo) -> bool {
        let gpu = self.igpu.is_some() || self.dgpu.is_some() || self.gpu_busy.is_some();
        self.cpu_peak.is_some()
            && self.cpu_clock.or(self.cpu_peak_clock).is_some()
            && gpu
            && (!hw.has_dgpu || self.dgpu.is_some())
    }

    fn classify(
        &self,
        cfg: &AdaptiveConfig,
        previous: WorkloadClass,
    ) -> (WorkloadClass, f32, &'static str) {
        use WorkloadClass::*;
        let cpu_avg = self.cpu_avg.unwrap_or(0.);
        let cpu_peak = self.cpu_peak.unwrap_or(0.);
        let gpu = self
            .igpu
            .into_iter()
            .chain(self.dgpu)
            .chain(self.gpu_busy)
            .fold(0., f32::max);
        let cpu = cpu_avg >= cfg.cpu_high_percent
            || cpu_peak >= 85.
            || (matches!(previous, CpuBound | Mixed)
                && (cpu_avg >= (cfg.cpu_high_percent - 8.).max(cfg.cpu_low_percent)
                    || cpu_peak >= 78.));
        let gpu_active = gpu >= 90.
            || self.gpu_busy.is_some_and(|busy| busy >= 85.)
            || (matches!(previous, GpuBound | Mixed) && gpu >= 82.);
        let loaded = cpu || gpu_active || cpu_avg >= 45. || gpu >= 70.;
        if loaded
            && self
                .power
                .into_iter()
                .chain(self.current)
                .any(|value| value >= 95.)
        {
            return (
                PowerConstrained,
                0.9,
                "Power or current limits are near saturation under load",
            );
        }
        match (cpu, gpu_active) {
            (true, true) => (Mixed, 0.85, "Sustained CPU core and GPU load"),
            (true, false) => (CpuBound, 0.8, "Sustained CPU core load with GPU headroom"),
            (false, true) => (GpuBound, 0.85, "Sustained GPU saturation with CPU headroom"),
            (false, false)
                if cpu_avg <= 10. && cpu_peak <= 25. && gpu <= 10. && self.frame.is_none() =>
            {
                (Idle, 0.85, "Low core and GPU activity")
            }
            _ => (Light, 0.75, "Core and GPU activity have headroom"),
        }
    }
}

#[derive(Default)]
pub struct AdaptiveEngine {
    baseline: Option<u32>,
    target: Option<u32>,
    thermal_hold: bool,
    load_active: bool,
    last_adjustment: Option<u64>,
    cooldown_ms: u64,
    pub recommended_interval_ms: u64,
    pub recent_decisions: VecDeque<AdaptiveDecisionEntry>,
    state: AdaptiveState,
    signals: Signals,
    observations: u32,
    last_sample: Option<u64>,
    foreground: Option<u32>,
    limits: TuningParams,
}

impl AdaptiveEngine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        let history = std::mem::take(&mut self.recent_decisions);
        *self = Self::default();
        self.recent_decisions = history;
    }

    pub fn set_context(&mut self, foreground: Option<u32>, limits: TuningParams) {
        if self.foreground != foreground {
            self.foreground = foreground;
            self.signals = Signals::default();
            self.observations = 0;
            self.state.workload = WorkloadClass::Unknown;
        }
        self.limits = limits;
    }

    pub fn state(&self) -> AdaptiveState {
        let last = self.recent_decisions.back();
        AdaptiveState {
            active: self.baseline.is_some(),
            current_interval_ms: self.recommended_interval_ms,
            last_action: last.map(|d| d.action.clone()).unwrap_or_default(),
            last_reason: last.map(|d| d.reason.clone()).unwrap_or_default(),
            last_adjustment_unix_ms: self.last_adjustment,
            recent_decisions: self.recent_decisions.iter().cloned().collect(),
            ..self.state.clone()
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn propose(
        &mut self,
        cfg: &AdaptiveConfig,
        telemetry: &TelemetrySnapshot,
        power: &PowerState,
        hw: &HardwareInfo,
        baseline_stapm_mw: u32,
        actual_stapm_mw: Option<u32>,
        now_ms: u64,
    ) -> Option<AdaptiveAdjustment> {
        if !cfg.enabled {
            self.reset();
            return None;
        }
        let mut cfg = cfg.clone();
        normalize_adaptive(&mut cfg);
        if self.baseline != Some(baseline_stapm_mw) {
            let limits = self.limits.clone();
            let foreground = self.foreground;
            self.reset();
            self.set_context(foreground, limits);
            self.baseline = Some(baseline_stapm_mw);
        }
        self.cooldown_ms = cfg.cooldown_ms;
        let sample_time = if telemetry.timestamp_unix_ms == 0 {
            now_ms
        } else {
            telemetry.timestamp_unix_ms
        };
        if self.last_sample != Some(sample_time) {
            self.signals.sample(telemetry, cfg.ema_alpha);
            self.observations = if self.signals.ready(hw) {
                self.observations.saturating_add(1)
            } else {
                0
            };
            self.last_sample = Some(sample_time);
        }

        let valid_temp = |temp: f32| (0. ..=125.).contains(&temp);
        let tctl = telemetry.tctl_temp_c.filter(|&temp| valid_temp(temp));
        let has_discrete = hw.has_dgpu;
        let dgpu_hot = has_discrete
            && telemetry
                .dgpu_temp_c
                .is_some_and(|temp| valid_temp(temp) && temp >= cfg.dgpu_temp_threshold_c);
        let gpu_hot = telemetry
            .igpu_temp_c
            .is_some_and(|temp| valid_temp(temp) && temp >= cfg.temp_high_c);
        let hot = tctl.is_some_and(|temp| temp >= cfg.temp_high_c)
            || gpu_hot
            || near_thermal_limit(telemetry, &self.limits, 125.);
        let cool = tctl.is_some_and(|temp| temp <= cfg.temp_recover_c)
            && !hot
            && telemetry
                .igpu_temp_c
                .is_none_or(|temp| valid_temp(temp) && temp <= cfg.temp_recover_c);
        let recovered = self.thermal_hold && cool;
        self.thermal_hold = hot || (self.thermal_hold && !cool);

        let cpu = self.signals.cpu_avg.unwrap_or(0.);
        if cpu >= cfg.cpu_high_percent {
            self.load_active = true;
        } else if cpu <= cfg.cpu_low_percent {
            self.load_active = false;
        }
        let dgpu_active = has_discrete
            && (dgpu_hot
                || self
                    .signals
                    .dgpu
                    .is_some_and(|util| util >= cfg.dgpu_util_threshold_percent));
        let dgpu_headroom = dgpu_active && cfg.dgpu_headroom_enabled;
        let ready = self.observations >= cfg.observation_window_samples;
        let (workload, confidence, explanation) = if self.thermal_hold {
            (
                WorkloadClass::ThermalConstrained,
                if hot { 0.95 } else { 0.8 },
                "Temperature at or above the thermal threshold, or waiting for recovery",
            )
        } else if ready {
            self.signals.classify(&cfg, self.state.workload)
        } else {
            (
                WorkloadClass::Unknown,
                0.,
                "Waiting for a full window of valid per-core, effective clock and GPU measurements",
            )
        };
        let igpu_headroom = workload == WorkloadClass::GpuBound
            && cfg.igpu_balance_enabled
            && hw.is_amd
            && !dgpu_active
            && (!has_discrete || self.signals.dgpu.is_some_and(|v| v < 15.))
            && self.signals.igpu.is_some_and(|util| util >= 82.);
        let battery = !power.ac_online && cfg.battery_eco_bias;
        let mut reason = if igpu_headroom {
            "Integrated GPU saturation suggests preserving shared APU headroom. Classification alone does not prove an FPS improvement. Validate with Benchmark/AutoTune.".to_owned()
        } else {
            explanation.to_owned()
        };
        if battery {
            reason.push_str(" Battery power is active.");
        }
        if self.signals.memory.is_some_and(|value| value >= 85.) {
            reason.push_str(" Physical memory pressure is high.");
        }
        if let Some(ms) = self.signals.frame {
            reason.push_str(&format!(" Frame time {ms:.1} ms."));
        }
        if let Some(watts) = self.signals.package_power {
            reason.push_str(&format!(" Package power {watts:.1} W."));
        }
        if igpu_headroom && let Some(clock) = self.signals.igpu_clock {
            reason.push_str(&format!(" iGPU clock {clock:.0} MHz."));
        }
        if matches!(workload, WorkloadClass::CpuBound | WorkloadClass::Mixed)
            && let (Some(avg), Some(peak)) = (self.signals.cpu_clock, self.signals.cpu_peak_clock)
        {
            reason.push_str(&format!(
                " CPU effective clocks {avg:.0} MHz average, {peak:.0} MHz peak."
            ));
        }
        self.state.workload = workload;
        self.state.confidence = confidence;
        self.state.strategy = if igpu_headroom && cfg.strategy == AdaptiveStrategy::Balanced {
            AdaptiveStrategy::PreferGpu
        } else {
            cfg.strategy
        };
        self.state.igpu_power_headroom_active = igpu_headroom;
        self.state.decision_reason = reason.clone();
        self.recommended_interval_ms = if dgpu_headroom
            || self.thermal_hold
            || self.load_active
            || matches!(
                workload,
                WorkloadClass::CpuBound
                    | WorkloadClass::GpuBound
                    | WorkloadClass::Mixed
                    | WorkloadClass::PowerConstrained
            ) {
            cfg.base_interval_ms
        } else {
            cfg.idle_interval_ms
        };
        self.state.cooldown_remaining_ms = self.last_adjustment.map_or(0, |last| {
            cfg.cooldown_ms.saturating_sub(now_ms.saturating_sub(last))
        });
        if self.state.cooldown_remaining_ms > 0 {
            return None;
        }

        let upper = baseline_stapm_mw
            .min(cfg.max_stapm_mw)
            .min(hw.family.max_safe_stapm_mw());
        let lower = cfg.min_stapm_mw.min(upper);
        let current = actual_stapm_mw.or(self.target).unwrap_or(baseline_stapm_mw);
        let battery_ratio = if cfg.strategy == AdaptiveStrategy::BatterySaver {
            75
        } else {
            80
        };
        let mut ceiling = upper;
        if battery {
            ceiling = ceiling.min((u64::from(baseline_stapm_mw) * battery_ratio / 100) as u32);
        }
        if dgpu_headroom {
            ceiling =
                ceiling.min((baseline_stapm_mw as f32 * cfg.dgpu_cpu_cap_ratio).round() as u32);
        }
        ceiling = ceiling.max(lower);
        let mut target = current;
        if current > upper {
            target = upper;
        } else if hot || current > ceiling {
            target = current
                .saturating_sub(cfg.step_mw)
                .max(if hot { lower } else { ceiling })
                .min(current);
        } else if cool
            && !self.thermal_hold
            && (recovered
                || (ready
                    && self.load_active
                    && !matches!(
                        workload,
                        WorkloadClass::GpuBound | WorkloadClass::PowerConstrained
                    )))
        {
            target = current.saturating_add(cfg.step_mw).min(ceiling);
        }
        let stapm_mw = (target != current).then_some(target);
        let windows = if igpu_headroom && cool && cfg.strategy != AdaptiveStrategy::PreferCpu {
            windows_proposal(&cfg, power)
        } else {
            AdvancedProcessorPowerRequest::default()
        };
        if stapm_mw.is_none() && windows == AdvancedProcessorPowerRequest::default() {
            return None;
        }
        let action = if target < current {
            "Decrease"
        } else if target > current {
            "Increase"
        } else {
            "Adjust CPU power policy"
        };
        Some(AdaptiveAdjustment {
            decision: AdaptiveDecisionEntry {
                timestamp_unix_ms: now_ms,
                action: action.into(),
                reason,
                target_stapm_mw: target,
            },
            stapm_mw,
            windows,
        })
    }

    pub fn record_outcome(
        &mut self,
        now_ms: u64,
        applied_stapm_mw: Option<u32>,
        proposal: AdaptiveAdjustment,
        succeeded: bool,
    ) {
        self.last_adjustment = Some(now_ms);
        self.state.cooldown_remaining_ms = self.cooldown_ms;
        let mut decision = proposal.decision;
        if let Some(actual) = applied_stapm_mw {
            if proposal.stapm_mw.is_some() && actual != decision.target_stapm_mw && succeeded {
                decision.reason = format!("{} (firmware applied {actual} mW)", decision.reason);
            }
            decision.target_stapm_mw = actual;
        }
        if succeeded {
            self.target = applied_stapm_mw.or(proposal.stapm_mw).or(self.target);
            let mut applied = Vec::new();
            if proposal.stapm_mw.is_some() {
                applied.push(format!("STAPM {} mW", decision.target_stapm_mw));
            }
            if let Some(epp) = proposal.windows.epp_percent {
                applied.push(format!("EPP {epp}%"));
            }
            if let Some(mode) = proposal.windows.boost_mode {
                applied.push(format!("Boost {}", mode.display_name()));
            }
            self.state.previous_adjustment =
                self.state.current_adjustment.replace(applied.join(", "));
        } else {
            decision.action.push_str(" (failed)");
        }
        if self.recent_decisions.len() == 64 {
            self.recent_decisions.pop_front();
        }
        self.recent_decisions.push_back(decision);
    }

    pub fn evaluate(
        &mut self,
        cfg: &AdaptiveConfig,
        telemetry: &TelemetrySnapshot,
        power: &PowerState,
        hw: &HardwareInfo,
        baseline_stapm_mw: u32,
        now_ms: u64,
    ) -> Option<AdaptiveAdjustment> {
        let decision = self.propose(cfg, telemetry, power, hw, baseline_stapm_mw, None, now_ms)?;
        self.record_outcome(now_ms, decision.stapm_mw, decision.clone(), true);
        Some(decision)
    }
}

fn windows_proposal(cfg: &AdaptiveConfig, power: &PowerState) -> AdvancedProcessorPowerRequest {
    use ProcessorBoostMode::*;
    let (epp, boost) = if power.ac_online {
        (power.ac_epp_percent, power.ac_boost_mode)
    } else {
        (power.dc_epp_percent, power.dc_boost_mode)
    };
    let epp_percent = if cfg.allow_epp_adaptation && power.windows_capabilities.epp {
        epp.filter(|&value| value < 45)
            .map(|value| value.saturating_add(10).min(45))
    } else {
        None
    };
    let boost_mode = if cfg.allow_boost_adaptation && power.windows_capabilities.boost_mode {
        boost
            .filter(|mode| {
                matches!(
                    mode,
                    Enabled
                        | Aggressive
                        | EfficientAggressive
                        | AggressiveAtGuaranteed
                        | EfficientAggressiveAtGuaranteed
                )
            })
            .map(|_| EfficientEnabled)
    } else {
        None
    };
    AdvancedProcessorPowerRequest {
        epp_percent,
        boost_mode,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn enabled() -> AdaptiveConfig {
        AdaptiveConfig {
            enabled: true,
            ..Default::default()
        }
    }
    fn sample(temp: f32) -> TelemetrySnapshot {
        TelemetrySnapshot {
            tctl_temp_c: Some(temp),
            ..Default::default()
        }
    }
    #[test]
    fn low_power_baselines_cannot_be_raised_by_the_floor() {
        let mut engine = AdaptiveEngine::new();
        for temp in [95., 60.] {
            assert!(
                engine
                    .evaluate(
                        &enabled(),
                        &sample(temp),
                        &PowerState::default(),
                        &HardwareInfo::default(),
                        12_000,
                        0
                    )
                    .is_none()
            );
        }
    }

    #[test]
    fn disabled_stops_work() {
        let mut engine = AdaptiveEngine::new();
        assert!(
            engine
                .evaluate(
                    &AdaptiveConfig::default(),
                    &sample(100.),
                    &PowerState::default(),
                    &HardwareInfo::default(),
                    40_000,
                    0
                )
                .is_none()
        );
        assert_eq!(engine.state(), AdaptiveState::default());
    }
    #[test]
    fn cooldown_and_recovery_require_a_cool_reading() {
        let mut engine = AdaptiveEngine::new();
        let cfg = enabled();
        let mut run = |temp, time| {
            engine
                .evaluate(
                    &cfg,
                    &sample(temp),
                    &PowerState::default(),
                    &HardwareInfo::default(),
                    40_000,
                    time,
                )
                .map(|d| d.target_stapm_mw)
        };
        assert_eq!(run(cfg.temp_high_c, 0), Some(37_500));
        assert_eq!(run(95., 9_999), None);
        assert_eq!(run(95., 10_000), Some(35_000));
        assert_eq!(run(80., 20_000), None);
        assert_eq!(run(f32::NAN, 21_000), None);
        assert_eq!(run(cfg.temp_recover_c, 22_000), Some(37_500));
        assert_eq!(engine.recommended_interval_ms, cfg.idle_interval_ms);
        assert_eq!(engine.state().recent_decisions.len(), 3);
    }
    #[test]
    fn discrete_gpu_or_battery_can_cap_without_overheating() {
        let cfg = enabled();
        let mut engine = AdaptiveEngine::new();
        let mut t = sample(60.);
        t.dgpu_util_percent = Some(90.);
        let mut power = PowerState::default();
        let mut hw = HardwareInfo::default();
        assert!(engine.evaluate(&cfg, &t, &power, &hw, 40_000, 0).is_none());
        hw.has_dgpu = true;
        engine.reset();
        assert_eq!(
            engine
                .evaluate(&cfg, &t, &power, &hw, 40_000, 0)
                .unwrap()
                .target_stapm_mw,
            37_500
        );
        assert_eq!(engine.recommended_interval_ms, cfg.base_interval_ms);
        engine.reset();
        t.dgpu_util_percent = None;
        t.dgpu_temp_c = Some(90.);
        assert_eq!(
            engine
                .evaluate(&cfg, &t, &power, &hw, 40_000, 0)
                .unwrap()
                .target_stapm_mw,
            37_500
        );
        engine.reset();
        power.ac_online = false;
        assert_eq!(
            engine
                .evaluate(&cfg, &sample(60.), &power, &hw, 40_000, 0)
                .unwrap()
                .target_stapm_mw,
            37_500
        );
    }
    #[test]
    fn bounded_history_clamps_and_load_interval() {
        let mut cfg = enabled();
        cfg.min_stapm_mw = 39_000;
        let mut engine = AdaptiveEngine::new();
        for tick in 0..100 {
            let mut t = sample(if tick % 2 == 0 { 90. } else { 65. });
            t.cpu_util_percent = 99.;
            let d = engine
                .evaluate(
                    &cfg,
                    &t,
                    &PowerState::default(),
                    &HardwareInfo::default(),
                    40_000,
                    tick * cfg.cooldown_ms,
                )
                .unwrap();
            assert!((39_000..=40_000).contains(&d.target_stapm_mw));
            assert_eq!(engine.recommended_interval_ms, cfg.base_interval_ms);
        }
        assert_eq!(engine.recent_decisions.len(), 64);
    }
    #[test]
    fn propose_uses_actual_limit_and_commits_only_on_outcome() {
        let mut engine = AdaptiveEngine::new();
        let cfg = enabled();
        // Profile baseline is 45W, but user lowered STAPM ad-hoc to 22W and CPU is hot.
        let proposal = engine
            .propose(
                &cfg,
                &sample(90.),
                &PowerState::default(),
                &HardwareInfo::default(),
                45_000,
                Some(22_000),
                1_000,
            )
            .unwrap();
        assert_eq!(proposal.action, "Decrease");
        assert_eq!(proposal.target_stapm_mw, 19_500);
        // Before record_outcome, no decision is committed and target stays unset.
        assert!(engine.recent_decisions.is_empty());

        // Simulate firmware failure -> target remains unset, failure logged with cooldown.
        engine.record_outcome(1_000, Some(22_000), proposal.clone(), false);
        assert_eq!(engine.recent_decisions.len(), 1);
        assert!(engine.recent_decisions[0].action.contains("failed"));
        assert!(
            engine
                .propose(
                    &cfg,
                    &sample(90.),
                    &PowerState::default(),
                    &HardwareInfo::default(),
                    45_000,
                    Some(22_000),
                    2_000
                )
                .is_none()
        );

        // After cooldown, apply succeeds with firmware clamping to 20_000 mW.
        let p2 = engine
            .propose(
                &cfg,
                &sample(90.),
                &PowerState::default(),
                &HardwareInfo::default(),
                45_000,
                Some(22_000),
                12_000,
            )
            .unwrap();
        engine.record_outcome(12_000, Some(20_000), p2, true);
        assert_eq!(
            engine.recent_decisions.back().unwrap().target_stapm_mw,
            20_000
        );
    }
}

#[cfg(test)]
mod phase_three_tests {
    use super::*;

    fn sample(cpu: f32, igpu: f32) -> TelemetrySnapshot {
        TelemetrySnapshot {
            cpu_util_percent: cpu,
            per_core_util_percent: vec![cpu, cpu],
            igpu_util_percent: Some(igpu),
            core_avg_clk_mhz: Some(3200.),
            core_max_clk_mhz: Some(4100.),
            tctl_temp_c: Some(62.),
            ..Default::default()
        }
    }

    #[test]
    fn requires_complete_observation_window_and_resets_on_invalid_data() {
        let mut engine = AdaptiveEngine::new();
        let cfg = AdaptiveConfig {
            enabled: true,
            observation_window_samples: 3,
            ..Default::default()
        };
        let power = PowerState::default();
        let hw = HardwareInfo::default();
        for time in 1..=2 {
            assert!(
                engine
                    .evaluate(&cfg, &sample(90., 40.), &power, &hw, 40_000, time)
                    .is_none()
            );
            assert_eq!(engine.state().workload, WorkloadClass::Unknown);
        }
        engine.evaluate(&cfg, &sample(90., 40.), &power, &hw, 40_000, 3);
        assert_eq!(engine.state().workload, WorkloadClass::CpuBound);
        engine.evaluate(&cfg, &sample(f32::NAN, 40.), &power, &hw, 40_000, 4);
        assert_eq!(engine.state().workload, WorkloadClass::Unknown);
    }

    #[test]
    fn ema_smooths_single_spike() {
        let mut engine = AdaptiveEngine::new();
        let cfg = AdaptiveConfig {
            enabled: true,
            observation_window_samples: 1,
            ema_alpha: 0.25,
            ..Default::default()
        };
        let power = PowerState::default();
        let hw = HardwareInfo::default();
        engine.evaluate(&cfg, &sample(10., 5.), &power, &hw, 40_000, 1);
        assert_eq!(engine.state().workload, WorkloadClass::Idle);
        engine.evaluate(&cfg, &sample(100., 5.), &power, &hw, 40_000, 2);
        assert_eq!(engine.signals.cpu_peak, Some(32.5));
        assert_eq!(engine.state().workload, WorkloadClass::Light);
    }

    #[test]
    fn igpu_policy_is_bounded_supported_and_skips_unchanged_values() {
        let mut engine = AdaptiveEngine::new();
        let cfg = AdaptiveConfig {
            enabled: true,
            igpu_balance_enabled: true,
            allow_epp_adaptation: true,
            allow_boost_adaptation: true,
            observation_window_samples: 1,
            cooldown_ms: 0,
            ..Default::default()
        };
        let mut power = PowerState {
            ac_epp_percent: Some(38),
            ac_boost_mode: Some(ProcessorBoostMode::Aggressive),
            ..Default::default()
        };
        let hw = HardwareInfo {
            is_amd: true,
            ..Default::default()
        };
        assert!(
            engine
                .evaluate(&cfg, &sample(40., 94.), &power, &hw, 40_000, 1)
                .is_none()
        );
        power.windows_capabilities.epp = true;
        power.windows_capabilities.boost_mode = true;
        let proposal = engine
            .evaluate(&cfg, &sample(40., 94.), &power, &hw, 40_000, 2)
            .unwrap();
        assert_eq!(engine.state().workload, WorkloadClass::GpuBound);
        assert_eq!(engine.state().strategy, AdaptiveStrategy::PreferGpu);
        assert!(engine.state().igpu_power_headroom_active);
        assert!(proposal.reason.contains("Benchmark/AutoTune"));
        assert_eq!(proposal.stapm_mw, None);
        assert_eq!(proposal.windows.epp_percent, Some(45));
        assert_eq!(
            proposal.windows.boost_mode,
            Some(ProcessorBoostMode::EfficientEnabled)
        );
        power.ac_epp_percent = Some(45);
        power.ac_boost_mode = Some(ProcessorBoostMode::EfficientEnabled);
        assert!(
            engine
                .evaluate(&cfg, &sample(40., 94.), &power, &hw, 40_000, 3)
                .is_none()
        );
    }
}
