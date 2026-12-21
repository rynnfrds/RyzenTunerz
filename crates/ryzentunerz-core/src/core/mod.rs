mod app_boost;
pub mod ipc_server;
mod performance;

use crate::{
    adaptive::AdaptiveEngine,
    adlx::Adlx,
    backend::{self, HardwareBackend, MockHardwareBackend},
    benchmark::Benchmarks,
    config, cooling,
    diagnostics::{DiagnosticsEngine, ForegroundCpuSampler},
    events::{self, SystemEvent},
    hardware, memory,
    monitoring::TelemetryCollector,
    osd::OsdController,
    power::{MockPowerProvider, PowerError, PowerProvider, Win32PowerProvider},
    process_opt::BackgroundEfficiencyManager,
    profiles, safety,
    tray::{TrayCommand, TrayController, TrayHandle, TrayViewModel},
};
use ipc_server::{IpcEnvelope, IpcServerHandle, send_ipc_request, spawn_ipc_server};
use ryzentunerz_common::{
    ActiveAppOverride, AdvancedProcessorPowerRequest, AppRule, ApplyParamStatus, Capabilities,
    CoolingStatus, CoreStatusSnapshot, DiagnosticsSummary, EventLogEntry, EventSeverity,
    HardwareInfo, IpcRequest, IpcResponse, MOCK_PIPE_NAME, MemoryBandwidthResult,
    MemoryDiagnostics, OemSnapshotSource, OsdConfig, OsdMetrics, PIPE_NAME, PowerState, Profile,
    ProfileKind, RequestedVsActual, RunningAppInfo, RyzenTunerzConfig, SecurityStatus,
    TelemetrySnapshot, TuningParams, WindowsPowerConfig, shutdown_event_name,
};
use std::{
    collections::VecDeque,
    env,
    ffi::OsStr,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::Command,
    ptr::null,
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use thiserror::Error;
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE},
    System::Threading::{CreateEventW, CreateMutexW, ResetEvent, SetEvent},
};

const MAX_EVENT_LOG: usize = 100;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("Another RyzenTunerz instance is already running.")]
    AlreadyRunning,
    #[error("Core I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Configuration error: {0}")]
    Config(#[from] config::ConfigError),
    #[error("Tray initialization failed: {0}")]
    Tray(String),
    #[error("IPC error: {0}")]
    Ipc(String),
    #[error("{0}")]
    Message(String),
}

enum CoreMsg {
    Tray(TrayCommand),
    System(SystemEvent),
    Ipc(Box<IpcEnvelope>),
}

struct SingleInstanceGuard(HANDLE);

