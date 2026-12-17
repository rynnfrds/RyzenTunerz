use ryzentunerz_common::{
    AutoTuneCandidateResult, AutoTuneConfig, AutoTuneObjective, AutoTuneState, BenchmarkConfig,
    BenchmarkMetrics, BenchmarkPhase, Capabilities, CpuPowerHint, MIN_POWER_LIMIT_MW,
    ProcessorBoostMode, RyzenFamily, TuningParams, WindowsPowerCapabilities, WindowsPowerConfig,
};
use std::time::Instant;

#[derive(Clone)]
pub(crate) struct AutoTuneBackup {
    pub profile_id: String,
    pub tuning: TuningParams,
    pub windows_power: WindowsPowerConfig,
    pub ac_online: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum Stage {
    Baseline,
    Next(usize),
    Settling(usize, Instant),
    Trial(usize),
}

#[derive(Default)]
pub(crate) struct AutoTune {
    pub state: AutoTuneState,
    pub stage: Option<Stage>,
    // Retain the attempted candidate until rollback has verified both subsystems.
    pub dirty: Option<usize>,
    pub thermal_ceiling_c: f32,
}

impl AutoTune {
    pub(crate) fn running(&self) -> bool {
        self.state.phase == BenchmarkPhase::Running
    }

    pub(crate) fn deadline(&self, now: Instant) -> Option<Instant> {
        match self.stage? {
            Stage::Next(_) => Some(now),
            Stage::Settling(_, deadline) => Some(deadline),
            Stage::Baseline | Stage::Trial(_) => None,
        }
    }

