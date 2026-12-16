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
        }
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
        if hot {
            self.thermal_hold = true;
        } else if cool {
            self.thermal_hold = false;
        }
        let gpu = hw.has_dgpu
            && cfg.dgpu_headroom_enabled
            && (telemetry
                .dgpu_util_percent
                .is_some_and(|u| u >= cfg.dgpu_util_threshold_percent)
                || telemetry
                    .dgpu_temp_c
                    .is_some_and(|t| t >= cfg.dgpu_temp_threshold_c));
        self.recommended_interval_ms =
            if !gpu && !self.thermal_hold && telemetry.cpu_util_percent <= cfg.cpu_low_percent {
                cfg.idle_interval_ms
            } else {
                cfg.base_interval_ms
            };
        if self
            .last_adjustment
            .is_some_and(|last| now_ms.saturating_sub(last) < cfg.cooldown_ms)
        {
            return None;
        }

        let upper = cfg.max_stapm_mw.min(hw.family.max_safe_stapm_mw());
        let lower = cfg.min_stapm_mw.min(upper);
        let current = self.target.unwrap_or(baseline_stapm_mw);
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
        } else if cool && current < ceiling {
            reason = "CPU temperature recovered";
            current.saturating_add(cfg.step_mw).min(ceiling)
        } else {
            current
        };
        let next = next.clamp(lower, upper);
        // A low-power OEM profile may already be below the adaptive floor.
        // Never raise the profile to that floor while hot or beyond its baseline.
        if next == current || (next > current && (!cool || next > baseline_stapm_mw)) {
            return None;
        }
        let decision = AdaptiveDecisionEntry {
            timestamp_unix_ms: now_ms,
            action: if next < current {
                "Decrease"
            } else {
                "Increase"
            }
            .into(),
            reason: reason.into(),
            target_stapm_mw: next,
        };
        self.last_adjustment = Some(now_ms);
        self.target = Some(next);
        if self.recent_decisions.len() >= 64 {
            self.recent_decisions.pop_front();
        }
        self.recent_decisions.push_back(decision.clone());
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
}
