use ryzentunerz_common::{
    AdaptiveConfig, AppRule, ApplyParamStatus, BackendKind, BackendStatus, IpcRequest, IpcResponse,
    RyzenFamily, SecurityStatus, TuningParams, WindowsPowerConfig, WindowsPowerMode,
};
use ryzentunerz_core::{
    backend::{
        BackendError, BackendTelemetryReadout, HardwareBackend, MockHardwareBackend,
        TuningParamCommand,
    },
    config,
    core::{
        CoreApp,
        ipc_server::{IpcEnvelope, send_ipc_request, spawn_ipc_server},
    },
    events::SystemEvent,
    hardware,
    power::{MockPowerProvider, PowerError, PowerProvider},
    profiles, safety,
};
use std::{
    fs,
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

struct SharedMockBackend(Arc<Mutex<MockHardwareBackend>>);

impl HardwareBackend for SharedMockBackend {
    fn kind(&self) -> BackendKind {
        self.0.lock().unwrap().kind()
    }
    fn status(&self) -> BackendStatus {
        self.0.lock().unwrap().status()
    }
    fn family(&self) -> RyzenFamily {
        self.0.lock().unwrap().family()
    }
    fn bios_if_ver(&self) -> Option<i32> {
        self.0.lock().unwrap().bios_if_ver()
    }
    fn refresh_table(&mut self) -> Result<(), BackendError> {
        self.0.lock().unwrap().refresh_table()
    }
    fn read_pm_telemetry(&self) -> Result<BackendTelemetryReadout, BackendError> {
        self.0.lock().unwrap().read_pm_telemetry()
    }
    fn apply_param(&mut self, cmd: TuningParamCommand) -> Result<(), BackendError> {
        self.0.lock().unwrap().apply_param(cmd)
    }
}

struct SharedMockPower(Arc<Mutex<MockPowerProvider>>);

impl PowerProvider for SharedMockPower {
    fn read_state(&self) -> Result<ryzentunerz_common::PowerState, PowerError> {
        self.0.lock().unwrap().read_state()
    }
    fn set_power_mode(&mut self, mode: WindowsPowerMode) -> Result<(), PowerError> {
        self.0.lock().unwrap().set_power_mode(mode)
    }
    fn set_power_plan(&mut self, guid: &str) -> Result<(), PowerError> {
        self.0.lock().unwrap().set_power_plan(guid)
    }
    fn set_processor_settings(
        &mut self,
        ac: bool,
        boost_mode: Option<ryzentunerz_common::ProcessorBoostMode>,
        min_state: Option<u8>,
        max_state: Option<u8>,
    ) -> Result<(), PowerError> {
        self.0
            .lock()
            .unwrap()
            .set_processor_settings(ac, boost_mode, min_state, max_state)
    }
}

struct TempConfigDir {
    path: PathBuf,
}

impl TempConfigDir {
    fn new(name: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "ryzentunerz-int-{name}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn config_file(&self) -> PathBuf {
        self.path.join("config.toml")
    }
}

impl Drop for TempConfigDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn make_test_app(
    cfg_path: PathBuf,
    mock_hw: Arc<Mutex<MockHardwareBackend>>,
    mock_pw: Arc<Mutex<MockPowerProvider>>,
) -> CoreApp {
    let load = config::load_config(&cfg_path);
    let hw = MockHardwareBackend::hardware_info();
    let sec = SecurityStatus::default();
    CoreApp::with_providers(
        true,
        cfg_path,
        load,
        hw,
        sec,
        Box::new(SharedMockBackend(mock_hw)),
        Box::new(SharedMockPower(mock_pw)),
    )
    .expect("CoreApp test initialization")
}

#[test]
fn integration_hardware_capabilities_and_host_cpuid_safe_read() {
    let host = hardware::detect_hardware();
    assert!(host.logical_cores >= 1);
    assert!(!host.brand_name.is_empty());

    assert_eq!(
        hardware::classify_cpuid_family("AuthenticAMD", 0x19, 68),
        RyzenFamily::Rembrandt
    );
    assert_eq!(
        hardware::classify_cpuid_family("AuthenticAMD", 0x17, 96),
        RyzenFamily::Renoir
    );
    assert_eq!(
        hardware::classify_cpuid_family("AuthenticAMD", 0x19, 116),
        RyzenFamily::Phoenix
    );
    assert_eq!(
        hardware::classify_cpuid_family("AuthenticAMD", 0x1A, 36),
        RyzenFamily::StrixPoint
    );
    assert_eq!(
        hardware::classify_cpuid_family("GenuineIntel", 0x06, 0x9A),
        RyzenFamily::NonAmd
    );

    let rembrandt = hardware::effective_capabilities(RyzenFamily::Rembrandt, true);
    assert!(rembrandt.stapm_limit && rembrandt.curve_optimizer_all_core && rembrandt.igpu_clock);

    let renoir = hardware::effective_capabilities(RyzenFamily::Renoir, true);
    assert!(renoir.stapm_limit && renoir.curve_optimizer_all_core);

    let raven = hardware::effective_capabilities(RyzenFamily::Raven, true);
    assert!(raven.stapm_limit && !raven.curve_optimizer_all_core && !raven.igpu_clock);

    let degraded = hardware::effective_capabilities(RyzenFamily::Rembrandt, false);
    assert!(!degraded.stapm_limit && degraded.windows_power_plan && degraded.windows_power_mode);
}

#[test]
fn integration_profiles_oem_relative_crud_and_toml_roundtrip() {
    let dir = TempConfigDir::new("profiles");
    let low_tdp_mock = Arc::new(Mutex::new(MockHardwareBackend::with_oem_limits(
        TuningParams {
            stapm_limit_mw: Some(15_000),
            slow_limit_mw: Some(18_000),
            fast_limit_mw: Some(25_000),
            tctl_temp_c: Some(90),
            stapm_time_s: Some(275),
            slow_time_s: Some(5),
            ..Default::default()
        },
    )));
    let pw = Arc::new(Mutex::new(MockPowerProvider::default()));
    let mut app = make_test_app(dir.config_file(), low_tdp_mock, pw);

    let eco = profiles::find_profile(&app.config().profiles, "eco").unwrap();
    let perf = profiles::find_profile(&app.config().profiles, "performance").unwrap();
    // Derived relative to 15W OEM, NOT universal 45W+ preset.
    assert_eq!(eco.tuning.stapm_limit_mw, Some(12_000));
    assert!(perf.tuning.stapm_limit_mw.unwrap() <= 20_000);

    // Duplicate -> Export -> Delete -> Import round-trip via IPC
    let (resp, _) = app.handle_ipc_request(IpcRequest::DuplicateProfile {
        source_id: "balanced".into(),
        new_name: "Quiet Coding".into(),
    });
    assert!(matches!(resp, IpcResponse::Status(_)));
    let custom_id = app
        .config()
        .profiles
        .iter()
        .find(|p| p.name == "Quiet Coding")
        .unwrap()
        .id
        .clone();

    let (exp, _) = app.handle_ipc_request(IpcRequest::ExportProfileToml {
        profile_id: custom_id.clone(),
    });
    let toml_content = match exp {
        IpcResponse::ExportedToml { toml_content, .. } => toml_content,
        other => panic!("expected ExportedToml, got {other:?}"),
    };

    let (del, _) = app.handle_ipc_request(IpcRequest::DeleteProfile {
        profile_id: custom_id.clone(),
    });
    assert!(matches!(del, IpcResponse::Status(_)));
    assert!(profiles::find_profile(&app.config().profiles, &custom_id).is_none());

    let (imp, _) = app.handle_ipc_request(IpcRequest::ImportProfileToml { toml_content });
    assert!(matches!(imp, IpcResponse::Status(_)));
    assert!(
        app.config()
            .profiles
            .iter()
            .any(|p| p.name == "Quiet Coding" && !p.is_builtin)
    );

    // Protecting built-in OEM Default from deletion
    let (prot, _) = app.handle_ipc_request(IpcRequest::DeleteProfile {
        profile_id: "oem_default".into(),
    });
    assert!(matches!(prot, IpcResponse::Error { .. }));
}

#[test]
fn integration_sleep_resume_detects_reset_and_reapplies() {
    let dir = TempConfigDir::new("sleep");
    let hw = Arc::new(Mutex::new(MockHardwareBackend::default()));
    let pw = Arc::new(Mutex::new(MockPowerProvider::default()));
    let mut app = make_test_app(dir.config_file(), Arc::clone(&hw), pw);

    let (resp, _) = app.handle_ipc_request(IpcRequest::ApplyProfile {
        profile_id: "eco".into(),
    });
    assert!(matches!(resp, IpcResponse::Status(_)));
    let eco_stapm = profiles::find_profile(&app.config().profiles, "eco")
        .unwrap()
        .tuning
        .stapm_limit_mw;
    assert_eq!(
        hw.lock()
            .unwrap()
            .read_current_limits()
            .unwrap()
            .stapm_limit_mw,
        eco_stapm
    );

    // Simulate BIOS/EC wiping limits back to OEM 45W during sleep
    app.handle_system_event(SystemEvent::Suspend);
    hw.lock().unwrap().simulate_sleep_reset();
    assert_eq!(
        hw.lock()
            .unwrap()
            .read_current_limits()
            .unwrap()
            .stapm_limit_mw,
        Some(45_000)
    );

    // Resume triggers detection and re-application of Eco profile
    app.handle_system_event(SystemEvent::Resume);
    assert_eq!(
        hw.lock()
            .unwrap()
            .read_current_limits()
            .unwrap()
            .stapm_limit_mw,
        eco_stapm
    );
}

#[test]
fn integration_per_app_priority_override_and_restore() {
    let dir = TempConfigDir::new("app_rules");
    let hw = Arc::new(Mutex::new(MockHardwareBackend::default()));
    let pw = Arc::new(Mutex::new(MockPowerProvider::default()));
    let mut app = make_test_app(dir.config_file(), Arc::clone(&hw), pw);

    app.handle_ipc_request(IpcRequest::ApplyProfile {
        profile_id: "balanced".into(),
    });
    assert_eq!(app.effective_profile_id(), "balanced");

    app.handle_ipc_request(IpcRequest::UpsertAppRule {
        rule: AppRule {
            id: "low".into(),
            name: "Generic Game".into(),
            exe_pattern: "game.exe".into(),
            match_full_path: false,
            profile_id: "performance".into(),
            priority: 5,
            enabled: true,
        },
    });
    app.handle_ipc_request(IpcRequest::UpsertAppRule {
        rule: AppRule {
            id: "high".into(),
            name: "Specific Path".into(),
            exe_pattern: r"D:\Games\game.exe".into(),
            match_full_path: true,
            profile_id: "gaming".into(),
            priority: 50,
            enabled: true,
        },
    });

    app.handle_system_event(SystemEvent::ForegroundAppChanged {
        exe_name: "Game.exe".into(),
        full_path: r"d:\games\game.EXE".into(),
    });
    assert_eq!(app.effective_profile_id(), "gaming");
    assert_eq!(app.config().active_profile_id, "balanced");
    assert_eq!(
        app.active_app_override().unwrap().previous_profile_id,
        "balanced"
    );

    // Switching focus to unrelated desktop app restores Balanced
    app.handle_system_event(SystemEvent::ForegroundAppChanged {
        exe_name: "notepad.exe".into(),
        full_path: r"C:\Windows\notepad.exe".into(),
    });
    assert_eq!(app.effective_profile_id(), "balanced");
    assert!(app.active_app_override().is_none());
}

#[test]
fn integration_adaptive_disabled_noop_and_dgpu_acdc_cooldown() {
    let dir = TempConfigDir::new("adaptive");
    let hw = Arc::new(Mutex::new(MockHardwareBackend::default()));
    let pw = Arc::new(Mutex::new(MockPowerProvider::default()));
    let mut app = make_test_app(dir.config_file(), Arc::clone(&hw), Arc::clone(&pw));

    app.handle_ipc_request(IpcRequest::ApplyProfile {
        profile_id: "oem_default".into(),
    });
    let cmds_before = hw.lock().unwrap().applied_commands().len();

    // Adaptive disabled -> zero adaptive action or hardware writes
    assert!(!app.run_adaptive_step(1_000));
    assert_eq!(hw.lock().unwrap().applied_commands().len(), cmds_before);

    // Enable adaptive with dGPU load + DC transition
    app.handle_ipc_request(IpcRequest::SetAdaptiveConfig {
        config: AdaptiveConfig {
            enabled: true,
            cooldown_ms: 10_000,
            dgpu_headroom_enabled: true,
            dgpu_util_threshold_percent: 65.0,
            dgpu_cpu_cap_ratio: 0.78,
            battery_eco_bias: true,
            ..Default::default()
        },
    });

    hw.lock().unwrap().set_simulated_load(75.0, 90.0, 80.0);
    assert!(app.run_adaptive_step(20_000));
    let after_dgpu = hw
        .lock()
        .unwrap()
        .read_current_limits()
        .unwrap()
        .stapm_limit_mw
        .unwrap();
    assert!(
        after_dgpu < 45_000,
        "expected dGPU headroom cap < 45W, got {after_dgpu}"
    );

    // Within cooldown window -> no adjustment
    assert!(!app.run_adaptive_step(22_000));

    // Charger unplugged -> battery bias reacts cleanly
    app.handle_system_event(SystemEvent::AcPowerChanged { ac_online: false });
    let status = app.status_snapshot();
    assert!(!status.power.ac_online);
}

#[test]
fn integration_consent_gate_firmware_rejection_and_oem_restore() {
    let dir = TempConfigDir::new("safety");
    let hw = Arc::new(Mutex::new(MockHardwareBackend::default()));
    let pw = Arc::new(Mutex::new(MockPowerProvider::default()));
    let mut app = make_test_app(dir.config_file(), Arc::clone(&hw), pw);

    // Try ad-hoc CO + iGPU clock WITHOUT consent -> must not write CO or GfxClk
    let (resp, _) = app.handle_ipc_request(IpcRequest::ApplyAdHocTuning {
        tuning: TuningParams {
            co_all_core: Some(-15),
            igpu_clock_mhz: Some(1800),
            ..Default::default()
        },
        windows_power: WindowsPowerConfig::default(),
    });
    assert!(matches!(resp, IpcResponse::Status(_)));
    let report = app.status_snapshot().requested_vs_actual.unwrap();
    assert!(
        report
            .entries
            .iter()
            .all(|e| e.status == ApplyParamStatus::SkippedNoConsent)
    );
    assert!(
        hw.lock()
            .unwrap()
            .applied_commands()
            .iter()
            .all(|c| !matches!(
                c,
                TuningParamCommand::CoAllCoreEncoded(_) | TuningParamCommand::GfxClkMhz(_)
            ))
    );

    // Grant CO consent, simulate firmware rejecting CO -> error is surfaced honestly
    hw.lock().unwrap().reject_coall = true;
    app.handle_ipc_request(IpcRequest::GrantConsent {
        curve_optimizer: Some(true),
        igpu_clock: Some(false),
    });
    app.handle_ipc_request(IpcRequest::ApplyAdHocTuning {
        tuning: TuningParams {
            co_all_core: Some(-15),
            ..Default::default()
        },
        windows_power: WindowsPowerConfig::default(),
    });
    let report = app.status_snapshot().requested_vs_actual.unwrap();
    assert!(!report.firmware_rejections.is_empty());
    assert_eq!(
        report.entries[0].status,
        ApplyParamStatus::RejectedByFirmware
    );

    // Restore OEM resets CO=0 (clear reject_coall first so reset succeeds) and restores 45W OEM
    hw.lock().unwrap().reject_coall = false;
    app.handle_ipc_request(IpcRequest::ApplyProfile {
        profile_id: "eco".into(),
    });
    let (restore, _) = app.handle_ipc_request(IpcRequest::RestoreOemSettings);
    assert!(matches!(restore, IpcResponse::Status(_)));
    assert_eq!(app.effective_profile_id(), "oem_default");
    assert_eq!(
        hw.lock()
            .unwrap()
            .read_current_limits()
            .unwrap()
            .stapm_limit_mw,
        Some(45_000)
    );
}

#[test]
fn integration_config_persistence_and_corrupt_recovery() {
    let dir = TempConfigDir::new("persist");
    let cfg_path = dir.config_file();

    {
        let hw = Arc::new(Mutex::new(MockHardwareBackend::default()));
        let pw = Arc::new(Mutex::new(MockPowerProvider::default()));
        let mut app = make_test_app(cfg_path.clone(), hw, pw);
        app.handle_ipc_request(IpcRequest::DuplicateProfile {
            source_id: "balanced".into(),
            new_name: "Persisted Custom".into(),
        });
        app.handle_ipc_request(IpcRequest::ApplyProfile {
            profile_id: "persisted_custom".into(),
        });
    }

    // Re-open CoreApp from disk -> custom profile & active selection survive
    {
        let hw = Arc::new(Mutex::new(MockHardwareBackend::default()));
        let pw = Arc::new(Mutex::new(MockPowerProvider::default()));
        let app = make_test_app(cfg_path.clone(), hw, pw);
        assert_eq!(app.config().active_profile_id, "persisted_custom");
        assert!(profiles::find_profile(&app.config().profiles, "persisted_custom").is_some());
    }

    // Corrupt TOML on disk -> safely backed up and defaults restored
    fs::write(&cfg_path, "not = [valid = toml").unwrap();
    let hw = Arc::new(Mutex::new(MockHardwareBackend::default()));
    let pw = Arc::new(Mutex::new(MockPowerProvider::default()));
    let app = make_test_app(cfg_path.clone(), hw, pw);
    assert_eq!(app.config().active_profile_id, "oem_default");
    let has_bak = fs::read_dir(&dir.path)
        .unwrap()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().contains(".corrupt."));
    assert!(has_bak, "expected corrupt config backup file");
    let _ = safety::encode_coall(-10);
}