    pub(crate) fn benchmark_config(&self, notes: &str) -> BenchmarkConfig {
        let cfg = self.state.config.as_ref().expect("active AutoTune config");
        BenchmarkConfig {
            target_pid: cfg.target_pid,
            target_exe: cfg.target_exe.clone(),
            duration_s: cfg.step_duration_s,
            notes: notes.into(),
            prefer_presentmon: true,
        }
    }
}

pub(crate) fn normalized_config(mut cfg: AutoTuneConfig) -> Result<AutoTuneConfig, String> {
    if cfg.step_duration_s == 0 {
        cfg.step_duration_s = 15;
    }
    if cfg.step_duration_s > 3600 {
        return Err("AutoTune step duration must be between 1 and 3600 seconds".into());
    }
    if !cfg.min_improvement_pct.is_finite() || cfg.min_improvement_pct < 0. {
        return Err("Minimum improvement must be a finite non-negative percentage".into());
    }
    if cfg.min_improvement_pct == 0. {
        cfg.min_improvement_pct = 2.;
    }
    Ok(cfg)
}

pub(crate) fn candidates(
    family: RyzenFamily,
    hardware: &Capabilities,
    windows: &WindowsPowerCapabilities,
    backup: &AutoTuneBackup,
    oem: &TuningParams,
    objective: AutoTuneObjective,
) -> Vec<AutoTuneCandidateResult> {
    let mut results = Vec::new();
    let mut add = |name: &str, tuning, windows_power| {
        if tuning != TuningParams::default() || windows_power != WindowsPowerConfig::default() {
            results.push(AutoTuneCandidateResult {
                index: results.len() as u32 + 1,
                name: name.into(),
                tuning,
                windows_power,
                ..Default::default()
            });
        }
    };
    let efficiency = matches!(
        objective,
        AutoTuneObjective::LowerTemp | AutoTuneObjective::PerfPerWatt
    );
    let allow_increase = matches!(
        objective,
        AutoTuneObjective::MaxFps
            | AutoTuneObjective::Best1PctLow
            | AutoTuneObjective::BalancedGaming
    );
    for (name, ratio) in [("Lower package power", 92), ("Higher package power", 105)] {
        if ratio > 100 && !allow_increase {
            continue;
        }
        let limit = |enabled: bool, value: Option<u32>, oem: Option<u32>, safe_max: u32| {
            let value = value.filter(|_| enabled)?;
            let oem_cap = oem.map(|v| v.saturating_mul(110) / 100);
            let cap = safe_max.min(oem_cap.unwrap_or(value));
            // The original must also be restorable through the safety layer.
            if cap < MIN_POWER_LIMIT_MW
                || !(MIN_POWER_LIMIT_MW..=safe_max).contains(&value)
                || (ratio > 100 && value >= cap)
            {
                return None;
            }
            let requested = (value.saturating_mul(ratio) / 100).clamp(MIN_POWER_LIMIT_MW, cap);
            (requested != value).then_some(requested)
        };
        let base = &backup.tuning;
        let tuning = TuningParams {
            stapm_limit_mw: limit(
                hardware.stapm_limit,
                base.stapm_limit_mw,
                oem.stapm_limit_mw,
                family.max_safe_stapm_mw(),
            ),
            slow_limit_mw: limit(
                hardware.slow_limit,
                base.slow_limit_mw,
                oem.slow_limit_mw,
                family.max_safe_ppt_mw(),
            ),
            fast_limit_mw: limit(
                hardware.fast_limit,
                base.fast_limit_mw,
                oem.fast_limit_mw,
                family.max_safe_ppt_mw(),
            ),
            ..Default::default()
        };
        let (stapm, slow, fast) = (
            tuning.stapm_limit_mw.or(base.stapm_limit_mw),
            tuning.slow_limit_mw.or(base.slow_limit_mw),
            tuning.fast_limit_mw.or(base.fast_limit_mw),
        );
        if stapm.zip(slow).is_none_or(|(a, b)| a <= b)
            && slow.zip(fast).is_none_or(|(a, b)| a <= b)
            && stapm.zip(fast).is_none_or(|(a, b)| a <= b)
        {
            add(name, tuning, WindowsPowerConfig::default());
        }
    }
    let mut policy = WindowsPowerConfig::default();
    let (epp, boost, dst_epp, dst_boost) = if backup.ac_online {
        (
            backup.windows_power.epp_percent,
            backup.windows_power.boost_mode,
            &mut policy.epp_percent,
            &mut policy.boost_mode,
        )
    } else {
        (
            backup.windows_power.dc_epp_percent,
            backup.windows_power.dc_boost_mode,
            &mut policy.dc_epp_percent,
            &mut policy.dc_boost_mode,
        )
    };
    if windows.epp
        && let Some(old) = epp
    {
        let next = if efficiency {
            old.saturating_add(10).min(100)
        } else {
            old.saturating_sub(10)
        };
        *dst_epp = (next != old).then_some(next);
    }
    if windows.boost_mode
        && let Some(old) = boost
    {
        let next = if efficiency {
            ProcessorBoostMode::EfficientEnabled
        } else {
            ProcessorBoostMode::EfficientAggressive
        };
        // Preserve an explicitly disabled boost policy.
        *dst_boost = (old != ProcessorBoostMode::Disabled && next != old).then_some(next);
    }
    add("Windows processor policy", TuningParams::default(), policy);
    if hardware.power_saving_hint
        && hardware.max_performance_hint
        && let Some(old) = backup.tuning.cpu_boost_hint
    {
        let next = if efficiency {
            CpuPowerHint::PowerSaving
        } else {
            CpuPowerHint::MaxPerformance
        };
        if old != next {
            add(
                "CPU boost hint",
                TuningParams {
                    cpu_boost_hint: Some(next),
                    ..Default::default()
                },
                WindowsPowerConfig::default(),
            );
        }
    }
    results
}

pub(crate) fn score(objective: AutoTuneObjective, metrics: &BenchmarkMetrics) -> Option<f64> {
    let value = match objective {
        AutoTuneObjective::MaxFps => metrics.avg_fps,
        AutoTuneObjective::StableFrametime => 1000. / metrics.frametime_p99_ms,
        AutoTuneObjective::Best1PctLow => metrics.low_1pct_fps,
        AutoTuneObjective::PerfPerWatt => metrics.fps_per_watt?,
        AutoTuneObjective::LowerTemp => 1. / metrics.avg_cpu_temp_c?,
        AutoTuneObjective::BalancedGaming => (metrics.avg_fps * metrics.low_1pct_fps).sqrt(),
    };
    (value.is_finite() && value > 0.).then_some(f64::from(value))
}

pub(crate) fn evaluate(
    result: &mut AutoTuneCandidateResult,
    metrics: BenchmarkMetrics,
    objective: AutoTuneObjective,
    baseline: f64,
    minimum_pct: f32,
    thermal_ceiling_c: f32,
) {
    let candidate = score(objective, &metrics);
    let rejection = if metrics.frame_count < 10 {
        Some("Fewer than 10 frame intervals captured")
    } else if metrics
        .peak_cpu_temp_c
        .is_some_and(|temp| temp >= thermal_ceiling_c)
    {
        Some("CPU temperature reached the AutoTune thermal ceiling")
    } else if let Some(candidate) = candidate {
        result.score = candidate;
        result.delta_vs_baseline_pct = 100. * (candidate - baseline) / baseline;
        (result.delta_vs_baseline_pct <= f64::from(minimum_pct))
            .then_some("Improvement did not exceed the noise threshold")
    } else {
        Some("Benchmark did not provide the metrics needed for this objective")
    };
    result.metrics = Some(metrics);
    result.rejection_reason = rejection.map(str::to_owned);
    result.accepted = rejection.is_none();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_only_use_supported_reversible_settings_within_oem_caps() {
        let tuning = TuningParams {
            stapm_limit_mw: Some(45_000),
            slow_limit_mw: Some(54_000),
            fast_limit_mw: Some(65_000),
            vrm_current_ma: Some(70_000),
            co_all_core: Some(-10),
            tctl_temp_c: Some(90),
            ..Default::default()
        };
        let backup = AutoTuneBackup {
            tuning: tuning.clone(),
            profile_id: "test".into(),
            windows_power: WindowsPowerConfig::default(),
            ac_online: true,
        };
        let caps = Capabilities {
            stapm_limit: true,
            slow_limit: true,
            fast_limit: true,
            ..Default::default()
        };
        let results = candidates(
            RyzenFamily::Rembrandt,
            &caps,
            &WindowsPowerCapabilities::default(),
            &backup,
            &tuning,
            AutoTuneObjective::BalancedGaming,
        );
        assert_eq!(results.len(), 2);
        for result in results {
            let tuning = result.tuning;
            assert_eq!(
                tuning,
                TuningParams {
                    stapm_limit_mw: tuning.stapm_limit_mw,
                    fast_limit_mw: tuning.fast_limit_mw,
                    slow_limit_mw: tuning.slow_limit_mw,
                    ..Default::default()
                }
            );
            assert!(tuning.stapm_limit_mw.unwrap() <= 49_500);
            assert!(tuning.fast_limit_mw.unwrap() <= 71_500);
        }
    }

    #[test]
    fn rejects_noise_and_accepts_strictly_above_threshold() {
        let mut result = AutoTuneCandidateResult::default();
        let mut sample = BenchmarkMetrics {
            avg_fps: 102.,
            frame_count: 1000,
            ..Default::default()
        };
        evaluate(
            &mut result,
            sample.clone(),
            AutoTuneObjective::MaxFps,
            100.,
            2.,
            90.,
        );
        assert!(!result.accepted);
        sample.avg_fps = 103.;
        evaluate(
            &mut result,
            sample,
            AutoTuneObjective::MaxFps,
            100.,
            2.,
            90.,
        );
        assert!(result.accepted);
    }
}