impl SingleInstanceGuard {
    fn acquire(name: &str) -> Result<Self, CoreError> {
        let wide: Vec<u16> = OsStr::new(name).encode_wide().chain([0]).collect();
        let handle = unsafe { CreateMutexW(null(), 1, wide.as_ptr()) };
        if handle.is_null() {
            return Err(CoreError::Io(std::io::Error::last_os_error()));
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                CloseHandle(handle);
            }
            return Err(CoreError::AlreadyRunning);
        }
        Ok(Self(handle))
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

struct ShutdownEvent(HANDLE);

impl ShutdownEvent {
    fn create(pipe_name: &str) -> Result<Self, CoreError> {
        let name: Vec<u16> = shutdown_event_name(pipe_name)
            .encode_utf16()
            .chain([0])
            .collect();
        let handle = unsafe { CreateEventW(null(), 1, 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        let event = Self(handle);
        if unsafe { ResetEvent(event.0) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(event)
    }
}

impl Drop for ShutdownEvent {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn is_editable_preset(profile: &Profile) -> bool {
    profile.is_builtin && profiles::PRESETS.iter().any(|(id, _)| *id == profile.id)
}

fn attach_parent_console() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AttachConsole(dw_process_id: u32) -> i32;
    }
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

fn current_windows_power_from_state(state: &PowerState) -> WindowsPowerConfig {
    WindowsPowerConfig {
        power_mode: state
            .overlay_supported_on_active_plan
            .then_some(state.active_power_mode),
        power_plan_guid: Some(state.active_plan_guid.clone()),
        boost_mode: state.ac_boost_mode,
        min_processor_state: state.ac_min_state,
        max_processor_state: state.ac_max_state,
        max_freq_mhz: state.ac_max_freq_mhz,
        min_parked_cores_pct: state.ac_min_parked_cores_pct,
        dc_boost_mode: state.dc_boost_mode,
        dc_min_processor_state: state.dc_min_state,
        dc_max_processor_state: state.dc_max_state,
        dc_max_freq_mhz: state.dc_max_freq_mhz,
        dc_min_parked_cores_pct: state.dc_min_parked_cores_pct,
        epp_percent: state.ac_epp_percent,
        dc_epp_percent: state.dc_epp_percent,
        perf_inc_policy: state.ac_perf_inc_policy,
        dc_perf_inc_policy: state.dc_perf_inc_policy,
        perf_dec_policy: state.ac_perf_dec_policy,
        dc_perf_dec_policy: state.dc_perf_dec_policy,
        perf_inc_threshold_pct: state.ac_perf_inc_threshold_pct,
        dc_perf_inc_threshold_pct: state.dc_perf_inc_threshold_pct,
        perf_dec_threshold_pct: state.ac_perf_dec_threshold_pct,
        dc_perf_dec_threshold_pct: state.dc_perf_dec_threshold_pct,
        perf_inc_time: state.ac_perf_inc_time,
        dc_perf_inc_time: state.dc_perf_inc_time,
        perf_dec_time: state.ac_perf_dec_time,
        dc_perf_dec_time: state.dc_perf_dec_time,
        max_parked_cores_pct: state.ac_max_parked_cores_pct,
        dc_max_parked_cores_pct: state.dc_max_parked_cores_pct,
        core_parking_inc_policy: state.ac_core_parking_inc_policy,
        dc_core_parking_inc_policy: state.dc_core_parking_inc_policy,
        core_parking_dec_policy: state.ac_core_parking_dec_policy,
        dc_core_parking_dec_policy: state.dc_core_parking_dec_policy,
    }
}

fn update_processor_capabilities(caps: &mut Capabilities, state: &PowerState) {
    caps.epp = state.windows_capabilities.epp;
    caps.perf_scaling_policies = state.windows_capabilities.perf_policies;
    caps.core_parking_policies = state.windows_capabilities.core_parking_policies;
}

fn applied_setting(entry: &ryzentunerz_common::ParamReadback) -> bool {
    matches!(
        entry.status,
        ApplyParamStatus::Applied | ApplyParamStatus::ClampedByFirmware
    )
}

fn verified_limits_from_report(report: &RequestedVsActual) -> Option<TuningParams> {
    use ryzentunerz_common::CpuPowerHint;

    let mut verified = TuningParams::default();
    let mut any = false;
    for entry in &report.entries {
        if !matches!(
            entry.status,
            ApplyParamStatus::Applied | ApplyParamStatus::ClampedByFirmware
        ) {
            continue;
        }
        let Some(val) = entry.actual.filter(|v| v.is_finite()) else {
            continue;
        };
        if entry.name == "cpu_boost_hint" {
            verified.cpu_boost_hint = match val {
                0.0 => Some(CpuPowerHint::PowerSaving),
                1.0 => Some(CpuPowerHint::MaxPerformance),
                _ => continue,
            };
            any = true;
            continue;
        }
        if val <= 0.0 || val >= f64::from(u32::MAX) {
            continue;
        }
        let rounded = val.round() as u32;
        let slot = match entry.name.as_str() {
            "stapm_limit_mw" => &mut verified.stapm_limit_mw,
            "slow_limit_mw" => &mut verified.slow_limit_mw,
            "fast_limit_mw" => &mut verified.fast_limit_mw,
            "tctl_temp_c" => &mut verified.tctl_temp_c,
            "stapm_time_s" => &mut verified.stapm_time_s,
            "slow_time_s" => &mut verified.slow_time_s,
            "vrm_current_ma" => &mut verified.vrm_current_ma,
            "vrmmax_current_ma" => &mut verified.vrmmax_current_ma,
            "vrmsoc_current_ma" => &mut verified.vrmsoc_current_ma,
            "vrmsocmax_current_ma" => &mut verified.vrmsocmax_current_ma,
            "apu_skin_temp_c" => &mut verified.apu_skin_temp_c,
            "dgpu_skin_temp_c" => &mut verified.dgpu_skin_temp_c,
            "min_gfxclk_mhz" => &mut verified.min_gfxclk_mhz,
            "max_gfxclk_mhz" => &mut verified.max_gfxclk_mhz,
            "min_fclk_mhz" => &mut verified.min_fclk_mhz,
            "max_fclk_mhz" => &mut verified.max_fclk_mhz,
            _ => continue,
        };
        *slot = Some(rounded);
        any = true;
    }
    any.then_some(verified)
}

#[derive(Clone)]
enum LastAppliedSource {
    Profile(String),
    AdHoc(Box<(TuningParams, WindowsPowerConfig)>),
}

struct AppRuleTarget {
    pid: u32,
    exe_name: String,
    full_path: String,
}

#[derive(Default)]
struct AdaptivePowerChange {
    plan: String,
    ac: bool,
    original: AdvancedProcessorPowerRequest,
    applied: AdvancedProcessorPowerRequest,
}

fn adaptive_windows_state(power: &PowerState, ac: bool) -> AdvancedProcessorPowerRequest {
    let (epp_percent, boost_mode) = if ac {
        (power.ac_epp_percent, power.ac_boost_mode)
    } else {
        (power.dc_epp_percent, power.dc_boost_mode)
    };
    AdvancedProcessorPowerRequest {
        epp_percent,
        boost_mode,
        ..Default::default()
    }
}

pub struct CoreApp {
    is_mock: bool,
    adlx: Adlx,
    runs: performance::PerformanceRuns,
    persist_config: bool,
    config_path: PathBuf,
    config: RyzenTunerzConfig,
    hardware: HardwareInfo,
    security: SecurityStatus,
    backend: Box<dyn HardwareBackend>,
    capabilities: Capabilities,
    power: Box<dyn PowerProvider>,
    power_state: PowerState,
    telemetry_collector: TelemetryCollector,
    latest_telemetry: Option<TelemetrySnapshot>,
    telemetry_subscribed: bool,
    adaptive_engine: AdaptiveEngine,
    adaptive_power_changes: Vec<AdaptivePowerChange>,
    diagnostics_engine: DiagnosticsEngine,
    foreground_cpu: ForegroundCpuSampler,
    diagnostics: DiagnosticsSummary,
    memory: MemoryDiagnostics,
    cooling: CoolingStatus,
    last_memory_benchmark: Option<MemoryBandwidthResult>,
    background_efficiency: BackgroundEfficiencyManager,
    automation_ac_online: bool,
    low_battery_triggered: bool,
    active_app_override: Option<ActiveAppOverride>,
    app_boost: app_boost::AppBoost,
    app_rule_target: Option<AppRuleTarget>,
    osd: OsdController,
    osd_window_allowed: bool,
    foreground_pid: Option<u32>,
    foreground_exe: Option<String>,
    last_verified_limits: Option<TuningParams>,
    last_applied_source: Option<LastAppliedSource>,
    requested_vs_actual: Option<RequestedVsActual>,
    recent_events: VecDeque<EventLogEntry>,
    tray_handle: Option<TrayHandle>,
    mock_ac_override: Option<bool>,
    mock_battery_override: Option<u8>,
}

impl CoreApp {
    pub fn new(is_mock: bool, explicit_config: Option<&Path>) -> Result<Self, CoreError> {
        let persist_config = !is_mock || explicit_config.is_some();
        let config_path = config::resolve_config_path(explicit_config);
        let load = if persist_config {
            config::load_config(&config_path)
        } else {
            config::ConfigLoadResult {
                config: RyzenTunerzConfig::default(),
                path: config_path.clone(),
                warning: Some("Mock mode running with isolated in-memory configuration.".into()),
                recovered_from_corrupt: false,
            }
        };
        let hw = if is_mock {
            MockHardwareBackend::hardware_info()
        } else {
            hardware::detect_hardware()
        };
        let security = hardware::detect_security_status(
            load.config.ryzenadj_dll_path.as_deref(),
            load.config.ryzenadj_cli_path.as_deref(),
        );
        let backend = backend::create_backend(is_mock, &hw, &security);
        let power: Box<dyn PowerProvider> = if is_mock {
            Box::new(MockPowerProvider::default())
        } else {
            Box::new(Win32PowerProvider::new())
        };
        Self::with_providers_ext(
            is_mock,
            persist_config,
            config_path,
            load,
            hw,
            security,
            backend,
            power,
        )
    }

    pub fn with_providers(
        is_mock: bool,
        config_path: PathBuf,
        load: config::ConfigLoadResult,
        hardware: HardwareInfo,
        security: SecurityStatus,
        backend: Box<dyn HardwareBackend>,
        power: Box<dyn PowerProvider>,
    ) -> Result<Self, CoreError> {
        Self::with_providers_ext(
            is_mock,
            true,
            config_path,
            load,
            hardware,
            security,
            backend,
            power,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn with_providers_ext(
        is_mock: bool,
        persist_config: bool,
        config_path: PathBuf,
        load: config::ConfigLoadResult,
        mut hardware: HardwareInfo,
        security: SecurityStatus,
        mut backend: Box<dyn HardwareBackend>,
        power: Box<dyn PowerProvider>,
    ) -> Result<Self, CoreError> {
        if hardware.bios_if_ver.is_none() {
            hardware.bios_if_ver = backend.bios_if_ver();
        }
        let backend_available = backend.status().available;
        let capabilities = hardware::effective_capabilities(hardware.family, backend_available);

        let mut events = VecDeque::with_capacity(MAX_EVENT_LOG);
        if let Some(warn) = load.warning {
            events.push_back(EventLogEntry {
                timestamp_unix_ms: now_unix_ms(),
                severity: EventSeverity::Warning,
                category: "config".into(),
                message: warn,
            });
        }

        let (power_state, oem_win_power) = match power.read_state() {
            Ok(state) => {
                let win = current_windows_power_from_state(&state);
                (state, win)
            }
            Err(err) => {
                events.push_back(EventLogEntry {
                    timestamp_unix_ms: now_unix_ms(),
                    severity: EventSeverity::Warning,
                    category: "power".into(),
                    message: format!(
                        "Could not read Windows power state on startup; omitting Windows settings from OEM snapshot: {err}"
                    ),
                });
                (PowerState::default(), WindowsPowerConfig::default())
            }
        };

        let mut capabilities = capabilities;
        update_processor_capabilities(&mut capabilities, &power_state);
        let mut cfg = load.config;

        let mut dirty = false;
        let needs_oem = cfg
            .oem_snapshot
            .as_ref()
            .is_none_or(|o| o.family != hardware.family || o.cpu_brand != hardware.brand_name);
        let retry_unverified_oem = !needs_oem
            && backend_available
            && cfg
                .oem_snapshot
                .as_ref()
                .is_some_and(|o| !o.verified || o.source == OemSnapshotSource::FamilyRatedFallback);
        let mut oem_snapshot_upgraded = false;
        if needs_oem {
            let snap = safety::capture_oem_snapshot(&mut *backend, &hardware, oem_win_power);
            cfg.oem_snapshot = Some(snap);
            dirty = true;
        } else if retry_unverified_oem {
            let windows_power = cfg
                .oem_snapshot
                .as_ref()
                .expect("retry requires an existing OEM snapshot")
                .windows_power
                .clone();
            let snap = safety::capture_oem_snapshot(&mut *backend, &hardware, windows_power);
            if snap.verified {
                cfg.oem_snapshot = Some(snap);
                dirty = true;
                oem_snapshot_upgraded = true;
            }
        }

        let oem_snapshot = cfg
            .oem_snapshot
            .clone()
            .expect("OEM snapshot is always populated above");
        let before_profiles = cfg.profiles.clone();
        profiles::ensure_builtin_profiles(&mut cfg.profiles, &oem_snapshot, &hardware);
        if !needs_oem && !oem_snapshot_upgraded {
            for profile in before_profiles
                .iter()
                .filter(|profile| is_editable_preset(profile))
            {
                if safety::validate_tuning_params(
                    &profile.tuning,
                    &hardware,
                    &capabilities,
                    &cfg.consent,
                )
                .is_ok()
                {
                    let _ = profiles::upsert_profile(&mut cfg.profiles, profile.clone());
                }
            }
        }
        if cfg.profiles != before_profiles {
            dirty = true;
        }

        if profiles::find_profile(&cfg.profiles, &cfg.active_profile_id).is_none() {
            cfg.active_profile_id = "oem_default".into();
            dirty = true;
        }
        config::normalize_config(&mut cfg);

        let firmware = if is_mock {
            Vec::new()
        } else {
            hardware::smbios::read()
        };
        let memory = if is_mock {
            MemoryDiagnostics::default()
        } else {
            memory::inspect(
                &firmware,
                hardware.gpus.iter().any(|gpu| {
                    !gpu.is_discrete && gpu.vendor == ryzentunerz_common::GpuVendor::Amd
                }),
            )
        };
        let cooling = cooling::inspect(&firmware);
        let adlx = if is_mock {
            Adlx::default()
        } else {
            Adlx::probe(&hardware.gpus)
        };
        let (benchmarks, benchmark_warning) =
            Benchmarks::load((persist_config && !is_mock).then_some(config_path.as_path()));
        let mut app = Self {
            is_mock,
            adlx,
            runs: performance::PerformanceRuns {
                benchmarks,
                ..Default::default()
            },
            persist_config,
            config_path,
            config: cfg,
            hardware,
            security,
            backend,
            capabilities,
            power,
            automation_ac_online: power_state.ac_online,
            power_state,
            telemetry_collector: TelemetryCollector::new(),
            latest_telemetry: None,
            telemetry_subscribed: false,
            adaptive_engine: AdaptiveEngine::new(),
            adaptive_power_changes: Vec::new(),
            diagnostics_engine: DiagnosticsEngine::default(),
            foreground_cpu: ForegroundCpuSampler::default(),
            diagnostics: DiagnosticsSummary::default(),
            memory,
            cooling,
            last_memory_benchmark: None,
            background_efficiency: if is_mock {
                BackgroundEfficiencyManager::default()
            } else {
                BackgroundEfficiencyManager::win32()
            },
            low_battery_triggered: false,
            active_app_override: None,
            app_boost: app_boost::AppBoost::default(),
            app_rule_target: None,
            osd: OsdController::new(),
            osd_window_allowed: false,
            foreground_pid: None,
            foreground_exe: None,
            last_verified_limits: None,
            last_applied_source: None,
            requested_vs_actual: None,
            recent_events: events,
            tray_handle: None,
            mock_ac_override: None,
            mock_battery_override: None,
        };

        app.refresh_optional_capabilities();
        cooling::enrich_adlx(&mut app.cooling, app.adlx.status());
        if let Some(warning) = benchmark_warning {
            app.push_event(EventSeverity::Warning, "benchmark", warning);
        }

        app.push_event(
            EventSeverity::Info,
            "core",
            format!(
                "Initialized on {} ({}) using {}",
                app.hardware.brand_name,
                app.hardware.family.display_name(),
                app.backend.kind().display_name()
            ),
        );

        if dirty
            && app.persist_config
            && let Err(err) = config::save_config_atomic(&app.config_path, &app.config)
        {
            app.push_event(
                EventSeverity::Warning,
                "config",
                format!("Could not persist initial configuration: {err}"),
            );
        }

        if !app.is_mock && app.config.apply_profile_on_startup {
            let startup_id = app.config.active_profile_id.clone();
            if let Err(err) = app.apply_profile_internal(&startup_id, false) {
                app.push_event(
                    EventSeverity::Warning,
                    "startup",
                    format!("Startup profile apply failed: {err}"),
                );
            }
        }

        app.sync_osd();
        Ok(app)
    }

    pub fn set_tray_handle(&mut self, handle: TrayHandle) {
        handle.update_hotkeys(self.config.hotkeys.clone());
        self.tray_handle = Some(handle);
        self.sync_tray();
    }

    pub fn hardware(&self) -> &HardwareInfo {
        &self.hardware
    }

    pub fn security(&self) -> &SecurityStatus {
        &self.security
    }

    pub fn config(&self) -> &RyzenTunerzConfig {
        &self.config
    }

    pub fn active_app_override(&self) -> Option<&ActiveAppOverride> {
        self.active_app_override.as_ref()
    }

    pub fn effective_profile_id(&self) -> String {
        self.active_app_override.as_ref().map_or_else(
            || self.config.active_profile_id.clone(),
            |o| o.profile_id.clone(),
        )
    }

    pub fn backend_mut(&mut self) -> &mut dyn HardwareBackend {
        &mut *self.backend
    }

    pub fn power_mut(&mut self) -> &mut dyn PowerProvider {
        &mut *self.power
    }

    pub fn status_snapshot(&self) -> CoreStatusSnapshot {
        CoreStatusSnapshot {
            version: env!("CARGO_PKG_VERSION").into(),
            is_mock: self.is_mock,
            hardware: self.hardware.clone(),
            capabilities: self.capabilities.clone(),
            security: self.security.clone(),
            backend: self.backend.status(),
            power: self.power_state.clone(),
            active_profile_id: self.config.active_profile_id.clone(),
            effective_profile_id: self.effective_profile_id(),
            active_app_override: self.active_app_override.clone(),
            requested_vs_actual: self.requested_vs_actual.clone(),
            adaptive_state: self.adaptive_engine.state(),
            telemetry: self.latest_telemetry.clone(),
            diagnostics: self.diagnostics.clone(),
            memory: self.memory.clone(),
            cooling: self.cooling.clone(),
            last_memory_benchmark: self.last_memory_benchmark.clone(),
            osd_status: self.osd.status(),
            config: self.config.clone(),
            recent_events: self.recent_events.iter().cloned().collect(),
            adlx: self.adlx.status().clone(),
            benchmark: self.runs.benchmarks.state.clone(),
            benchmark_history: self.runs.benchmarks.history.clone(),
            autotune: self.runs.autotune.state.clone(),
        }
    }

    pub fn tray_view_model(&self) -> TrayViewModel {
        let effective_id = self.effective_profile_id();
        let active_profile = profiles::find_profile(&self.config.profiles, &effective_id);
        let active_name = active_profile
            .map(|p| p.name.clone())
            .unwrap_or_else(|| effective_id.clone());
        let active_kind = active_profile
            .map(|p| p.kind)
            .unwrap_or(ProfileKind::Balanced);
        let custom_profiles = self
            .config
            .profiles
            .iter()
            .filter(|p| !p.is_builtin)
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect();

        TrayViewModel {
            active_profile_id: effective_id,
            active_profile_name: active_name,
            active_profile_kind: active_kind,
            custom_profiles,
            power_plans: self.power_state.available_plans.clone(),
            power_mode: self.power_state.active_power_mode,
            adaptive_enabled: self.config.adaptive.enabled,
            osd_enabled: self.config.osd.enabled,
            backend_summary: self.backend.kind().display_name().into(),
        }
    }

    fn sync_tray(&self) {
        if let Some(tray) = &self.tray_handle {
            tray.update_view_model(self.tray_view_model());
        }
    }

    fn notify_tray(&self, title: &str, body: &str) {
        if self.config.hotkeys.tray_notifications_enabled
            && let Some(tray) = &self.tray_handle
        {
            tray.show_notification(title, body);
        }
    }

    pub fn set_osd_window_allowed(&mut self, allowed: bool) {
        self.osd_window_allowed = allowed;
        self.sync_osd();
    }

    pub fn shutdown_osd(&mut self) {
        self.osd.shutdown();
    }

    fn sync_osd(&mut self) {
        self.osd
            .apply_config(&self.config.osd, self.osd_window_allowed);
        self.tick_osd();
    }

    fn set_osd_config(&mut self, osd: OsdConfig) {
        self.config.osd = osd;
        config::normalize_config(&mut self.config);
        self.save_config();
        self.sync_osd();
        self.sync_tray();
    }

    fn toggle_osd(&mut self) {
        let mut osd = self.config.osd.clone();
        osd.enabled = !osd.enabled;
        self.set_osd_config(osd);
    }

    pub fn tick_osd(&mut self) {
        if !self.osd.status().active {
            return;
        }
        let pid = events::foreground_pid();
        if pid != self.foreground_pid {
            self.foreground_pid = pid;
            self.foreground_exe = pid.and_then(events::process_image).map(|(exe, _)| exe);
        }
        let telemetry = self.refresh_telemetry();
        let profile_id = self.effective_profile_id();
        let metrics = OsdMetrics {
            profile_name: profiles::find_profile(&self.config.profiles, &profile_id)
                .map_or(profile_id, |profile| profile.name.clone()),
            cpu_temp_c: telemetry.tctl_temp_c,
            power_w: telemetry
                .socket_power_w
                .or(telemetry.fast_value_w)
                .or(telemetry.slow_value_w)
                .or(telemetry.stapm_value_w),
            cpu_avg_mhz: telemetry.core_avg_clk_mhz,
            cpu_peak_mhz: telemetry.core_max_clk_mhz,
            cpu_usage_percent: Some(telemetry.cpu_util_percent),
            ac_online: self.power_state.ac_online,
            battery_percent: self.power_state.battery_percent,
            foreground_pid: self.foreground_pid,
            foreground_exe: self.foreground_exe.clone(),
            fps: telemetry.fps,
            frametime_ms: telemetry.frametime_ms,
            low_1pct_fps: telemetry.low_1pct_fps,
        };
        self.osd.update(&metrics);
    }

    fn push_event(&mut self, severity: EventSeverity, category: &str, message: impl Into<String>) {
        if self.recent_events.len() >= MAX_EVENT_LOG {
            self.recent_events.pop_front();
        }
        self.recent_events.push_back(EventLogEntry {
            timestamp_unix_ms: now_unix_ms(),
            severity,
            category: category.into(),
            message: message.into(),
        });
    }

    fn save_config(&mut self) {
        if !self.persist_config {
            return;
        }
        if let Err(err) = config::save_config_atomic(&self.config_path, &self.config) {
            self.push_event(
                EventSeverity::Warning,
                "config",
                format!(
                    "Failed to save config {}: {err}",
                    self.config_path.display()
                ),
            );
        }
    }

    fn refresh_power_state(&mut self) {
        if let Ok(mut state) = self.power.read_state() {
            if let Some(ac) = self.mock_ac_override {
                state.ac_online = ac;
            }
            if let Some(percent) = self.mock_battery_override {
                state.battery_percent = Some(percent);
            }
            update_processor_capabilities(&mut self.capabilities, &state);
            self.power_state = state;
        }
    }

    pub fn refresh_telemetry(&mut self) -> TelemetrySnapshot {
        self.refresh_power_state();
        let gpu = self.adlx.sample();
        let mut snap = self
            .telemetry_collector
            .sample_with_adlx(&mut *self.backend, gpu);
        if gpu.is_some() {
            cooling::enrich_adlx(&mut self.cooling, self.adlx.status());
        }
        if let Some(ac) = self.mock_ac_override {
            snap.ac_online = ac;
        }
        if let Some(percent) = self.mock_battery_override {
            snap.battery_percent = Some(percent);
        }
        if self.is_mock {
            snap.battery_rate_mw = if let Some(ac) = self.mock_ac_override {
                Some(if ac { 14_000 } else { -11_000 })
            } else {
                self.power_state.battery_rate_mw
            };
            self.power_state.battery_rate_mw = snap.battery_rate_mw;
        }
        if let Some(used) = snap.memory_used_mb {
            self.memory.used_ram_mb = used;
        }
        if let Some(available) = snap.memory_available_mb {
            self.memory.available_ram_mb = available;
        }
        if let Some(pressure) = snap.memory_pressure_percent {
            self.memory.memory_pressure_percent = pressure;
        }
        if !self.is_mock {
            let pid = events::foreground_pid();
            if pid != self.foreground_pid {
                self.foreground_pid = pid;
                self.foreground_exe = pid.and_then(events::process_image).map(|(exe, _)| exe);
            }
        }
        if let Some(pid) = self.foreground_pid
            && let Some((fps, frame, low)) =
                self.osd.frame_metrics(pid, self.foreground_exe.as_deref())
        {
            snap.fps.get_or_insert(fps);
            snap.frametime_ms.get_or_insert(frame);
            snap.low_1pct_fps.get_or_insert(low);
        }
        let foreground_cpu_percent = if self.is_mock {
            None
        } else {
            self.foreground_cpu
                .sample(self.foreground_pid, self.hardware.logical_cores)
        };
        let limit_context = self.thermal_limits();
        self.diagnostics = self.diagnostics_engine.observe(
            &snap,
            &self.hardware,
            &self.memory,
            &OsdMetrics {
                foreground_pid: self.foreground_pid,
                foreground_exe: self.foreground_exe.clone(),
                ..Default::default()
            },
            &limit_context,
            foreground_cpu_percent,
        );
        self.latest_telemetry = Some(snap.clone());
        snap
    }

    fn thermal_limits(&self) -> TuningParams {
        let known = self.last_verified_limits.as_ref();
        let oem = self.config.oem_snapshot.as_ref().map(|oem| &oem.tuning);
        TuningParams {
            tctl_temp_c: known
                .and_then(|t| t.tctl_temp_c)
                .or_else(|| oem.and_then(|t| t.tctl_temp_c)),
            apu_skin_temp_c: known
                .and_then(|t| t.apu_skin_temp_c)
                .or_else(|| oem.and_then(|t| t.apu_skin_temp_c)),
            dgpu_skin_temp_c: known
                .and_then(|t| t.dgpu_skin_temp_c)
                .or_else(|| oem.and_then(|t| t.dgpu_skin_temp_c)),
            ..Default::default()
        }
    }

    fn apply_windows_power_safe(
        &mut self,
        win_cfg: &WindowsPowerConfig,
        report: &mut RequestedVsActual,
        restore_oem: bool,
    ) -> Result<(), String> {
        // OEM snapshots store independent sources. Legacy profiles may use the active source.
        let ac = restore_oem || self.power_state.ac_online;
        let result = match self.power.apply_windows_config_with_readback(win_cfg, ac) {
            Err(PowerError::OverlayUnsupported) => {
                report.warnings.push(
                    "Windows Power Mode skipped because the active Power Plan does not use Balanced personality."
                        .into(),
                );
                let mut fallback = win_cfg.clone();
                fallback.power_mode = None;
                self.power.apply_windows_config_with_readback(&fallback, ac)
            }
            result => result,
        };
        self.refresh_power_state();
        let entries = result.map_err(|err| err.to_string())?;
        report.entries.extend(entries);
        Ok(())
    }

    fn set_processor_power(
        &mut self,
        ac: bool,
        req: &AdvancedProcessorPowerRequest,
    ) -> (IpcResponse, bool) {
        self.release_adaptive_power(None);
        let result = self.power.apply_advanced_processor_settings(ac, req);
        self.refresh_power_state();
        match result {
            Ok(entries) => {
                if !entries.is_empty() {
                    let profile_id = self.effective_profile_id();
                    let mut report = self
                        .requested_vs_actual
                        .take()
                        .filter(|report| report.profile_id == profile_id)
                        .unwrap_or_default();
                    report.profile_id = profile_id;
                    report.applied_at_unix_ms = now_unix_ms();
                    report.entries.retain(|existing| {
                        !entries.iter().any(|entry| entry.name == existing.name)
                    });
                    report.entries.extend(entries);
                    self.requested_vs_actual = Some(report);
                }
                (IpcResponse::Status(Box::new(self.status_snapshot())), false)
            }
            Err(err) => (
                IpcResponse::Error {
                    code: "processor_power_failed".into(),
                    message: err.to_string(),
                },
                false,
            ),
        }
    }

    pub fn apply_profile_internal(
        &mut self,
        profile_id: &str,
        is_app_override: bool,
    ) -> Result<RequestedVsActual, String> {
        self.stop_autotune_for("Profile selection ended AutoTune")?;
        let profile = profiles::find_profile(&self.config.profiles, profile_id)
            .cloned()
            .ok_or_else(|| format!("Profile not found: {profile_id}"))?;

        safety::validate_windows_power(
            &profile.windows_power,
            profile.kind == ProfileKind::OemDefault || self.power_state.ac_online,
        )
        .map_err(|err| err.to_string())?;
        self.reset_adaptive();
        let mut report = safety::apply_safe_tuning(
            &mut *self.backend,
            &profile.id,
            &profile.tuning,
            &self.hardware,
            &self.capabilities,
            &self.config.consent,
        )
        .map_err(|e| e.to_string())?;

        if let Err(err) = self.apply_windows_power_safe(
            &profile.windows_power,
            &mut report,
            profile.kind == ProfileKind::OemDefault,
        ) {
            report
                .warnings
                .push(format!("Windows power update failed: {err}"));
        }

        if !report.firmware_rejections.is_empty() {
            self.push_event(
                EventSeverity::Warning,
                "safety",
                format!(
                    "Profile '{}' firmware rejections: {}",
                    profile.name,
                    report.firmware_rejections.join("; ")
                ),
            );
        } else {
            self.push_event(
                EventSeverity::Info,
                if is_app_override {
                    "app_profile"
                } else {
                    "profile"
                },
                format!("Applied profile '{}'", profile.name),
            );
        }

        self.last_verified_limits = verified_limits_from_report(&report);
        self.last_applied_source = Some(LastAppliedSource::Profile(profile.id.clone()));
        self.requested_vs_actual = Some(report.clone());

        if !is_app_override {
            self.config.active_profile_id = profile.id;
            self.save_config();
        }
        self.sync_tray();
        Ok(report)
    }

    pub fn restore_oem_internal(&mut self) -> Result<RequestedVsActual, String> {
        self.stop_autotune_for("OEM restore ended AutoTune")?;
        self.release_app_boost();
        self.release_background_efficiency();
        self.reset_adaptive();
        let oem = self
            .config
            .oem_snapshot
            .clone()
            .ok_or_else(|| "OEM snapshot is not available.".to_string())?;

        let mut report = safety::restore_oem_settings(
            &mut *self.backend,
            &oem,
            &self.hardware,
            &self.capabilities,
        )
        .map_err(|e| e.to_string())?;

        if let Err(err) = self.apply_windows_power_safe(&oem.windows_power, &mut report, true) {
            report
                .warnings
                .push(format!("OEM Windows power restore failed: {err}"));
        }

        self.active_app_override = None;
        self.config.adaptive.enabled = false;
        self.config.active_profile_id = "oem_default".into();
        self.last_verified_limits = verified_limits_from_report(&report);
        self.last_applied_source = Some(LastAppliedSource::Profile("oem_default".into()));
        self.requested_vs_actual = Some(report.clone());
        self.push_event(
            EventSeverity::Info,
            "safety",
            "Restored OEM default settings",
        );
        self.save_config();
        self.sync_tray();
        Ok(report)
    }

    pub fn handle_system_event(&mut self, event: SystemEvent) {
        if matches!(
            event,
            SystemEvent::Suspend | SystemEvent::Resume | SystemEvent::AcPowerChanged { .. }
        ) && let Err(err) = self.stop_autotune_for("System power change ended AutoTune")
        {
            self.push_event(EventSeverity::Error, "autotune", err);
            return;
        }
        match event {
            SystemEvent::Suspend => {
                self.push_event(EventSeverity::Info, "events", "System suspending");
            }
            SystemEvent::Resume => {
                self.push_event(EventSeverity::Info, "events", "System resumed from sleep");
                if self.config.reapply_on_resume
                    && let Some(expected) = self.last_verified_limits.as_ref()
                {
                    match safety::detect_sleep_reset(&mut *self.backend, expected) {
                        Ok(true) => {
                            self.push_event(
                                EventSeverity::Warning,
                                "safety",
                                "Detected sleep reset; re-applying limits",
                            );
                            let result = if self.last_applied_source.is_some() {
                                self.reapply_last_source()
                            } else {
                                self.apply_profile_internal(
                                    &self.effective_profile_id(),
                                    self.active_app_override.is_some(),
                                )
                                .map(|_| ())
                            };
                            if let Err(err) = result {
                                self.push_event(
                                    EventSeverity::Error,
                                    "safety",
                                    format!("Re-apply after sleep failed: {err}"),
                                );
                            }
                        }
                        Ok(false) => {}
                        Err(err) => {
                            self.push_event(
                                EventSeverity::Warning,
                                "safety",
                                format!("Sleep reset check unavailable: {err}"),
                            );
                        }
                    }
                }
            }
            SystemEvent::AcPowerChanged { ac_online } => {
                if self.is_mock {
                    self.mock_ac_override = Some(ac_online);
                }
                let changed = self.automation_ac_online != ac_online;
                self.refresh_power_state();
                self.power_state.ac_online = ac_online;
                if ac_online {
                    self.low_battery_triggered = false;
                }
                if changed {
                    self.push_event(
                        EventSeverity::Info,
                        "power",
                        format!(
                            "Power source changed to {}",
                            if ac_online { "AC" } else { "Battery (DC)" }
                        ),
                    );
                    self.evaluate_power_automation();
                    if self.config.adaptive.enabled {
                        self.run_adaptive_step(now_unix_ms());
                    }
                } else {
                    self.evaluate_low_battery();
                }
                self.sync_tray();
            }
            SystemEvent::BatteryPercentageChanged { percent } => {
                if self.is_mock {
                    self.mock_battery_override = Some(percent);
                }
                self.power_state.battery_percent = Some(percent);
                self.evaluate_low_battery();
            }
            SystemEvent::PowerModeChanged => {
                self.refresh_power_state();
                self.sync_tray();
            }
            SystemEvent::ForegroundAppChanged {
                pid,
                exe_name,
                full_path,
            } => {
                self.foreground_pid = (pid != 0).then_some(pid);
                self.foreground_exe = (!exe_name.is_empty()).then(|| exe_name.clone());
                self.handle_foreground_app_changed(pid, &exe_name, &full_path);
            }
        }
    }

    /// Returns whether low-battery automation takes priority over the DC profile.
    fn evaluate_low_battery(&mut self) -> bool {
        let automation = &self.config.power_automation;
        let threshold = automation.low_battery_threshold_percent;
        if self.power_state.ac_online
            || !automation.low_battery_enabled
            || self
                .power_state
                .battery_percent
                .is_some_and(|percent| percent >= threshold.saturating_add(5))
        {
            self.low_battery_triggered = false;
            return false;
        }
        if self.low_battery_triggered {
            return true;
        }
        if self
            .power_state
            .battery_percent
            .is_none_or(|percent| percent > threshold)
        {
            return false;
        }
        let Some(profile) = automation
            .low_battery_profile_id
            .as_deref()
            .and_then(|id| profiles::find_profile(&self.config.profiles, id))
        else {
            return false;
        };

        let (id, name) = (profile.id.clone(), profile.name.clone());
        let previous_override = self.take_app_override();
        match self.apply_profile_internal(&id, false) {
            Ok(_) => {
                self.low_battery_triggered = true;
                let message = format!("Low battery: switched to {name}");
                self.push_event(EventSeverity::Info, "power_automation", &message);
                self.notify_tray("Low battery", &format!("Switched to {name}"));
                true
            }
            Err(err) => {
                self.active_app_override = previous_override;
                if let Some(rule) = self.foreground_app_rule()
                    && self
                        .active_app_override
                        .as_ref()
                        .is_some_and(|active| active.rule_id == rule.id)
                {
                    self.apply_app_boost(&rule);
                }
                self.push_event(EventSeverity::Warning, "power_automation", err);
                false
            }
        }
    }

    fn evaluate_power_automation(&mut self) {
        self.automation_ac_online = self.power_state.ac_online;
        if self.evaluate_low_battery() || !self.config.power_automation.auto_switch_enabled {
            return;
        }
        let (source, target) = if self.power_state.ac_online {
            ("AC power", &self.config.power_automation.ac_profile_id)
        } else {
            ("Battery power", &self.config.power_automation.dc_profile_id)
        };
        let Some(profile) = target
            .as_deref()
            .and_then(|id| profiles::find_profile(&self.config.profiles, id))
        else {
            return;
        };
        let (id, name) = (profile.id.clone(), profile.name.clone());
        if let Some(active) = &mut self.active_app_override {
            active.previous_profile_id = id.clone();
            self.config.active_profile_id = id;
            self.save_config();
        } else if self.config.active_profile_id != id {
            match self.apply_profile_internal(&id, false) {
                Ok(_) => self.notify_tray(source, &format!("Switched to {name}")),
                Err(err) => self.push_event(EventSeverity::Warning, "power_automation", err),
            }
        }
    }

    fn foreground_app_rule(&self) -> Option<AppRule> {
        let target = self.app_rule_target.as_ref()?;
        events::match_app_rule(&self.config.app_rules, &target.exe_name, &target.full_path).cloned()
    }

    fn apply_app_boost(&mut self, rule: &AppRule) {
        let Some(target) = &self.app_rule_target else {
            return;
        };
        let result = self.app_boost.apply_target(
            target.pid,
            Some(&target.exe_name),
            &rule.boost,
            self.hardware.topology.as_ref(),
        );
        if let Some(active) = &mut self.active_app_override {
            active.boost_applied = result.changed;
        }
        if result.changed {
            self.push_event(
                EventSeverity::Info,
                "app_boost",
                format!("Applied per-app boost for '{}'", rule.name),
            );
        }
        for warning in result.warnings {
            self.push_event(EventSeverity::Warning, "app_boost", warning);
        }
    }

    fn release_app_boost(&mut self) {
        let result = self.app_boost.release();
        if let Some(active) = &mut self.active_app_override {
            active.boost_applied = false;
        }
        if result.changed && result.warnings.is_empty() {
            self.push_event(EventSeverity::Info, "app_boost", "Released per-app boost");
        }
        for warning in result.warnings {
            self.push_event(
                EventSeverity::Warning,
                "app_boost",
                format!("Boost restore: {warning}"),
            );
        }
    }

    fn take_app_override(&mut self) -> Option<ActiveAppOverride> {
        self.release_app_boost();
        self.active_app_override.take()
    }

    fn sync_background_efficiency(&mut self, foreground: Option<u32>) {
        if !self.is_mock {
            let warnings = self
                .background_efficiency
                .reconcile(&self.config.background_efficiency, foreground);
            for warning in warnings {
                self.push_event(EventSeverity::Warning, "background_efficiency", warning);
            }
        }
    }

    fn release_background_efficiency(&mut self) {
        for warning in self.background_efficiency.release() {
            self.push_event(EventSeverity::Warning, "background_efficiency", warning);
        }
    }

    pub fn handle_foreground_app_changed(&mut self, pid: u32, exe_name: &str, full_path: &str) {
        if self.runs.autotune.running() || self.runs.autotune.dirty.is_some() {
            return;
        }
        let same_pid = self
            .app_rule_target
            .as_ref()
            .is_some_and(|target| target.pid == pid);
        if !same_pid {
            self.release_app_boost();
        }
        self.sync_background_efficiency((pid != 0).then_some(pid));
        self.app_rule_target = (pid != 0 && pid != std::process::id()).then(|| AppRuleTarget {
            pid,
            exe_name: exe_name.to_string(),
            full_path: full_path.to_string(),
        });
        let matched = self.foreground_app_rule().filter(|rule| {
            profiles::find_profile(&self.config.profiles, &rule.profile_id).is_some()
        });
        match matched {
            Some(rule) => {
                if self
                    .active_app_override
                    .as_ref()
                    .is_some_and(|o| o.rule_id == rule.id && o.profile_id == rule.profile_id)
                {
                    if !same_pid {
                        self.release_app_boost();
                        self.apply_app_boost(&rule);
                    }
                    return;
                }
                let previous = self.active_app_override.as_ref().map_or_else(
                    || self.config.active_profile_id.clone(),
                    |o| o.previous_profile_id.clone(),
                );
                self.release_app_boost();
                match self.apply_profile_internal(&rule.profile_id, true) {
                    Ok(_) => {
                        self.active_app_override = Some(ActiveAppOverride {
                            rule_id: rule.id.clone(),
                            rule_name: rule.name.clone(),
                            exe_name: exe_name.to_string(),
                            profile_id: rule.profile_id.clone(),
                            previous_profile_id: previous,
                            boost_applied: false,
                        });
                        self.apply_app_boost(&rule);
                        self.push_event(
                            EventSeverity::Info,
                            "app_profile",
                            format!(
                                "Foreground '{}' matched rule '{}' -> '{}'",
                                exe_name, rule.name, rule.profile_id
                            ),
                        );
                        self.sync_tray();
                    }
                    Err(err) => {
                        self.push_event(
                            EventSeverity::Warning,
                            "app_profile",
                            format!("Failed to apply app rule '{}': {err}", rule.name),
                        );
                    }
                }
            }
            None => {
                if let Some(prev_override) = self.take_app_override() {
                    let restore_id = prev_override.previous_profile_id;
                    self.push_event(
                        EventSeverity::Info,
                        "app_profile",
                        format!(
                            "Exited '{}'; restoring previous profile '{}'",
                            prev_override.exe_name, restore_id
                        ),
                    );
                    if let Err(err) = self.apply_profile_internal(&restore_id, true) {
                        self.push_event(
                            EventSeverity::Warning,
                            "app_profile",
                            format!("Failed to restore previous profile '{}': {err}", restore_id),
                        );
                    }
                    self.sync_tray();
                }
            }
        }
    }

    fn apply_ad_hoc(
        &mut self,
        tuning: TuningParams,
        windows_power: WindowsPowerConfig,
    ) -> Result<(), String> {
        safety::validate_windows_power(&windows_power, self.power_state.ac_online)
            .map_err(|err| err.to_string())?;
        let id = self.effective_profile_id();
        let mut report = safety::apply_safe_tuning(
            &mut *self.backend,
            &id,
            &tuning,
            &self.hardware,
            &self.capabilities,
            &self.config.consent,
        )
        .map_err(|err| err.to_string())?;
        if let Err(err) = self.apply_windows_power_safe(&windows_power, &mut report, false) {
            report
                .warnings
                .push(format!("Windows power update failed: {err}"));
        }
        self.last_verified_limits = verified_limits_from_report(&report);
        self.last_applied_source =
            Some(LastAppliedSource::AdHoc(Box::new((tuning, windows_power))));
        self.requested_vs_actual = Some(report);
        self.sync_tray();
        Ok(())
    }

    fn reapply_last_source(&mut self) -> Result<(), String> {
        match self.last_applied_source.clone() {
            Some(LastAppliedSource::Profile(id)) => self
                .apply_profile_internal(&id, self.active_app_override.is_some())
                .map(|_| ()),
            Some(LastAppliedSource::AdHoc(request)) => {
                let (tuning, windows_power) = *request;
                self.apply_ad_hoc(tuning, windows_power)
            }
            None => Err("No previous tuning source is available".into()),
        }
    }

    pub fn run_watchdog_check(&mut self) -> bool {
        if self.runs.autotune.running() || self.runs.autotune.dirty.is_some() {
            return false;
        }
        if !self.config.watchdog.enabled
            || !self.last_verified_limits.as_ref().is_some_and(|expected| {
                matches!(
                    safety::detect_sleep_reset(&mut *self.backend, expected),
                    Ok(true)
                )
            })
        {
            return false;
        }
        if let Err(err) = self.reapply_last_source() {
            self.push_event(
                EventSeverity::Error,
                "watchdog",
                format!("Watchdog re-apply failed: {err}"),
            );
            return false;
        }
        self.push_event(
            EventSeverity::Warning,
            "watchdog",
            "Watchdog detected EC/firmware limit drift; re-applied limits",
        );
        self.notify_tray("Watchdog", "Re-applied limits after firmware reset");
        true
    }

    fn release_adaptive_power(&mut self, keep: Option<(&str, bool)>) {
        let mut pending = Vec::new();
        let mut restored = false;
        for change in std::mem::take(&mut self.adaptive_power_changes) {
            if keep.is_some_and(|(plan, ac)| change.plan == plan && change.ac == ac) {
                pending.push(change);
                continue;
            }
            match crate::power::restore_adaptive_indices(
                &change.plan,
                change.ac,
                &change.original,
                &change.applied,
            ) {
                Ok(()) => restored = true,
                Err(err) => {
                    self.push_event(
                        EventSeverity::Warning,
                        "adaptive",
                        format!("Restoring adaptive Windows policy failed: {err}"),
                    );
                    pending.push(change);
                }
            }
        }
        self.adaptive_power_changes = pending;
        if restored {
            self.refresh_power_state();
        }
    }

    fn reset_adaptive(&mut self) {
        self.release_adaptive_power(None);
        self.adaptive_engine.reset();
    }

    fn record_adaptive_power(
        &mut self,
        plan: String,
        ac: bool,
        previous: AdvancedProcessorPowerRequest,
        applied: &AdvancedProcessorPowerRequest,
    ) {
        if self.is_mock || *applied == AdvancedProcessorPowerRequest::default() {
            return;
        }
        if !self
            .adaptive_power_changes
            .iter()
            .any(|change| change.plan == plan && change.ac == ac)
        {
            self.adaptive_power_changes.push(AdaptivePowerChange {
                plan: plan.clone(),
                ac,
                ..Default::default()
            });
        }
        let Some(change) = self
            .adaptive_power_changes
            .iter_mut()
            .find(|change| change.plan == plan && change.ac == ac)
        else {
            return;
        };
        if applied.epp_percent.is_some() {
            if change.applied.epp_percent != previous.epp_percent {
                change.original.epp_percent = previous.epp_percent;
            }
            change.applied.epp_percent = applied.epp_percent;
        }
        if applied.boost_mode.is_some() {
            if change.applied.boost_mode != previous.boost_mode {
                change.original.boost_mode = previous.boost_mode;
            }
            change.applied.boost_mode = applied.boost_mode;
        }
    }

    pub fn run_adaptive_step(&mut self, now_ms: u64) -> bool {
        if self.runs.autotune.running() || self.runs.autotune.dirty.is_some() {
            return false;
        }
        if !self.config.adaptive.enabled {
            self.reset_adaptive();
            return false;
        }
        let telemetry = self.refresh_telemetry();
        let actual_stapm_mw = telemetry
            .stapm_limit_w
            .filter(|w| w.is_finite() && *w > 0.0)
            .map(|w| (w * 1000.0).round() as u32)
            .or_else(|| {
                self.backend
                    .read_current_limits()
                    .ok()
                    .and_then(|l| l.stapm_limit_mw)
            });

        let effective_id = self.effective_profile_id();
        let baseline_stapm = profiles::find_profile(&self.config.profiles, &effective_id)
            .and_then(|p| p.tuning.stapm_limit_mw)
            .or_else(|| {
                self.config
                    .oem_snapshot
                    .as_ref()
                    .and_then(|o| o.tuning.stapm_limit_mw)
            })
            .unwrap_or_else(|| {
                self.hardware
                    .family
                    .conservative_baseline_mw(&self.hardware.brand_name)
            });

        self.adaptive_engine
            .set_context(self.foreground_pid, self.thermal_limits());
        let proposal = self.adaptive_engine.propose(
            &self.config.adaptive,
            &telemetry,
            &self.power_state,
            &self.hardware,
            baseline_stapm,
            actual_stapm_mw,
            now_ms,
        );
        let adaptive = self.adaptive_engine.state();
        let plan = self.power_state.active_plan_guid.clone();
        let ac = self.power_state.ac_online;
        if adaptive.igpu_power_headroom_active {
            self.release_adaptive_power(Some((&plan, ac)));
        } else if !matches!(
            adaptive.workload,
            ryzentunerz_common::WorkloadClass::ThermalConstrained
                | ryzentunerz_common::WorkloadClass::PowerConstrained
        ) && adaptive.cooldown_remaining_ms == 0
        {
            self.release_adaptive_power(None);
        }
        let Some(mut proposal) = proposal else {
            return false;
        };

        let mut applied_mw = None;
        let mut succeeded = false;
        if let Some(stapm_mw) = proposal.stapm_mw {
            let params = TuningParams {
                stapm_limit_mw: Some(stapm_mw),
                ..Default::default()
            };
            match safety::apply_safe_tuning(
                &mut *self.backend,
                &effective_id,
                &params,
                &self.hardware,
                &self.capabilities,
                &self.config.consent,
            ) {
                Ok(report) => {
                    let entry = report.entries.iter().find(|e| e.name == "stapm_limit_mw");
                    if entry.is_some_and(applied_setting) {
                        applied_mw = entry
                            .and_then(|e| e.actual)
                            .map(|value| value.round() as u32);
                        if let (Some(verified), Some(mw)) =
                            (&mut self.last_verified_limits, applied_mw)
                        {
                            verified.stapm_limit_mw = Some(mw);
                        }
                        succeeded = true;
                    } else {
                        self.push_event(
                            EventSeverity::Warning,
                            "adaptive",
                            format!("Adaptive STAPM {stapm_mw} mW was rejected or unavailable."),
                        );
                        proposal.stapm_mw = None;
                    }
                    self.requested_vs_actual = Some(report);
                }
                Err(err) => {
                    self.push_event(
                        EventSeverity::Warning,
                        "adaptive",
                        format!("Adaptive tuning skipped: {err}"),
                    );
                    proposal.stapm_mw = None;
                }
            }
        }

        if proposal.windows != AdvancedProcessorPowerRequest::default()
            && self.power_state.active_plan_guid == plan
            && self.power_state.ac_online == ac
        {
            let previous = adaptive_windows_state(&self.power_state, ac);
            let result = self
                .power
                .apply_advanced_processor_settings(ac, &proposal.windows);
            self.refresh_power_state();
            match result {
                Ok(entries) => {
                    let actual = adaptive_windows_state(&self.power_state, ac);
                    proposal.windows.epp_percent = proposal.windows.epp_percent.filter(|value| {
                        Some(*value) != previous.epp_percent
                            && (Some(*value) == actual.epp_percent
                                || entries.iter().any(|entry| {
                                    entry.name.ends_with(" PERFEPP")
                                        && applied_setting(entry)
                                        && entry.actual == Some(f64::from(*value))
                                }))
                    });
                    proposal.windows.boost_mode = proposal.windows.boost_mode.filter(|value| {
                        Some(*value) != previous.boost_mode
                            && (Some(*value) == actual.boost_mode
                                || entries.iter().any(|entry| {
                                    entry.name.ends_with(" PERFBOOSTMODE")
                                        && applied_setting(entry)
                                        && entry.actual == Some(f64::from(value.to_index()))
                                }))
                    });
                    self.record_adaptive_power(plan, ac, previous, &proposal.windows);
                    succeeded |= proposal.windows != AdvancedProcessorPowerRequest::default();
                    for entry in entries.iter().filter(|entry| !applied_setting(entry)) {
                        self.push_event(
                            EventSeverity::Warning,
                            "adaptive",
                            format!(
                                "Adaptive Windows setting {}: {}",
                                entry.name,
                                entry
                                    .detail
                                    .as_deref()
                                    .unwrap_or(entry.status.display_label())
                            ),
                        );
                    }
                }
                Err(err) => {
                    proposal.windows = AdvancedProcessorPowerRequest::default();
                    self.push_event(
                        EventSeverity::Warning,
                        "adaptive",
                        format!("Adaptive Windows power policy failed: {err}"),
                    );
                }
            }
        } else {
            proposal.windows = AdvancedProcessorPowerRequest::default();
        }
        if succeeded {
            self.push_event(
                EventSeverity::Info,
                "adaptive",
                format!("{}: {}", proposal.action, proposal.reason),
            );
        }
        self.adaptive_engine.record_outcome(
            now_ms,
            applied_mw.or(actual_stapm_mw),
            proposal,
            succeeded,
        );
        succeeded
    }

    pub fn adaptive_interval_ms(&self) -> u64 {
        let rec = self.adaptive_engine.recommended_interval_ms;
        if rec > 0 {
            rec
        } else {
            self.config.adaptive.base_interval_ms.max(250)
        }
    }

    fn apply_windows_power_plan(&mut self, guid: &str) -> Result<String, PowerError> {
        let fallback_name = self
            .power_state
            .available_plans
            .iter()
            .find(|plan| plan.guid.eq_ignore_ascii_case(guid))
            .map(|plan| plan.name.clone())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| guid.to_owned());
        self.power.set_power_plan(guid)?;
        self.refresh_power_state();
        self.sync_tray();
        if self.power_state.active_plan_name.trim().is_empty() {
            Ok(fallback_name)
        } else {
            Ok(self.power_state.active_plan_name.clone())
        }
    }

    pub fn handle_tray_command(&mut self, cmd: TrayCommand) -> bool {
        if matches!(
            cmd,
            TrayCommand::SelectProfile(_)
                | TrayCommand::SetWindowsPowerPlan(_)
                | TrayCommand::SetWindowsPowerMode(_)
                | TrayCommand::ToggleAdaptive
                | TrayCommand::RestoreOemSettings
        ) && let Err(err) = self.stop_autotune_for("Tray tuning command ended AutoTune")
        {
            self.push_event(EventSeverity::Error, "autotune", err);
            return false;
        }
        match cmd {
            TrayCommand::SelectProfile(profile_id) => {
                self.take_app_override();
                match self.apply_profile_internal(&profile_id, false) {
                    Ok(_) => {
                        let profile = profiles::find_profile(&self.config.profiles, &profile_id)
                            .expect("applied profile");
                        self.notify_tray("Profile", &format!("Switched to {}", profile.name));
                    }
                    Err(err) => self.push_event(EventSeverity::Error, "tray", err),
                }
            }
            TrayCommand::SetWindowsPowerPlan(guid) => match self.apply_windows_power_plan(&guid) {
                Ok(plan_name) => {
                    self.push_event(
                        EventSeverity::Info,
                        "power",
                        format!("Windows Power Plan set to {plan_name}"),
                    );
                    self.notify_tray("Windows Power Plan", &plan_name);
                }
                Err(err) => {
                    self.push_event(
                        EventSeverity::Warning,
                        "power",
                        format!("Windows Power Plan change failed: {err}"),
                    );
                    self.notify_tray("Windows Power Plan", &err.to_string());
                    self.sync_tray();
                }
            },
            TrayCommand::SetWindowsPowerMode(mode) => {
                if let Err(err) = self.power.set_power_mode(mode) {
                    self.push_event(
                        EventSeverity::Warning,
                        "power",
                        format!("Windows Power Mode change failed: {err}"),
                    );
                } else {
                    self.refresh_power_state();
                    self.push_event(
                        EventSeverity::Info,
                        "power",
                        format!("Windows Power Mode set to {}", mode.display_name()),
                    );
                }
                self.sync_tray();
            }
            TrayCommand::ToggleAdaptive => {
                self.config.adaptive.enabled = !self.config.adaptive.enabled;
                if !self.config.adaptive.enabled {
                    self.reset_adaptive();
                }
                let state = if self.config.adaptive.enabled {
                    "Enabled"
                } else {
                    "Disabled"
                };
                self.push_event(
                    EventSeverity::Info,
                    "adaptive",
                    format!("Adaptive Performance {state}"),
                );
                self.save_config();
                self.sync_tray();
                self.notify_tray("Adaptive Performance", state);
            }
            TrayCommand::ToggleOsd => {
                self.toggle_osd();
                let state = if self.config.osd.enabled {
                    "Enabled"
                } else {
                    "Disabled"
                };
                self.notify_tray("On-Screen Display", state);
            }
            TrayCommand::RestoreOemSettings => {
                if let Err(err) = self.restore_oem_internal() {
                    self.push_event(EventSeverity::Error, "safety", err);
                }
            }
            TrayCommand::OpenSettings => {
                self.launch_ui_process();
            }
            TrayCommand::Exit => {
                return true;
            }
        }
        false
    }

    fn launch_ui_process(&mut self) {
        let Ok(exe) = env::current_exe() else {
            self.push_event(
                EventSeverity::Error,
                "ui",
                "Cannot resolve current executable path",
            );
            return;
        };
        let ui_exe = exe.with_file_name("ryzentunerz-ui.exe");
        if !ui_exe.is_file() {
            self.push_event(
                EventSeverity::Error,
                "ui",
                format!("UI binary not found at {}", ui_exe.display()),
            );
            return;
        }
        let mut cmd = Command::new(&ui_exe);
        if self.is_mock {
            cmd.args(["--pipe", MOCK_PIPE_NAME]);
        }
        if let Err(err) = cmd.spawn() {
            self.push_event(
                EventSeverity::Error,
                "ui",
                format!("Failed to launch {}: {err}", ui_exe.display()),
            );
        }
    }

    fn reload_backend(&mut self) {
        self.security = hardware::detect_security_status(
            self.config.ryzenadj_dll_path.as_deref(),
            self.config.ryzenadj_cli_path.as_deref(),
        );
        self.backend = backend::create_backend(false, &self.hardware, &self.security);
        self.capabilities =
            hardware::effective_capabilities(self.hardware.family, self.backend.status().available);
        update_processor_capabilities(&mut self.capabilities, &self.power_state);
        self.last_verified_limits = None;
        self.refresh_optional_capabilities();
    }

    fn import_full_config(&mut self, content: &str) -> Result<(), (&'static str, String)> {
        let mut imported: RyzenTunerzConfig =
            toml::from_str(content).map_err(|err| ("invalid_config", err.to_string()))?;
        config::normalize_config(&mut imported);
        let exe = env::current_exe().ok();
        let exe_dir = exe.as_deref().and_then(Path::parent);
        for (path, filename) in [
            (imported.ryzenadj_dll_path.as_deref(), "libryzenadj.dll"),
            (imported.ryzenadj_cli_path.as_deref(), "ryzenadj.exe"),
        ] {
            if let Some(path) = path {
                hardware::validate_backend_binary_path(
                    path,
                    filename,
                    self.security.is_elevated,
                    exe_dir,
                )
                .map_err(|err| ("restricted_backend_path", err))?;
            }
        }

        imported.consent = self.config.consent.clone();
        imported.oem_snapshot = self.config.oem_snapshot.clone();
        let oem = imported
            .oem_snapshot
            .as_ref()
            .expect("OEM snapshot captured at startup");
        let (mut presets, custom): (Vec<_>, Vec<_>) = std::mem::take(&mut imported.profiles)
            .into_iter()
            .partition(|profile| profile.is_builtin);
        presets.retain(is_editable_preset);
        for profile in custom.iter().chain(&presets) {
            safety::validate_tuning_params(
                &profile.tuning,
                &self.hardware,
                &self.capabilities,
                &imported.consent,
            )
            .map_err(|err| ("invalid_tuning", format!("{}: {err}", profile.name)))?;
        }
        imported.profiles = custom;
        profiles::ensure_builtin_profiles(&mut imported.profiles, oem, &self.hardware);
        for profile in presets {
            profiles::upsert_profile(&mut imported.profiles, profile)
                .map_err(|err| ("invalid_profile", err.to_string()))?;
        }

        if profiles::find_profile(&imported.profiles, &imported.active_profile_id).is_none() {
            imported.active_profile_id = "oem_default".into();
        }
        for target in [
            &mut imported.power_automation.ac_profile_id,
            &mut imported.power_automation.dc_profile_id,
            &mut imported.power_automation.low_battery_profile_id,
        ] {
            if target
                .as_deref()
                .is_some_and(|id| profiles::find_profile(&imported.profiles, id).is_none())
            {
                *target = None;
            }
        }

        let paths_changed = self.config.ryzenadj_dll_path != imported.ryzenadj_dll_path
            || self.config.ryzenadj_cli_path != imported.ryzenadj_cli_path;
        if self.persist_config {
            config::save_config_atomic(&self.config_path, &imported)
                .map_err(|err| ("config_save_failed", err.to_string()))?;
        }
        self.config = imported;
        self.refresh_optional_capabilities();
        if paths_changed && !self.is_mock {
            self.reload_backend();
        }
        self.low_battery_triggered = false;
        self.take_app_override();
        self.sync_background_efficiency(self.foreground_pid);
        self.reset_adaptive();
        self.last_applied_source = None;
        self.last_verified_limits = None;
        self.requested_vs_actual = None;
        if let Some(tray) = &self.tray_handle {
            tray.update_hotkeys(self.config.hotkeys.clone());
        }
        self.sync_osd();
        self.sync_tray();
        self.push_event(
            EventSeverity::Info,
            "config",
            "Imported configuration backup",
        );
        Ok(())
    }

    fn performance_response(&self, result: Result<(), String>, code: &str) -> (IpcResponse, bool) {
        let response = match result {
            Ok(()) => IpcResponse::Status(Box::new(self.status_snapshot())),
            Err(message) => IpcResponse::Error {
                code: code.into(),
                message,
            },
        };
        (response, false)
    }

    pub fn handle_ipc_request(&mut self, req: IpcRequest) -> (IpcResponse, bool) {
        if matches!(
            req,
            IpcRequest::ApplyProfile { .. }
                | IpcRequest::ApplyAdHocTuning { .. }
                | IpcRequest::DeleteProfile { .. }
                | IpcRequest::SetWindowsPowerMode { .. }
                | IpcRequest::SetWindowsPowerPlan { .. }
                | IpcRequest::SetProcessorPowerSettings { .. }
                | IpcRequest::SetAdvancedProcessorPower { .. }
                | IpcRequest::SetAdaptiveConfig { .. }
                | IpcRequest::RestoreOemSettings
                | IpcRequest::RecaptureOemSnapshot
                | IpcRequest::UpdateSettings { .. }
                | IpcRequest::ImportFullConfigToml { .. }
                | IpcRequest::GrantConsent { .. }
        ) && let Err(message) = self.stop_autotune_for("Tuning command ended AutoTune")
        {
            return (
                IpcResponse::Error {
                    code: "autotune_rollback_failed".into(),
                    message,
                },
                false,
            );
        }
        match req {
            IpcRequest::GetStatus { include_telemetry } => {
                if include_telemetry {
                    let _ = self.refresh_telemetry();
                }
                (IpcResponse::Status(Box::new(self.status_snapshot())), false)
            }
            IpcRequest::SetTelemetrySubscription { active } => {
                self.telemetry_subscribed = active;
                if active && self.latest_telemetry.is_none() {
                    let _ = self.refresh_telemetry();
                }
                (
                    IpcResponse::Ok {
                        message: format!("Telemetry subscription set to {active}"),
                    },
                    false,
                )
            }
            IpcRequest::ApplyProfile { profile_id } => {
                self.take_app_override();
                match self.apply_profile_internal(&profile_id, false) {
                    Ok(_) => (IpcResponse::Status(Box::new(self.status_snapshot())), false),
                    Err(message) => (
                        IpcResponse::Error {
                            code: "apply_profile_failed".into(),
                            message,
                        },
                        false,
                    ),
                }
            }
            IpcRequest::UpsertProfile { profile } => {
                if let Err(err) = safety::validate_tuning_params(
                    &profile.tuning,
                    &self.hardware,
                    &self.capabilities,
                    &self.config.consent,
                ) {
                    return (
                        IpcResponse::Error {
                            code: "invalid_tuning".into(),
                            message: err.to_string(),
                        },
                        false,
                    );
                }
                let id = profile.id.clone();
                if let Err(err) = profiles::upsert_profile(&mut self.config.profiles, profile) {
                    return (
                        IpcResponse::Error {
                            code: "upsert_profile_failed".into(),
                            message: err.to_string(),
                        },
                        false,
                    );
                }
                self.save_config();
                self.sync_tray();
                if self.config.active_profile_id == id && self.active_app_override.is_none() {
                    let _ = self.apply_profile_internal(&id, false);
                }
                (IpcResponse::Status(Box::new(self.status_snapshot())), false)
            }
            IpcRequest::DeleteProfile { profile_id } => {
                match profiles::delete_profile(&mut self.config.profiles, &profile_id) {
                    Ok(()) => {
                        self.config.app_rules.retain(|r| r.profile_id != profile_id);
                        let was_active = self.config.active_profile_id == profile_id;
                        if was_active {
                            self.config.active_profile_id = "oem_default".into();
                        }
                        if self
                            .active_app_override
                            .as_ref()
                            .is_some_and(|o| o.profile_id == profile_id)
                        {
                            self.take_app_override();
                            let target = self.config.active_profile_id.clone();
                            let _ = self.apply_profile_internal(&target, false);
                        } else if was_active {
                            let _ = self.apply_profile_internal("oem_default", false);
                        }
                        self.save_config();
                        self.sync_tray();
                        (IpcResponse::Status(Box::new(self.status_snapshot())), false)
                    }
                    Err(err) => (
                        IpcResponse::Error {
                            code: "delete_profile_failed".into(),
                            message: err.to_string(),
                        },
                        false,
                    ),
                }
            }
            IpcRequest::DuplicateProfile {
                source_id,
                new_name,
            } => {
                match profiles::duplicate_profile(&mut self.config.profiles, &source_id, &new_name)
                {
                    Ok(_) => {
                        self.save_config();
                        self.sync_tray();
                        (IpcResponse::Status(Box::new(self.status_snapshot())), false)
                    }
                    Err(err) => (
                        IpcResponse::Error {
                            code: "duplicate_profile_failed".into(),
                            message: err.to_string(),
                        },
                        false,
                    ),
                }
            }
            IpcRequest::ImportProfileToml { toml_content } => {
                match profiles::import_profile_toml(&mut self.config.profiles, &toml_content) {
                    Ok(imported) => {
                        self.push_event(
                            EventSeverity::Info,
                            "profiles",
                            format!("Imported custom profile '{}'", imported.name),
                        );
                        self.save_config();
                        self.sync_tray();
                        (IpcResponse::Status(Box::new(self.status_snapshot())), false)
                    }
                    Err(err) => (
                        IpcResponse::Error {
                            code: "import_profile_failed".into(),
                            message: err.to_string(),
                        },
                        false,
                    ),
                }
            }
            IpcRequest::ExportProfileToml { profile_id } => {
                let Some(profile) = profiles::find_profile(&self.config.profiles, &profile_id)
                else {
                    return (
                        IpcResponse::Error {
                            code: "not_found".into(),
                            message: format!("Profile not found: {profile_id}"),
                        },
                        false,
                    );
                };
                match profiles::export_profile_toml(profile) {
                    Ok(toml_content) => (
                        IpcResponse::ExportedToml {
                            profile_name: profile.name.clone(),
                            toml_content,
                        },
                        false,
                    ),
                    Err(err) => (
                        IpcResponse::Error {
                            code: "export_profile_failed".into(),
                            message: err.to_string(),
                        },
                        false,
                    ),
                }
            }
            IpcRequest::ApplyAdHocTuning {
                tuning,
                windows_power,
            } => match self.apply_ad_hoc(tuning, windows_power) {
                Ok(()) => (IpcResponse::Status(Box::new(self.status_snapshot())), false),
                Err(message) => (
                    IpcResponse::Error {
                        code: "apply_adhoc_failed".into(),
                        message,
                    },
                    false,
                ),
            },
            IpcRequest::SetWindowsPowerMode { mode } => match self.power.set_power_mode(mode) {
                Ok(()) => {
                    self.refresh_power_state();
                    self.sync_tray();
                    (IpcResponse::Status(Box::new(self.status_snapshot())), false)
                }
                Err(err) => (
                    IpcResponse::Error {
                        code: "power_mode_failed".into(),
                        message: err.to_string(),
                    },
                    false,
                ),
            },
            IpcRequest::SetWindowsPowerPlan { guid } => {
                match self.apply_windows_power_plan(&guid) {
                    Ok(_) => (IpcResponse::Status(Box::new(self.status_snapshot())), false),
                    Err(err) => (
                        IpcResponse::Error {
                            code: "power_plan_failed".into(),
                            message: err.to_string(),
                        },
                        false,
                    ),
                }
            }
            IpcRequest::SetProcessorPowerSettings {
                ac,
                boost_mode,
                min_state,
                max_state,
                max_freq_mhz,
                min_parked_cores_pct,
            } => self.set_processor_power(
                ac,
                &AdvancedProcessorPowerRequest {
                    boost_mode,
                    min_state,
                    max_state,
                    max_freq_mhz,
                    min_parked_cores_pct,
                    ..Default::default()
                },
            ),
            IpcRequest::SetAdvancedProcessorPower { ac, settings } => {
                self.set_processor_power(ac, &settings)
            }
            IpcRequest::SetBackgroundEfficiencyConfig { mut config } => {
                crate::process_opt::normalize(&mut config);
                self.config.background_efficiency = config;
                self.sync_background_efficiency(self.foreground_pid);
                self.save_config();
                (IpcResponse::Status(Box::new(self.status_snapshot())), false)
            }
            IpcRequest::RunMemoryBenchmark => match memory::run_memory_bandwidth_benchmark() {
                Ok(result) => {
                    self.last_memory_benchmark = Some(result);
                    (IpcResponse::Status(Box::new(self.status_snapshot())), false)
                }
                Err(message) => (
                    IpcResponse::Error {
                        code: "memory_benchmark_failed".into(),
                        message,
                    },
                    false,
                ),
            },
            IpcRequest::SetAdlx3DSettings { settings } => {
                let result = if self.runs.benchmarks.running() || self.runs.autotune.running() {
                    Err("Wait for the capture to finish before changing GPU settings".into())
                } else {
                    self.adlx.set_settings(&settings)
                };
                self.performance_response(result, "adlx_settings_failed")
            }
            IpcRequest::StartBenchmark { config } => {
                let result = if self.runs.autotune.running() {
                    Err("AutoTune owns the active capture".into())
                } else {
                    self.start_benchmark(config, Instant::now())
                };
                self.performance_response(result, "benchmark_start_failed")
            }
            IpcRequest::CancelBenchmark => {
                let result = if self.runs.autotune.running() {
                    Err("Cancel AutoTune to stop its capture".into())
                } else {
                    self.runs.benchmarks.cancel();
                    Ok(())
                };
                self.performance_response(result, "benchmark_cancel_failed")
            }
            IpcRequest::DeleteBenchmark { id } => {
                let result = self.runs.benchmarks.delete(&id);
                self.performance_response(result, "benchmark_delete_failed")
            }
            IpcRequest::SetBenchmarkBaseline { id } => {
                let result = self.runs.benchmarks.set_baseline(&id);
                self.performance_response(result, "benchmark_baseline_failed")
            }
            IpcRequest::StartAutoTune { config } => {
                let result = self.start_autotune(config, Instant::now());
                self.performance_response(result, "autotune_start_failed")
            }
            IpcRequest::CancelAutoTune => {
                let result = self.cancel_autotune();
                self.performance_response(result, "autotune_cancel_failed")
            }
            IpcRequest::ApplyAutoTuneBest { save_profile_name } => {
                let result = self.apply_autotune_best(save_profile_name);
                self.performance_response(result, "autotune_apply_failed")
            }
            IpcRequest::RollbackAutoTune => {
                let result = self.rollback_autotune();
                self.performance_response(result, "autotune_rollback_failed")
            }
            IpcRequest::SetAdaptiveConfig { config } => {
                self.config.adaptive = config;
                config::normalize_config(&mut self.config);
                self.reset_adaptive();
                if !self.config.adaptive.enabled {
                    self.push_event(
                        EventSeverity::Info,
                        "adaptive",
                        "Adaptive Performance disabled; monitoring stopped.",
                    );
                } else {
                    self.push_event(
                        EventSeverity::Info,
                        "adaptive",
                        "Adaptive Performance enabled.",
                    );
                }
                self.save_config();
                self.sync_tray();
                (IpcResponse::Status(Box::new(self.status_snapshot())), false)
            }
            IpcRequest::UpsertAppRule { mut rule } => {
                rule.exe_pattern = rule.exe_pattern.trim().to_string();
                if rule.exe_pattern.is_empty() {
                    return (
                        IpcResponse::Error {
                            code: "invalid_rule".into(),
                            message: "Executable pattern cannot be empty.".into(),
                        },
                        false,
                    );
                }
                if rule.id.trim().is_empty() {
                    rule.id = format!("rule_{}", now_unix_ms());
                }
                let rule_id = rule.id.clone();
                if let Some(existing) = self.config.app_rules.iter_mut().find(|r| r.id == rule_id) {
                    *existing = rule;
                } else {
                    self.config.app_rules.push(rule);
                }
                if self
                    .active_app_override
                    .as_ref()
                    .is_some_and(|o| o.rule_id == rule_id)
                {
                    self.release_app_boost();
                    let matched = self.foreground_app_rule().filter(|rule| rule.id == rule_id);
                    if let Some(rule) = matched
                        && (self.effective_profile_id() == rule.profile_id
                            || self.apply_profile_internal(&rule.profile_id, true).is_ok())
                    {
                        if let Some(active) = &mut self.active_app_override {
                            active.profile_id = rule.profile_id.clone();
                            active.rule_name = rule.name.clone();
                        }
                        self.apply_app_boost(&rule);
                    } else if let Some(ov) = self.active_app_override.take() {
                        let _ = self.apply_profile_internal(&ov.previous_profile_id, true);
                    }
                    self.sync_tray();
                }
                self.save_config();
                (IpcResponse::Status(Box::new(self.status_snapshot())), false)
            }
            IpcRequest::DeleteAppRule { rule_id } => {
                let before = self.config.app_rules.len();
                self.config.app_rules.retain(|r| r.id != rule_id);
                if self.config.app_rules.len() == before {
                    return (
                        IpcResponse::Error {
                            code: "not_found".into(),
                            message: format!("Rule not found: {rule_id}"),
                        },
                        false,
                    );
                }
                if self
                    .active_app_override
                    .as_ref()
                    .is_some_and(|o| o.rule_id == rule_id)
                    && let Some(ov) = self.take_app_override()
                {
                    let _ = self.apply_profile_internal(&ov.previous_profile_id, true);
                    self.sync_tray();
                }
                self.save_config();
                (IpcResponse::Status(Box::new(self.status_snapshot())), false)
            }
            IpcRequest::GrantConsent {
                curve_optimizer,
                igpu_clock,
            } => {
                if let Some(v) = curve_optimizer {
                    self.config.consent.curve_optimizer_accepted = v;
                }
                if let Some(v) = igpu_clock {
                    self.config.consent.igpu_clock_accepted = v;
                }
                self.push_event(
                    EventSeverity::Info,
                    "safety",
                    format!(
                        "Updated tuning consent (CO={}, iGPU={})",
                        self.config.consent.curve_optimizer_accepted,
                        self.config.consent.igpu_clock_accepted
                    ),
                );
                self.save_config();
                (IpcResponse::Status(Box::new(self.status_snapshot())), false)
            }
            IpcRequest::RestoreOemSettings => match self.restore_oem_internal() {
                Ok(_) => (IpcResponse::Status(Box::new(self.status_snapshot())), false),
                Err(message) => (
                    IpcResponse::Error {
                        code: "restore_oem_failed".into(),
                        message,
                    },
                    false,
                ),
            },
            IpcRequest::RecaptureOemSnapshot => {
                self.refresh_power_state();
                let snap = safety::capture_oem_snapshot(
                    &mut *self.backend,
                    &self.hardware,
                    current_windows_power_from_state(&self.power_state),
                );
                profiles::ensure_builtin_profiles(&mut self.config.profiles, &snap, &self.hardware);
                self.config.oem_snapshot = Some(snap);
                self.push_event(
                    EventSeverity::Info,
                    "safety",
                    "Recaptured OEM baseline snapshot",
                );
                self.save_config();
                self.sync_tray();
                (IpcResponse::Status(Box::new(self.status_snapshot())), false)
            }
            IpcRequest::UpdateSettings {
                theme,
                start_with_windows,
                reapply_on_resume,
                apply_profile_on_startup,
                ryzenadj_dll_path,
                ryzenadj_cli_path,
                presentmon_path,
            } => {
                let exe = env::current_exe().unwrap_or_else(|_| PathBuf::from("ryzentunerz.exe"));
                let exe_dir = exe.parent();
                let clean_dll = ryzenadj_dll_path.filter(|s| !s.trim().is_empty());
                let clean_cli = ryzenadj_cli_path.filter(|s| !s.trim().is_empty());
                if let Some(path) = clean_dll.as_deref()
                    && let Err(message) = hardware::validate_backend_binary_path(
                        path,
                        "libryzenadj.dll",
                        self.security.is_elevated,
                        exe_dir,
                    )
                {
                    return (
                        IpcResponse::Error {
                            code: "restricted_backend_path".into(),
                            message,
                        },
                        false,
                    );
                }
                if let Some(path) = clean_cli.as_deref()
                    && let Err(message) = hardware::validate_backend_binary_path(
                        path,
                        "ryzenadj.exe",
                        self.security.is_elevated,
                        exe_dir,
                    )
                {
                    return (
                        IpcResponse::Error {
                            code: "restricted_backend_path".into(),
                            message,
                        },
                        false,
                    );
                }

                let startup_changed = self.config.start_with_windows != start_with_windows;
                if startup_changed
                    && !self.is_mock
                    && let Err(err) = events::set_startup_task_enabled(
                        start_with_windows,
                        &exe,
                        self.security.is_elevated,
                    )
                {
                    return (
                        IpcResponse::Error {
                            code: "startup_task_failed".into(),
                            message: err.to_string(),
                        },
                        false,
                    );
                }
                let paths_changed = self.config.ryzenadj_dll_path != clean_dll
                    || self.config.ryzenadj_cli_path != clean_cli;
                self.config.theme = theme;
                self.config.start_with_windows = start_with_windows;
                self.config.reapply_on_resume = reapply_on_resume;
                self.config.apply_profile_on_startup = apply_profile_on_startup;
                self.config.ryzenadj_dll_path = clean_dll;
                self.config.ryzenadj_cli_path = clean_cli;
                if let Some(path) = presentmon_path {
                    // An omitted v1 field keeps the existing selection. An empty string clears it.
                    self.config.presentmon_path = (!path.trim().is_empty()).then_some(path);
                    self.refresh_optional_capabilities();
                }

                if paths_changed && !self.is_mock {
                    self.reload_backend();
                }

                self.save_config();
                (IpcResponse::Status(Box::new(self.status_snapshot())), false)
            }
            IpcRequest::SetOsdConfig { config } => {
                self.set_osd_config(config);
                (IpcResponse::Status(Box::new(self.status_snapshot())), false)
            }
            IpcRequest::ToggleOsd => {
                self.toggle_osd();
                (IpcResponse::Status(Box::new(self.status_snapshot())), false)
            }
            IpcRequest::SetPowerAutomation { config } => {
                if self.config.power_automation != config {
                    self.low_battery_triggered = false;
                }
                self.config.power_automation = config;
                config::normalize_config(&mut self.config);
                self.save_config();
                self.refresh_power_state();
                self.evaluate_power_automation();
                (IpcResponse::Status(Box::new(self.status_snapshot())), false)
            }
            IpcRequest::SetHotkeyConfig { config } => {
                self.config.hotkeys = config;
                config::normalize_config(&mut self.config);
                self.save_config();
                if let Some(tray) = &self.tray_handle {
                    tray.update_hotkeys(self.config.hotkeys.clone());
                }
                (IpcResponse::Status(Box::new(self.status_snapshot())), false)
            }
            IpcRequest::SetWatchdogConfig { config } => {
                self.config.watchdog = config;
                config::normalize_config(&mut self.config);
                self.save_config();
                (IpcResponse::Status(Box::new(self.status_snapshot())), false)
            }
            IpcRequest::ListRunningApps => {
                let apps = if self.is_mock {
                    [
                        (
                            1540,
                            "Code.exe",
                            r"C:\Program Files\Microsoft VS Code\Code.exe",
                            "Visual Studio Code",
                        ),
                        (
                            2684,
                            "firefox.exe",
                            r"C:\Program Files\Mozilla Firefox\firefox.exe",
                            "Mozilla Firefox",
                        ),
                        (
                            4120,
                            "notepad.exe",
                            r"C:\Windows\System32\notepad.exe",
                            "Notes - Notepad",
                        ),
                    ]
                    .into_iter()
                    .map(|(pid, exe, path, title)| RunningAppInfo {
                        pid,
                        exe_name: exe.into(),
                        full_path: path.into(),
                        window_title: title.into(),
                    })
                    .collect()
                } else {
                    events::list_running_apps()
                };
                (IpcResponse::RunningApps { apps }, false)
            }
            IpcRequest::ExportFullConfigToml => {
                let response = match config::encode_config(&self.config) {
                    Ok(toml_content) => IpcResponse::ExportedConfigToml { toml_content },
                    Err(err) => IpcResponse::Error {
                        code: "config_export_failed".into(),
                        message: err.to_string(),
                    },
                };
                (response, false)
            }
            IpcRequest::ImportFullConfigToml { toml_content } => {
                let response = match self.import_full_config(&toml_content) {
                    Ok(()) => IpcResponse::Status(Box::new(self.status_snapshot())),
                    Err((code, message)) => IpcResponse::Error {
                        code: code.into(),
                        message,
                    },
                };
                (response, false)
            }
            IpcRequest::Shutdown => (
                IpcResponse::Ok {
                    message: "Core shutting down.".into(),
                },
                true,
            ),
        }
    }
}

fn spawn_relay<T, F>(name: &str, rx: Receiver<T>, tx: Sender<CoreMsg>, map: F) -> JoinHandle<()>
where
    T: Send + 'static,
    F: Fn(T) -> CoreMsg + Send + 'static,
{
    thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            while let Ok(item) = rx.recv() {
                if tx.send(map(item)).is_err() {
                    break;
                }
            }
        })
        .expect("spawn relay thread")
}

fn acquire_daemon_instance(
    mutex_name: &str,
    pipe_name: &str,
    replace_instance: bool,
) -> Result<SingleInstanceGuard, CoreError> {
    match SingleInstanceGuard::acquire(mutex_name) {
        Err(CoreError::AlreadyRunning) if replace_instance => {}
        result => return result,
    }

    let _ = send_ipc_request(pipe_name, &IpcRequest::Shutdown);
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        thread::sleep(
            Duration::from_millis(100).min(deadline.saturating_duration_since(Instant::now())),
        );
        match SingleInstanceGuard::acquire(mutex_name) {
            Err(CoreError::AlreadyRunning) if Instant::now() < deadline => {}
            result => return result,
        }
    }
}

/// Runs the core daemon with Win32 system tray, event hooks, and Named Pipe IPC.
pub fn run_daemon(is_mock: bool, explicit_config: Option<&Path>) -> Result<(), CoreError> {
    run_daemon_with_options(is_mock, explicit_config, false, false)
}

fn run_daemon_with_options(
    is_mock: bool,
    explicit_config: Option<&Path>,
    open_ui: bool,
    replace_instance: bool,
) -> Result<(), CoreError> {
    let (mutex_name, pipe_name) = if is_mock {
        ("Local\\RyzenTunerzMockMutex", MOCK_PIPE_NAME)
    } else {
        ("Local\\RyzenTunerzMutex", PIPE_NAME)
    };
    let _single_instance = acquire_daemon_instance(mutex_name, pipe_name, replace_instance)?;
    let shutdown_event = ShutdownEvent::create(pipe_name)?;

    let mut app = CoreApp::new(is_mock, explicit_config)?;
    if !is_mock {
        app.app_boost = app_boost::AppBoost::win32();
    }
    let (core_tx, core_rx) = mpsc::channel::<CoreMsg>();

    let (tray_cmd_tx, tray_cmd_rx) = mpsc::channel();
    let (sys_evt_tx, sys_evt_rx) = mpsc::channel();
    let (ipc_tx, ipc_rx) = mpsc::channel();

    let tray_handle = TrayController::spawn(app.tray_view_model(), tray_cmd_tx, Some(sys_evt_tx))
        .map_err(|e| CoreError::Tray(e.to_string()))?;
    app.set_tray_handle(tray_handle);

    let mut ipc_server: IpcServerHandle =
        spawn_ipc_server(pipe_name, ipc_tx).map_err(|e| CoreError::Ipc(e.to_string()))?;

    let _tray_relay = spawn_relay(
        "RyzenTunerz tray relay",
        tray_cmd_rx,
        core_tx.clone(),
        CoreMsg::Tray,
    );
    let _evt_relay = spawn_relay(
        "RyzenTunerz event relay",
        sys_evt_rx,
        core_tx.clone(),
        CoreMsg::System,
    );
    let _ipc_relay = spawn_relay("RyzenTunerz IPC relay", ipc_rx, core_tx, |env| {
        CoreMsg::Ipc(Box::new(env))
    });

    app.evaluate_power_automation();
    app.sync_background_efficiency(events::foreground_pid());
    app.set_osd_window_allowed(true);
    if open_ui {
        app.launch_ui_process();
    }

    let mut next_adaptive_deadline = None;
    let mut next_watchdog_deadline = None;
    let mut next_osd_deadline = None;

    loop {
        let now = Instant::now();
        app.tick_autotune(now);
        if app.config.adaptive.enabled {
            let deadline = next_adaptive_deadline
                .get_or_insert_with(|| now + Duration::from_millis(app.adaptive_interval_ms()));
            if *deadline <= now {
                app.run_adaptive_step(now_unix_ms());
                *deadline = Instant::now() + Duration::from_millis(app.adaptive_interval_ms());
            }
        } else {
            next_adaptive_deadline = None;
        }
        if app.config.watchdog.enabled {
            let interval = Duration::from_secs(u64::from(app.config.watchdog.interval_s));
            let deadline = next_watchdog_deadline.get_or_insert(now + interval);
            if *deadline <= now {
                app.run_watchdog_check();
                *deadline = Instant::now() + interval;
            }
        } else {
            next_watchdog_deadline = None;
        }
        if app.osd.status().active {
            let interval = Duration::from_millis(u64::from(app.config.osd.refresh_ms));
            let deadline = next_osd_deadline.get_or_insert(now + interval);
            if *deadline <= now {
                app.tick_osd();
                *deadline = Instant::now() + interval;
            }
        } else {
            next_osd_deadline = None;
        }

        let next_deadline = [
            next_adaptive_deadline,
            next_watchdog_deadline,
            next_osd_deadline,
            app.performance_deadline(now),
        ]
        .into_iter()
        .flatten()
        .min();
        let msg = match next_deadline {
            Some(deadline) => {
                match core_rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(msg) => msg,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            None => match core_rx.recv() {
                Ok(msg) => msg,
                Err(_) => break,
            },
        };

        let prev_adaptive_enabled = app.config.adaptive.enabled;
        let prev_watchdog_interval = app.config.watchdog.interval_s;
        let prev_osd_interval = app.config.osd.refresh_ms;
        let should_quit = match msg {
            CoreMsg::Tray(cmd) => app.handle_tray_command(cmd),
            CoreMsg::System(evt) => {
                app.handle_system_event(evt);
                false
            }
            CoreMsg::Ipc(env) => {
                let adaptive_reconfigured = matches!(
                    env.request,
                    IpcRequest::SetAdaptiveConfig { .. }
                        | IpcRequest::RestoreOemSettings
                        | IpcRequest::ApplyProfile { .. }
                        | IpcRequest::ImportFullConfigToml { .. }
                );
                let (resp, quit) = app.handle_ipc_request(env.request);
                if adaptive_reconfigured {
                    next_adaptive_deadline = None;
                }
                let _ = env.reply.send(resp);
                quit
            }
        };
        if should_quit {
            break;
        }
        if prev_adaptive_enabled != app.config.adaptive.enabled {
            next_adaptive_deadline = None;
        }
        if prev_watchdog_interval != app.config.watchdog.interval_s {
            next_watchdog_deadline = None;
        }
        if prev_osd_interval != app.config.osd.refresh_ms {
            next_osd_deadline = None;
        }
    }

    app.runs.benchmarks.cancel();
    if let Err(err) = app.stop_autotune_for("Daemon shutdown") {
        app.push_event(EventSeverity::Error, "autotune", err);
    }
    app.release_app_boost();
    app.release_background_efficiency();
    app.reset_adaptive();
    unsafe { SetEvent(shutdown_event.0) };
    app.shutdown_osd();
    ipc_server.shutdown();
    if let Some(tray) = app.tray_handle.take() {
        tray.quit();
        drop(tray);
    }
    Ok(())
}

/// Executes a read-only hardware check plus a complete mock end-to-end verification pass.
pub fn run_smoke_test() -> Result<(), CoreError> {
    let real_hw = hardware::detect_hardware();
    let real_sec = hardware::detect_security_status(None, None);
    let real_power = Win32PowerProvider::new().read_state();

    println!("=== RyzenTunerz Smoke Test (Safe Mock Mode) ===");
    println!("CPU Brand      : {}", real_hw.brand_name);
    println!(
        "CPU Family     : {} (0x{:X} Model {} Step {})",
        real_hw.family.display_name(),
        real_hw.raw_family,
        real_hw.raw_model,
        real_hw.stepping
    );
    println!(
        "Cores          : {} physical / {} logical",
        real_hw.physical_cores, real_hw.logical_cores
    );
    println!(
        "GPUs           : {} (has_dgpu={})",
        real_hw.gpus.len(),
        real_hw.has_dgpu
    );
    println!("Elevated       : {}", real_sec.is_elevated);
    println!(
        "VBS / HVCI     : vbs={} hvci={}",
        real_sec.vbs_status, real_sec.hvci_enabled
    );
    println!(
        "PawnIO         : installed={} running={}",
        real_sec.pawnio_installed, real_sec.pawnio_service_running
    );
    println!("libryzenadj    : {:?}", real_sec.ryzenadj_dll_found);
    if let Ok(p) = &real_power {
        println!(
            "Win Power      : plan='{}' mode='{}' ac={} battery={:?}%",
            p.active_plan_name,
            p.active_power_mode.display_name(),
            p.ac_online,
            p.battery_percent
        );
    }

    let firmware = hardware::smbios::read();
    let memory = memory::inspect(
        &firmware,
        real_hw
            .gpus
            .iter()
            .any(|gpu| !gpu.is_discrete && gpu.vendor == ryzentunerz_common::GpuVendor::Amd),
    );
    let cooling = cooling::inspect(&firmware);
    println!(
        "Memory         : {} MiB installed, {} MiB usable, {}, {:?} MT/s, {:?} reported data bits",
        memory.installed_ram_mb,
        memory.usable_ram_mb,
        memory.technology,
        memory.configured_speed_mts,
        memory.aggregate_bus_width_bits
    );
    if let Some(chassis) = cooling.chassis {
        println!(
            "Chassis        : {} {} (BIOS {})",
            chassis.manufacturer, chassis.model, chassis.bios_version
        );
    }
    println!("Cooling        : {}", cooling.explanation);
    let status = Adlx::smoke_probe(&real_hw.gpus);
    println!(
        "ADLX status    : available={} initialized={} DLL={:?} error={:?}",
        status.available, status.initialized, status.dll_path, status.error
    );
    println!("ADLX GPU       : {:?}", status.gpu);
    println!("ADLX caps      : {:?}", status.capabilities);
    for note in &status.unsupported_notes {
        println!("ADLX limit     : {note}");
    }

    let smoke_cfg = env::temp_dir().join(format!("ryzentunerz-smoke-{}.toml", std::process::id()));
    let mut app = CoreApp::new(true, Some(&smoke_cfg))?;

    // 1. Apply Gaming profile over mock backend
    let report = app
        .apply_profile_internal("gaming", false)
        .map_err(CoreError::Message)?;
    println!(
        "Mock Apply     : profile='gaming' entries={} rejections={}",
        report.entries.len(),
        report.firmware_rejections.len()
    );

    // 2. Verify CO consent block
    let co_try = TuningParams {
        co_all_core: Some(-15),
        ..Default::default()
    };
    let (co_resp, _) = app.handle_ipc_request(IpcRequest::ApplyAdHocTuning {
        tuning: co_try,
        windows_power: WindowsPowerConfig::default(),
    });
    let co_status = match co_resp {
        IpcResponse::Status(s) => s
            .requested_vs_actual
            .and_then(|r| r.entries.first().map(|e| e.status)),
        _ => None,
    };
    println!("Consent Gate   : CO status={co_status:?}");

    // 3. Verify Named Pipe IPC round-trip on isolated smoke pipe
    let pipe = format!(r"\\.\pipe\RyzenTunerzSmoke_{}", std::process::id());
    let (ipc_tx, ipc_rx) = mpsc::channel::<IpcEnvelope>();
    let mut server = spawn_ipc_server(&pipe, ipc_tx)?;

    let client_pipe = pipe.clone();
    let client_thread = thread::spawn(move || -> Result<IpcResponse, std::io::Error> {
        send_ipc_request(
            &client_pipe,
            &IpcRequest::GetStatus {
                include_telemetry: true,
            },
        )
    });

    if let Ok(env) = ipc_rx.recv_timeout(Duration::from_secs(3)) {
        let (resp, _) = app.handle_ipc_request(env.request);
        let _ = env.reply.send(resp);
    }
    let ipc_resp = client_thread
        .join()
        .map_err(|_| CoreError::Ipc("client thread panicked".into()))?
        .map_err(CoreError::Io)?;
    server.shutdown();

    let ipc_ok = matches!(ipc_resp, IpcResponse::Status(_));
    println!("IPC Round-Trip : {}", if ipc_ok { "OK" } else { "FAILED" });

    // 4. Verify OEM restore
    let oem_report = app.restore_oem_internal().map_err(CoreError::Message)?;
    println!(
        "OEM Restore    : entries={} status_ok={}",
        oem_report.entries.len(),
        oem_report.firmware_rejections.is_empty()
    );

    let _ = std::fs::remove_file(&smoke_cfg);
    println!("Smoke test completed cleanly (zero hardware mutations performed).");
    Ok(())
}

pub fn run_from_args() -> Result<(), CoreError> {
    let args: Vec<String> = env::args().collect();
    let mut is_mock = false;
    let mut is_smoke = false;
    let mut is_status = false;
    let mut is_version = false;
    let mut is_help = false;
    let mut open_ui = false;
    let mut replace_instance = false;
    let mut config_path: Option<PathBuf> = None;
    let mut explicit_pipe: Option<String> = None;

    let mut idx = 1;
    while idx < args.len() {
        match args[idx].as_str() {
            "--mock" => is_mock = true,
            "--smoke-test" => is_smoke = true,
            "--status" => is_status = true,
            "--version" | "-V" => is_version = true,
            "--help" | "-h" => is_help = true,
            "--open-ui" => open_ui = true,
            "--replace-instance" => replace_instance = true,
            "--portable" => {}
            "--config" => {
                idx += 1;
                if idx < args.len() {
                    config_path = Some(PathBuf::from(&args[idx]));
                } else {
                    return Err(CoreError::Message("--config requires a file path".into()));
                }
            }
            "--pipe" => {
                idx += 1;
                if idx < args.len() {
                    explicit_pipe = Some(args[idx].clone());
                } else {
                    return Err(CoreError::Message("--pipe requires a pipe name".into()));
                }
            }
            other => {
                return Err(CoreError::Message(format!("Unknown argument: {other}")));
            }
        }
        idx += 1;
    }

    if is_version || is_help || is_smoke || is_status {
        attach_parent_console();
    }

    if is_version {
        println!("ryzentunerz {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if is_help {
        println!("RyzenTunerz Core Daemon & System Tray");
        println!("Usage: ryzentunerz.exe [OPTIONS]");
        println!("  --mock            Run with MockHardwareBackend and MockPowerProvider");
        println!("  --smoke-test      Run read-only hardware check and safe mock verification");
        println!("  --status          Query active core daemon over Named Pipe IPC");
        println!("  --pipe <NAME>     Override IPC pipe endpoint for --status");
        println!("  --config <PATH>   Use explicit TOML configuration file");
        println!("  --open-ui         Open Settings after the daemon starts");
        println!("  --replace-instance  Stop the current daemon before starting");
        println!("  --portable        Prefer ryzentunerz.toml alongside executable");
        println!("  -V, --version     Print version");
        return Ok(());
    }
    if is_smoke {
        return run_smoke_test();
    }
    if is_status {
        let pipe =
            explicit_pipe
                .as_deref()
                .unwrap_or(if is_mock { MOCK_PIPE_NAME } else { PIPE_NAME });
        let resp = send_ipc_request(
            pipe,
            &IpcRequest::GetStatus {
                include_telemetry: true,
            },
        )
        .map_err(|e| CoreError::Ipc(format!("Could not connect to core daemon: {e}")))?;
        println!(
            "{}",
            serde_json::to_string_pretty(&resp).unwrap_or_else(|_| format!("{resp:?}"))
        );
        return Ok(());
    }

    run_daemon_with_options(is_mock, config_path.as_deref(), open_ui, replace_instance)
}

// Keep AppRule referenced cleanly for core orchestration modules
#[allow(dead_code)]
fn _assert_rule_type(_: &AppRule) {}