#[test]
fn integration_named_pipe_ipc_roundtrip() {
    let dir = TempConfigDir::new("ipc");
    let hw = Arc::new(Mutex::new(MockHardwareBackend::default()));
    let pw = Arc::new(Mutex::new(MockPowerProvider::default()));
    let mut app = make_test_app(dir.config_file(), Arc::clone(&hw), pw);

    let pipe_name = format!(
        r"\\.\pipe\RyzenTunerzIntTest_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );

    let (ipc_tx, ipc_rx) = mpsc::channel::<IpcEnvelope>();
    let mut server = spawn_ipc_server(&pipe_name, ipc_tx).expect("spawn IPC server");

    let server_thread = thread::spawn(move || {
        while let Ok(env) = ipc_rx.recv_timeout(Duration::from_secs(5)) {
            let (resp, quit) = app.handle_ipc_request(env.request);
            let _ = env.reply.send(resp);
            if quit {
                break;
            }
        }
        app
    });

    let r1 = send_ipc_request(
        &pipe_name,
        &IpcRequest::GetStatus {
            include_telemetry: true,
        },
    )
    .expect("GetStatus");
    match r1 {
        IpcResponse::Status(s) => {
            assert!(s.is_mock);
            assert_eq!(s.hardware.family, RyzenFamily::Rembrandt);
            assert!(s.telemetry.is_some());
        }
        other => panic!("unexpected response: {other:?}"),
    }

    let r2 = send_ipc_request(
        &pipe_name,
        &IpcRequest::ApplyProfile {
            profile_id: "gaming".into(),
        },
    )
    .expect("ApplyProfile");
    match r2 {
        IpcResponse::Status(s) => assert_eq!(s.effective_profile_id, "gaming"),
        other => panic!("unexpected response: {other:?}"),
    }

    let r3 = send_ipc_request(&pipe_name, &IpcRequest::RestoreOemSettings).expect("RestoreOem");
    match r3 {
        IpcResponse::Status(s) => assert_eq!(s.effective_profile_id, "oem_default"),
        other => panic!("unexpected response: {other:?}"),
    }

    let r4 = send_ipc_request(&pipe_name, &IpcRequest::Shutdown).expect("Shutdown");
    assert!(matches!(r4, IpcResponse::Ok { .. }));

    server.shutdown();
    let app_final = server_thread.join().expect("server worker joined");
    assert_eq!(app_final.effective_profile_id(), "oem_default");
    assert_eq!(
        hw.lock()
            .unwrap()
            .read_current_limits()
            .unwrap()
            .stapm_limit_mw,
        Some(45_000)
    );
}

#[test]
fn integration_oem_restore_preserves_separate_ac_and_dc_settings() {
    use ryzentunerz_common::ProcessorBoostMode;

    let dir = TempConfigDir::new("acdc_oem");
    let hw = Arc::new(Mutex::new(MockHardwareBackend::default()));
    let mut pw_inner = MockPowerProvider::default();
    pw_inner
        .set_processor_settings(
            true,
            Some(ProcessorBoostMode::Aggressive),
            Some(10),
            Some(100),
        )
        .unwrap();
    pw_inner
        .set_processor_settings(false, Some(ProcessorBoostMode::Disabled), Some(5), Some(75))
        .unwrap();
    let pw = Arc::new(Mutex::new(pw_inner));
    let mut app = make_test_app(dir.config_file(), Arc::clone(&hw), Arc::clone(&pw));

    // Modify both AC and DC away from OEM while unplugged (DC)
    app.handle_ipc_request(IpcRequest::SetProcessorPowerSettings {
        ac: true,
        boost_mode: Some(ProcessorBoostMode::Disabled),
        min_state: Some(50),
        max_state: Some(80),
    });
    app.handle_ipc_request(IpcRequest::SetProcessorPowerSettings {
        ac: false,
        boost_mode: Some(ProcessorBoostMode::Aggressive),
        min_state: Some(25),
        max_state: Some(100),
    });
    pw.lock().unwrap().set_ac_online(false);

    let (resp, _) = app.handle_ipc_request(IpcRequest::RestoreOemSettings);
    assert!(matches!(resp, IpcResponse::Status(_)));
    let state = pw.lock().unwrap().read_state().unwrap();
    assert_eq!(state.ac_boost_mode, Some(ProcessorBoostMode::Aggressive));
    assert_eq!(state.ac_min_state, Some(10));
    assert_eq!(state.ac_max_state, Some(100));
    assert_eq!(state.dc_boost_mode, Some(ProcessorBoostMode::Disabled));
    assert_eq!(state.dc_min_state, Some(5));
    assert_eq!(state.dc_max_state, Some(75));
}

#[test]
fn integration_adhoc_resume_reapplies_adhoc_after_sleep_reset() {
    let dir = TempConfigDir::new("adhoc_resume");
    let hw = Arc::new(Mutex::new(MockHardwareBackend::default()));
    let pw = Arc::new(Mutex::new(MockPowerProvider::default()));
    let mut app = make_test_app(dir.config_file(), Arc::clone(&hw), pw);

    app.handle_ipc_request(IpcRequest::ApplyAdHocTuning {
        tuning: TuningParams {
            stapm_limit_mw: Some(27_000),
            slow_limit_mw: Some(32_000),
            fast_limit_mw: Some(38_000),
            tctl_temp_c: Some(81),
            ..Default::default()
        },
        windows_power: WindowsPowerConfig::default(),
    });
    assert_eq!(
        hw.lock()
            .unwrap()
            .read_current_limits()
            .unwrap()
            .stapm_limit_mw,
        Some(27_000)
    );

    hw.lock().unwrap().simulate_sleep_reset();
    assert_eq!(
        hw.lock()
            .unwrap()
            .read_current_limits()
            .unwrap()
            .stapm_limit_mw,
        Some(45_000)
    );

    app.handle_system_event(SystemEvent::Resume);
    assert_eq!(
        hw.lock()
            .unwrap()
            .read_current_limits()
            .unwrap()
            .stapm_limit_mw,
        Some(27_000)
    );
}

#[test]
fn integration_backend_path_validation_rejects_unc_and_untrusted_elevated_paths() {
    let dir = TempConfigDir::new("path_sec");
    let hw = Arc::new(Mutex::new(MockHardwareBackend::default()));
    let pw = Arc::new(Mutex::new(MockPowerProvider::default()));
    let mut app = make_test_app(dir.config_file(), hw, pw);

    let (resp, _) = app.handle_ipc_request(IpcRequest::UpdateSettings {
        theme: ryzentunerz_common::ThemeMode::Dark,
        start_with_windows: false,
        reapply_on_resume: true,
        apply_profile_on_startup: false,
        ryzenadj_dll_path: Some(r"\\evil-server\share\libryzenadj.dll".into()),
        ryzenadj_cli_path: None,
    });
    assert!(matches!(
        resp,
        IpcResponse::Error { ref code, .. } if code == "restricted_backend_path"
    ));

    let err = hardware::validate_backend_binary_path(
        r"C:\Temp\evil.dll",
        "libryzenadj.dll",
        true,
        Some(&dir.path),
    );
    assert!(err.is_err());

    let untrusted_file = dir.path.join("libryzenadj.dll");
    fs::write(&untrusted_file, b"stub").unwrap();
    let other_exe_dir = dir.path.join("app_bin");
    fs::create_dir_all(&other_exe_dir).unwrap();
    let elevated_err = hardware::validate_backend_binary_path(
        untrusted_file.to_str().unwrap(),
        "libryzenadj.dll",
        true,
        Some(&other_exe_dir),
    );
    assert!(elevated_err.is_err());
}

#[test]
fn integration_mock_mode_without_explicit_config_stays_in_memory() {
    let mut app = CoreApp::new(true, None).expect("mock CoreApp without config");
    assert!(app.status_snapshot().is_mock);
    let (resp, _) = app.handle_ipc_request(IpcRequest::ApplyProfile {
        profile_id: "eco".into(),
    });
    assert!(matches!(resp, IpcResponse::Status(_)));
    assert_eq!(app.effective_profile_id(), "eco");
}
