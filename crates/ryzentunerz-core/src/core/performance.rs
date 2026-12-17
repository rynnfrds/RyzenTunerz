use super::*;
use crate::{
    autotune::{self, AutoTune, AutoTuneBackup, Stage},
    benchmark,
};
use ryzentunerz_common::{
    AutoTuneConfig, AutoTuneState, BenchmarkConfig, BenchmarkMetadata, BenchmarkPhase,
    BenchmarkRecord,
};

#[derive(Default)]
pub(super) struct PerformanceRuns {
    pub benchmarks: Benchmarks,
    pub autotune: AutoTune,
    pub backup: Option<RunBackup>,
    pub target: Option<benchmark::Target>,
}

pub(super) struct RunBackup {
    hardware: AutoTuneBackup,
    last_verified_limits: Option<TuningParams>,
    last_applied_source: Option<LastAppliedSource>,
    requested_vs_actual: Option<RequestedVsActual>,
}

impl CoreApp {
    pub(super) fn performance_deadline(&self, now: Instant) -> Option<Instant> {
        [
            self.runs.benchmarks.deadline(),
            self.runs.autotune.deadline(now).map(|deadline| {
                if self.runs.target.is_some() {
                    deadline.min(now + Duration::from_millis(50))
                } else {
                    deadline
                }
            }),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    pub(super) fn refresh_optional_capabilities(&mut self) {
        self.adlx.populate(&mut self.capabilities);
        self.capabilities.etw_capture_available = cfg!(windows);
        let etw_note = "Native ETW capture may require running as Administrator.";
        if !self.security.is_elevated
            && !self.capabilities.notes.iter().any(|note| note == etw_note)
        {
            self.capabilities.notes.push(etw_note.into());
        }
        self.capabilities.presentmon_available = benchmark::discover_presentmon(
            self.config.presentmon_path.as_deref(),
            self.security.is_elevated,
        )
        .is_some();
    }

    pub(super) fn start_benchmark(
        &mut self,
        mut config: BenchmarkConfig,
        now: Instant,
    ) -> Result<(), String> {
        benchmark::resolve_target(&mut config, self.is_mock)?;
        self.refresh_power_state();
        self.begin_capture(config, now, 1.)
    }

    fn begin_capture(
        &mut self,
        config: BenchmarkConfig,
        now: Instant,
        mock_scale: f32,
    ) -> Result<(), String> {
        let profile_id = self.effective_profile_id();
        let profile_name = profiles::find_profile(&self.config.profiles, &profile_id)
            .map(|profile| profile.name.clone())
            .unwrap_or_else(|| profile_id.clone());
        let metadata = BenchmarkMetadata {
            cpu_brand: self.hardware.brand_name.clone(),
            family: self.hardware.family,
            profile_id,
            profile_name,
            ac_online: self.power_state.ac_online,
            recorded_at_unix_ms: now_unix_ms(),
            ..Default::default()
        };
        let presentmon = (!self.is_mock && config.prefer_presentmon)
            .then(|| {
                benchmark::discover_presentmon(
                    self.config.presentmon_path.as_deref(),
                    self.security.is_elevated,
                )
            })
            .flatten();
        self.runs.benchmarks.start(
            config,
            metadata,
            presentmon.as_deref(),
            self.is_mock.then_some(mock_scale),
            now,
        )
    }

    pub(super) fn start_autotune(
        &mut self,
        config: AutoTuneConfig,
        now: Instant,
    ) -> Result<(), String> {
        if self.runs.benchmarks.running() || self.runs.autotune.running() {
            return Err("A benchmark or AutoTune session is already running".into());
        }
        if self.runs.autotune.dirty.is_some() {
            return Err(
                "Roll back the applied AutoTune settings before starting another session".into(),
            );
        }
        let mut config = autotune::normalized_config(config)?;
        let mut target = BenchmarkConfig {
            target_pid: config.target_pid,
            target_exe: config.target_exe,
            ..Default::default()
        };
        benchmark::resolve_target(&mut target, self.is_mock)?;
        config.target_pid = target.target_pid;
        config.target_exe = target.target_exe;
        let process = if self.is_mock {
            None
        } else {
            Some(benchmark::Target::open(
                config.target_pid.ok_or("Select a running target")?,
            )?)
        };
        let power = self
            .power
            .read_state()
            .map_err(|err| format!("Cannot capture Windows power state: {err}"))?;
        let windows_power = current_windows_power_from_state(&power);
        self.refresh_power_state();
        let profile_id = self.config.active_profile_id.clone();
        let fallback = profiles::find_profile(&self.config.profiles, &self.effective_profile_id())
            .map(|profile| profile.tuning.clone())
            .unwrap_or_default();
        let (tuning, readable) = match self
            .backend
            .refresh_table()
            .and_then(|()| self.backend.read_current_limits())
        {
            Ok(current) => (current, true),
            Err(_) => (fallback, false),
        };
        let backup = AutoTuneBackup {
            profile_id,
            tuning,
            windows_power,
            ac_online: self.power_state.ac_online,
        };
        let oem = self
            .config
            .oem_snapshot
            .as_ref()
            .map(|snapshot| snapshot.tuning.clone())
            .unwrap_or_default();
        let thermal_ceiling_c = backup
            .tuning
            .tctl_temp_c
            .or(oem.tctl_temp_c)
            .unwrap_or_else(|| self.hardware.family.max_safe_tctl_temp_c())
            .min(self.hardware.family.max_safe_tctl_temp_c())
            as f32;
        // A profile fallback records context. Writes require known original hardware values.
        let hardware_caps = if readable {
            self.capabilities.clone()
        } else {
            Capabilities::default()
        };
        let candidates = autotune::candidates(
            self.hardware.family,
            &hardware_caps,
            &power.windows_capabilities,
            &backup,
            &oem,
            config.objective,
        );
        let tuning = AutoTune {
            state: AutoTuneState {
                phase: BenchmarkPhase::Running,
                config: Some(config),
                total_steps: candidates.len() as u32 + 1,
                current_step: 1,
                current_candidate_name: "Baseline".into(),
                status_message: "Capturing baseline".into(),
                candidates,
                ..Default::default()
            },
            stage: Some(Stage::Baseline),
            thermal_ceiling_c,
            ..Default::default()
        };
        self.begin_capture(tuning.benchmark_config("AutoTune baseline"), now, 1.)?;
        self.runs.backup = Some(RunBackup {
            hardware: backup,
            last_verified_limits: self.last_verified_limits.clone(),
            last_applied_source: self.last_applied_source.clone(),
            requested_vs_actual: self.requested_vs_actual.clone(),
        });
        self.runs.target = process;
        self.runs.autotune = tuning;
        Ok(())
    }

    fn apply_candidate(&mut self, index: usize) -> Result<RequestedVsActual, String> {
        let candidate = self.runs.autotune.state.candidates[index].clone();
        let backup = &self
            .runs
            .backup
            .as_ref()
            .ok_or("AutoTune backup is unavailable")?
            .hardware;
        let current = self.power.read_state().map_err(|err| err.to_string())?;
        if self.mock_ac_override.unwrap_or(current.ac_online) != backup.ac_online
            || backup
                .windows_power
                .power_plan_guid
                .as_ref()
                .is_some_and(|plan| !plan.eq_ignore_ascii_case(&current.active_plan_guid))
        {
            return Err("Power source or plan changed since the baseline".into());
        }
        if self.config.active_profile_id != backup.profile_id {
            return Err("Active profile changed since the baseline".into());
        }
        let ac = backup.ac_online;
        let mut requested_windows = candidate.windows_power.clone();
        if requested_windows != WindowsPowerConfig::default() {
            // Updating processor indices can reactivate the plan and reset its overlay.
            requested_windows.power_mode = backup.windows_power.power_mode;
        }
        self.runs.autotune.dirty = Some(index);
        let profile_id = self.effective_profile_id();
        let mut report = apply_hardware(self, &profile_id, &candidate.tuning)?;
        report
            .entries
            .extend(apply_windows(&mut *self.power, &requested_windows, ac)?);
        self.refresh_power_state();
        Ok(report)
    }

    fn restore_autotune_backup(&mut self) -> Result<(), String> {
        let Some(index) = self.runs.autotune.dirty else {
            return Ok(());
        };
        let backup = self
            .runs
            .backup
            .as_ref()
            .ok_or("AutoTune backup is unavailable")?;
        let candidate = &self.runs.autotune.state.candidates[index];
        let base = &backup.hardware.tuning;
        // Only restore settings AutoTune could have written.
        let restore = TuningParams {
            stapm_limit_mw: candidate.tuning.stapm_limit_mw.and(base.stapm_limit_mw),
            slow_limit_mw: candidate.tuning.slow_limit_mw.and(base.slow_limit_mw),
            fast_limit_mw: candidate.tuning.fast_limit_mw.and(base.fast_limit_mw),
            cpu_boost_hint: candidate.tuning.cpu_boost_hint.and(base.cpu_boost_hint),
            ..Default::default()
        };
        let changed = &candidate.windows_power;
        let win = &backup.hardware.windows_power;
        let restore_windows = if changed == &WindowsPowerConfig::default() {
            WindowsPowerConfig::default()
        } else {
            let current = self.power.read_state().ok();
            WindowsPowerConfig {
                power_plan_guid: win.power_plan_guid.clone().filter(|plan| {
                    current
                        .as_ref()
                        .is_none_or(|state| !plan.eq_ignore_ascii_case(&state.active_plan_guid))
                }),
                power_mode: win.power_mode,
                boost_mode: changed.boost_mode.and(win.boost_mode),
                epp_percent: changed.epp_percent.and(win.epp_percent),
                dc_boost_mode: changed.dc_boost_mode.and(win.dc_boost_mode),
                dc_epp_percent: changed.dc_epp_percent.and(win.dc_epp_percent),
                ..Default::default()
            }
        };
        let profile_id = backup.hardware.profile_id.clone();
        let hardware = apply_hardware(self, &profile_id, &restore);
        let windows = apply_windows(&mut *self.power, &restore_windows, true);
        match (hardware, windows) {
            (Ok(_), Ok(_)) => {}
            (Err(hw), Err(win)) => return Err(format!("Hardware: {hw}. Windows power: {win}")),
            (Err(err), _) | (_, Err(err)) => return Err(err),
        }
        let backup = self.runs.backup.as_ref().expect("AutoTune backup");
        self.runs.autotune.dirty = None;
        self.last_verified_limits
            .clone_from(&backup.last_verified_limits);
        self.last_applied_source
            .clone_from(&backup.last_applied_source);
        self.requested_vs_actual
            .clone_from(&backup.requested_vs_actual);
        let profile_changed = self.config.active_profile_id != profile_id;
        self.config.active_profile_id = profile_id;
        self.refresh_power_state();
        if profile_changed {
            self.save_config();
        }
        self.sync_tray();
        Ok(())
    }

    fn stop_autotune(&mut self, phase: BenchmarkPhase, message: &str) -> Result<(), String> {
        if self.runs.autotune.running() {
            self.runs.benchmarks.cancel();
        }
        self.runs.autotune.stage = None;
        self.runs.target = None;
        let outcome = self.restore_autotune_backup();
        let state = &mut self.runs.autotune.state;
        state.phase = phase;
        state.status_message = message.into();
        state.error = (phase == BenchmarkPhase::Failed).then(|| message.into());
        if let Err(err) = outcome {
            let error = format!("{message}. AutoTune rollback could not be verified: {err}");
            state.phase = BenchmarkPhase::Failed;
            state.error = Some(error.clone());
            return Err(error);
        }
        Ok(())
    }

    pub(super) fn cancel_autotune(&mut self) -> Result<(), String> {
        if !self.runs.autotune.running() {
            return Err("AutoTune is not running".into());
        }
        self.stop_autotune(
            BenchmarkPhase::Cancelled,
            "AutoTune cancelled and original settings restored",
        )
    }

    pub(super) fn rollback_autotune(&mut self) -> Result<(), String> {
        if self.runs.backup.is_none() {
            return Err("No AutoTune backup is available".into());
        }
        self.stop_autotune(
            BenchmarkPhase::Cancelled,
            "Original AutoTune settings restored",
        )
    }

    pub(super) fn stop_autotune_for(&mut self, message: &str) -> Result<(), String> {
        if self.runs.autotune.running() || self.runs.autotune.dirty.is_some() {
            return self.stop_autotune(BenchmarkPhase::Cancelled, message);
        }
        Ok(())
    }

    pub(super) fn apply_autotune_best(&mut self, save_name: Option<String>) -> Result<(), String> {
        if self.runs.autotune.dirty.is_some() {
            return Err("The winning candidate is already applied".into());
        }
        let state = &self.runs.autotune.state;
        if state.phase != BenchmarkPhase::Completed {
            return Err("Complete an AutoTune session before applying a result".into());
        }
        let best = state
            .best_candidate_index
            .ok_or("No candidate beat the baseline")?;
        let index = state
            .candidates
            .iter()
            .position(|result| result.index == best)
            .ok_or("Winning AutoTune candidate is unavailable")?;
        let mut saved_config = None;
        if let Some(name) = save_name {
            let result = &state.candidates[index];
            let mut next = self.config.clone();
            let installed = profiles::insert_custom(
                &mut next.profiles,
                Profile {
                    name,
                    description: "Selected by benchmark-driven AutoTune".into(),
                    tuning: result.tuning.clone(),
                    windows_power: result.windows_power.clone(),
                    ..Default::default()
                },
            )
            .map_err(|err| err.to_string())?;
            next.active_profile_id = installed.id;
            saved_config = Some(next);
        }
        let report = match self.apply_candidate(index) {
            Ok(report) => report,
            Err(err) => {
                let rollback = self.stop_autotune(BenchmarkPhase::Failed, &err);
                return Err(rollback.err().unwrap_or(err));
            }
        };
        if let Some(config) = saved_config {
            if self.persist_config
                && let Err(err) = config::save_config_atomic(&self.config_path, &config)
            {
                let err = err.to_string();
                let rollback = self.stop_autotune(BenchmarkPhase::Failed, &err);
                return Err(rollback.err().unwrap_or(err));
            }
            self.config = config;
        }
        self.requested_vs_actual = Some(report);
        self.runs.autotune.state.status_message = "Applied the winning AutoTune candidate".into();
        self.sync_tray();
        Ok(())
    }
    /// Drive benchmark and AutoTune work using a monotonic clock.
    pub fn tick_autotune(&mut self, now: Instant) {
        if self
            .runs
            .target
            .as_ref()
            .is_some_and(|target| !target.alive())
        {
            self.fail_autotune("AutoTune target exited");
            return;
        }
        if self
            .performance_deadline(now)
            .is_none_or(|deadline| deadline > now)
        {
            return;
        }
        let telemetry = self
            .runs
            .benchmarks
            .needs_sample(now)
            .then(|| self.refresh_telemetry());
        let record = self.runs.benchmarks.poll(now, telemetry.as_ref());
        let Some(stage) = self.runs.autotune.stage else {
            if let Some(record) = record
                && let Err(err) = self.runs.benchmarks.record(record)
            {
                self.runs.benchmarks.state.error = Some(err.clone());
                self.push_event(EventSeverity::Error, "benchmark", err);
            }
            return;
        };
        if telemetry.is_some()
            && let Some(backup) = &self.runs.backup
            && (self.power_state.ac_online != backup.hardware.ac_online
                || backup
                    .hardware
                    .windows_power
                    .power_plan_guid
                    .as_ref()
                    .is_some_and(|plan| {
                        !plan.eq_ignore_ascii_case(&self.power_state.active_plan_guid)
                    }))
        {
            self.fail_autotune("Power source or plan changed during the benchmark");
            return;
        }
        if telemetry
            .as_ref()
            .and_then(|snap| snap.tctl_temp_c)
            .is_some_and(|temp| temp >= self.runs.autotune.thermal_ceiling_c)
        {
            if let Stage::Trial(index) = stage {
                self.runs.benchmarks.cancel();
                self.reject_trial(
                    index,
                    "CPU temperature reached the AutoTune thermal ceiling".into(),
                );
            } else {
                self.fail_autotune("Baseline temperature reached the AutoTune thermal ceiling");
            }
            return;
        }
        if matches!(stage, Stage::Baseline | Stage::Trial(_))
            && self.runs.benchmarks.state.phase == BenchmarkPhase::Failed
        {
            let error = self
                .runs
                .benchmarks
                .state
                .error
                .clone()
                .unwrap_or_else(|| "Benchmark failed".into());
            self.fail_autotune(&error);
            return;
        }
        match stage {
            Stage::Baseline => {
                if let Some(record) = record {
                    self.finish_baseline(record);
                }
            }
            Stage::Next(index) => {
                if index >= self.runs.autotune.state.candidates.len() {
                    let state = &mut self.runs.autotune.state;
                    state.phase = BenchmarkPhase::Completed;
                    state.best_candidate_index = state
                        .candidates
                        .iter()
                        .filter(|result| result.accepted)
                        .max_by(|left, right| left.score.total_cmp(&right.score))
                        .map(|result| result.index);
                    state.status_message = if state.best_candidate_index.is_some() {
                        "AutoTune complete. Original settings restored. A candidate is ready to apply."
                    } else {
                        "AutoTune complete. Baseline settings retained."
                    }.into();
                    self.runs.autotune.stage = None;
                    self.runs.target = None;
                    return;
                }
                let state = &mut self.runs.autotune.state;
                state.current_step = index as u32 + 2;
                state
                    .current_candidate_name
                    .clone_from(&state.candidates[index].name);
                state.status_message = "Applying candidate and settling".into();
                match self.apply_candidate(index) {
                    Ok(_) => {
                        let settle = if self.is_mock {
                            Duration::from_millis(10)
                        } else {
                            Duration::from_secs(1)
                        };
                        self.runs.autotune.stage = Some(Stage::Settling(index, now + settle));
                    }
                    Err(err) => self.reject_trial(index, err),
                }
            }
            Stage::Settling(index, deadline) if now >= deadline => {
                let snap = self.refresh_telemetry();
                if snap
                    .tctl_temp_c
                    .is_some_and(|temp| temp >= self.runs.autotune.thermal_ceiling_c)
                {
                    self.reject_trial(
                        index,
                        "CPU temperature reached the AutoTune thermal ceiling while settling"
                            .into(),
                    );
                    return;
                }
                let config = self
                    .runs
                    .autotune
                    .benchmark_config(&format!("AutoTune trial {}", index + 1));
                let scale = match index {
                    0 => 1.025,
                    1 => 0.94,
                    _ => 0.985,
                };
                match self.begin_capture(config, now, scale) {
                    Ok(()) => {
                        self.runs.autotune.stage = Some(Stage::Trial(index));
                        self.runs.autotune.state.status_message =
                            "Capturing candidate benchmark".into();
                    }
                    Err(error) => self.fail_autotune(&error),
                }
            }
            Stage::Trial(index) => {
                if let Some(record) = record {
                    self.finish_trial(index, record);
                }
            }
            Stage::Settling(..) => {}
        }
    }

    fn finish_baseline(&mut self, mut record: BenchmarkRecord) {
        let state = &mut self.runs.autotune.state;
        let config = state.config.as_ref().expect("AutoTune configuration");
        if record.metrics.frame_count < 10
            || autotune::score(config.objective, &record.metrics).is_none()
        {
            self.fail_autotune(
                "Baseline did not capture enough usable measurements for the objective",
            );
            return;
        }
        // Raising CPU limits requires measured thermal headroom.
        if record.metrics.peak_cpu_temp_c.is_none() {
            state.candidates.retain(|candidate| {
                candidate.tuning == TuningParams::default()
                    && candidate.windows_power.boost_mode.is_none()
                    && candidate.windows_power.dc_boost_mode.is_none()
            });
            state.total_steps = state.candidates.len() as u32 + 1;
        }
        record.is_baseline = true;
        state.baseline = Some(record);
        self.runs.autotune.stage = Some(Stage::Next(0));
    }

    fn finish_trial(&mut self, index: usize, record: BenchmarkRecord) {
        let state = &mut self.runs.autotune.state;
        let config = state.config.as_ref().expect("AutoTune configuration");
        let baseline = &state.baseline.as_ref().expect("AutoTune baseline").metrics;
        let score = autotune::score(config.objective, baseline).expect("scored baseline");
        autotune::evaluate(
            &mut state.candidates[index],
            record.metrics,
            config.objective,
            score,
            config.min_improvement_pct,
            self.runs.autotune.thermal_ceiling_c,
        );
        self.advance_after_trial(index);
    }

    fn reject_trial(&mut self, index: usize, error: String) {
        self.runs.autotune.state.candidates[index].rejection_reason = Some(error);
        self.advance_after_trial(index);
    }

    fn advance_after_trial(&mut self, index: usize) {
        match self.restore_autotune_backup() {
            Ok(()) => self.runs.autotune.stage = Some(Stage::Next(index + 1)),
            Err(err) => self.fail_autotune(&format!("Candidate rollback failed: {err}")),
        }
    }

    fn fail_autotune(&mut self, message: &str) {
        let error = self.stop_autotune(BenchmarkPhase::Failed, message).err();
        self.push_event(
            EventSeverity::Error,
            "autotune",
            error.as_deref().unwrap_or(message),
        );
    }
}

fn require_verified(entries: &[ryzentunerz_common::ParamReadback]) -> Result<(), String> {
    if let Some(entry) = entries
        .iter()
        .find(|entry| entry.status != ApplyParamStatus::Applied)
    {
        return Err(format!(
            "{} failed verification ({:?}, requested {:?}, readback {:?})",
            entry.name, entry.status, entry.requested, entry.actual
        ));
    }
    Ok(())
}

fn apply_hardware(
    app: &mut CoreApp,
    id: &str,
    tuning: &TuningParams,
) -> Result<RequestedVsActual, String> {
    let report = safety::apply_safe_tuning(
        &mut *app.backend,
        id,
        tuning,
        &app.hardware,
        &app.capabilities,
        &app.config.consent,
    )
    .map_err(|err| err.to_string())?;
    require_verified(&report.entries)?;
    Ok(report)
}

fn apply_windows(
    power: &mut dyn PowerProvider,
    cfg: &WindowsPowerConfig,
    ac: bool,
) -> Result<Vec<ryzentunerz_common::ParamReadback>, String> {
    let entries = power
        .apply_windows_config_with_readback(cfg, ac)
        .map_err(|err| err.to_string())?;
    require_verified(&entries)?;
    if cfg.power_mode.is_some() || cfg.power_plan_guid.is_some() {
        let state = power.read_state().map_err(|err| err.to_string())?;
        if cfg
            .power_mode
            .is_some_and(|mode| state.active_power_mode != mode)
            || cfg
                .power_plan_guid
                .as_ref()
                .is_some_and(|plan| !plan.eq_ignore_ascii_case(&state.active_plan_guid))
        {
            return Err("Windows power mode or plan did not match readback".into());
        }
    }
    Ok(entries)
}

impl Drop for CoreApp {
    fn drop(&mut self) {
        self.runs.benchmarks.cancel();
        if let Err(err) = self.stop_autotune_for("Daemon exit") {
            eprintln!("{err}");
        }
    }
}
