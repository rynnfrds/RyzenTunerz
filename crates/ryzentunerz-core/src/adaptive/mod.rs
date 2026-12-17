use crate::config::normalize_adaptive;
use ryzentunerz_common::{
    AdaptiveConfig, AdaptiveDecisionEntry, AdaptiveState, HardwareInfo, PowerState,
    TelemetrySnapshot,
};
use std::collections::VecDeque;

/// Only sustained CPU power is eligible for automatic adjustment.
pub type AdaptiveAdjustment = AdaptiveDecisionEntry;

#[derive(Debug, Default)]
pub struct AdaptiveEngine {
    baseline: Option<u32>,
    target: Option<u32>,
    thermal_hold: bool,
    load_active: bool,
    last_adjustment: Option<u64>,
    pub recommended_interval_ms: u64,
    pub recent_decisions: VecDeque<AdaptiveDecisionEntry>,
}

impl AdaptiveEngine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Call on an external profile change, even if both profiles have the same STAPM.
    pub fn reset(&mut self) {
        self.target = None;
        self.baseline = None;
        self.thermal_hold = false;
        self.load_active = false;
        self.last_adjustment = None;
        self.recommended_interval_ms = 0;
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
            ..Default::default()
        }
    }

    /// Evaluates telemetry and proposes a STAPM adjustment without committing `target` or
    /// `recent_decisions` until `record_outcome` confirms the firmware write result.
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
        // Config can also arrive directly from IPC.
        let mut cfg = cfg.clone();
        normalize_adaptive(&mut cfg);
        if self.baseline != Some(baseline_stapm_mw) {
            self.reset();
            self.baseline = Some(baseline_stapm_mw);
        }

        let hot = telemetry.tctl_temp_c.is_some_and(|t| t >= cfg.temp_high_c);
        let cool = telemetry
            .tctl_temp_c
            .is_some_and(|t| t.is_finite() && t >= 0. && t <= cfg.temp_recover_c);
        let recovering_from_hold = self.thermal_hold && cool;
        if hot {
            self.thermal_hold = true;
        } else if cool {
            self.thermal_hold = false;
        }

        // Hysteresis for CPU utilization interval switching using both cpu_high_percent and cpu_low_percent.
        let cpu_pct = telemetry.cpu_util_percent;
        if cpu_pct.is_finite() {
            if cpu_pct >= cfg.cpu_high_percent {
                self.load_active = true;
            } else if cpu_pct <= cfg.cpu_low_percent {
                self.load_active = false;
            }
        }

        let gpu = hw.has_dgpu
            && cfg.dgpu_headroom_enabled
            && (telemetry
                .dgpu_util_percent
                .is_some_and(|u| u >= cfg.dgpu_util_threshold_percent)
                || telemetry
                    .dgpu_temp_c
                    .is_some_and(|t| t >= cfg.dgpu_temp_threshold_c));

        self.recommended_interval_ms = if gpu || self.thermal_hold || self.load_active {
            cfg.base_interval_ms
        } else {
            cfg.idle_interval_ms
        };

        if self
            .last_adjustment
            .is_some_and(|last| now_ms.saturating_sub(last) < cfg.cooldown_ms)
        {
            return None;
        }

        let upper = cfg.max_stapm_mw.min(hw.family.max_safe_stapm_mw());
        let lower = cfg.min_stapm_mw.min(upper);
        let current = match (self.target, actual_stapm_mw) {
            (Some(t), Some(a)) => t.min(a),
            (Some(t), None) => t,
            (None, Some(a)) => a,
            (None, None) => baseline_stapm_mw,
        };

        let mut ceiling = baseline_stapm_mw.min(upper);
        let mut reason = "Configured CPU power limit";
        if !power.ac_online && cfg.battery_eco_bias {
            ceiling = ceiling.min((u64::from(baseline_stapm_mw) * 80 / 100) as u32);
            reason = "Battery power";
        }
        if gpu {
            let cap = (baseline_stapm_mw as f32 * cfg.dgpu_cpu_cap_ratio).round() as u32;
            if cap <= ceiling {
                ceiling = cap;
                reason = "Discrete GPU headroom";
            }
        }

        let next = if hot {
            reason = "CPU temperature high";
            current.saturating_sub(cfg.step_mw).min(ceiling)
        } else if current > ceiling {
            ceiling
        } else if cool && current < ceiling && (recovering_from_hold || self.load_active) {
            reason = if recovering_from_hold {
                "CPU temperature recovered"
            } else {
                "High CPU load"
            };
            current.saturating_add(cfg.step_mw).min(ceiling)
        } else {
            current
        };

        let next = next.clamp(lower, upper);
        // Never raise power while hot/throttled, beyond baseline, or above current ceiling.
        if next == current
            || (next > current && (hot || self.thermal_hold || !cool || next > baseline_stapm_mw))
        {
            return None;
        }

        Some(AdaptiveDecisionEntry {
            timestamp_unix_ms: now_ms,
            action: if next < current {
                "Decrease"
            } else {
                "Increase"
            }
            .into(),
            reason: reason.into(),
            target_stapm_mw: next,
        })
    }

    /// Commits the outcome of applying an adaptive proposal to hardware.
    pub fn record_outcome(
        &mut self,
        now_ms: u64,
        applied_stapm_mw: Option<u32>,
        mut decision: AdaptiveAdjustment,
        succeeded: bool,
    ) {
        self.last_adjustment = Some(now_ms);
        if succeeded {
            let final_mw = applied_stapm_mw.unwrap_or(decision.target_stapm_mw);
            if final_mw != decision.target_stapm_mw {
                decision.reason = format!("{} (firmware applied {} mW)", decision.reason, final_mw);
                decision.target_stapm_mw = final_mw;
            }
            self.target = Some(final_mw);
        } else {
            decision.action = format!("{} (failed)", decision.action);
            if let Some(actual) = applied_stapm_mw {
                decision.target_stapm_mw = actual;
            }
        }
        if self.recent_decisions.len() >= 64 {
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
        self.record_outcome(
            now_ms,
            Some(decision.target_stapm_mw),
            decision.clone(),
            true,
        );
        Some(decision)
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
        assert_eq!(
            engine
                .evaluate(&cfg, &t, &power, &hw, 40_000, 0)
                .unwrap()
                .target_stapm_mw,
            31_200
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
            31_200
        );
        engine.reset();
        power.ac_online = false;
        assert_eq!(
            engine
                .evaluate(&cfg, &sample(60.), &power, &hw, 40_000, 0)
                .unwrap()
                .target_stapm_mw,
            32_000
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
