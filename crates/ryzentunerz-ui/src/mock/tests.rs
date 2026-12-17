use super::*;
use IpcRequest::*;

fn ok(mock: &mut MockUiBackend, req: IpcRequest) {
    let response = mock.handle(req);
    assert!(matches!(response, IpcResponse::Ok { .. }), "{response:?}");
}

#[test]
fn profile_toml_round_trip_creates_independent_custom_copy() {
    let mut mock = MockUiBackend::default();
    let IpcResponse::ExportedToml { toml_content, .. } = mock.handle(ExportProfileToml {
        profile_id: "gaming".into(),
    }) else {
        panic!()
    };
    ok(&mut mock, ImportProfileToml { toml_content });
    let profile = mock.state.config.profiles.last().unwrap().clone();
    assert!(!profile.is_builtin);
    assert_ne!(profile.id, "gaming");
    assert_eq!(profile.kind, ProfileKind::Custom);
    ok(
        &mut mock,
        DuplicateProfile {
            source_id: profile.id.clone(),
            new_name: "Another".into(),
        },
    );
    ok(
        &mut mock,
        DeleteProfile {
            profile_id: profile.id,
        },
    );
    assert_eq!(mock.state.config.profiles.last().unwrap().name, "Another");
    assert!(matches!(
        mock.handle(DeleteProfile {
            profile_id: "gaming".into()
        }),
        IpcResponse::Error { .. }
    ));
    assert!(matches!(
        mock.handle(ImportProfileToml {
            toml_content: "[invalid".into()
        }),
        IpcResponse::Error { .. }
    ));
}

#[test]
fn advanced_tuning_requires_independent_consents() {
    let mut mock = MockUiBackend::default();
    let req = ApplyAdHocTuning {
        tuning: TuningParams {
            igpu_clock_mhz: Some(900),
            co_all_core: Some(-3),
            ..Default::default()
        },
        windows_power: WindowsPowerConfig::default(),
    };
    assert!(matches!(
        mock.handle(req.clone()),
        IpcResponse::Error { .. }
    ));
    ok(
        &mut mock,
        GrantConsent {
            curve_optimizer: Some(true),
            igpu_clock: None,
        },
    );
    assert!(matches!(
        mock.handle(req.clone()),
        IpcResponse::Error { .. }
    ));
    assert!(mock.state.requested_vs_actual.is_none());
    ok(
        &mut mock,
        GrantConsent {
            curve_optimizer: None,
            igpu_clock: Some(true),
        },
    );
    ok(&mut mock, req);
    assert_eq!(
        mock.state
            .requested_vs_actual
            .as_ref()
            .unwrap()
            .entries
            .len(),
        2
    );
    assert!(mock.state.telemetry.is_none());
}

#[test]
fn restore_uses_captured_power_and_tuning() {
    let mut mock = MockUiBackend::default();
    ok(
        &mut mock,
        ApplyProfile {
            profile_id: "balanced".into(),
        },
    );
    ok(&mut mock, RecaptureOemSnapshot);
    let original = mock.state.power.clone();
    let tuning = mock.tuning.clone();
    ok(
        &mut mock,
        ApplyProfile {
            profile_id: "gaming".into(),
        },
    );
    ok(
        &mut mock,
        SetWindowsPowerPlan {
            guid: original.available_plans[1].guid.clone(),
        },
    );
    ok(
        &mut mock,
        SetWindowsPowerMode {
            mode: WindowsPowerMode::BestPerformance,
        },
    );
    ok(
        &mut mock,
        SetProcessorPowerSettings {
            ac: false,
            boost_mode: Some(ProcessorBoostMode::Disabled),
            min_state: Some(10),
            max_state: Some(75),
            max_freq_mhz: Some(2600),
            min_parked_cores_pct: Some(25),
        },
    );
    assert_ne!(mock.state.power, original);
    assert_ne!(mock.tuning, tuning);
    ok(&mut mock, RestoreOemSettings);
    assert_eq!(mock.state.power, original);
    assert_eq!(mock.tuning, tuning);
}

#[test]
fn processor_limits_round_trip_through_saved_profile_and_direct_edits() {
    let mut mock = MockUiBackend::default();
    mock.state.power.ac_online = false;
    ok(
        &mut mock,
        UpsertProfile {
            profile: Profile {
                id: "cpu-limits".into(),
                name: "CPU limits".into(),
                windows_power: WindowsPowerConfig {
                    max_freq_mhz: Some(0),
                    min_parked_cores_pct: Some(100),
                    dc_max_freq_mhz: Some(2500),
                    dc_min_parked_cores_pct: Some(10),
                    ..Default::default()
                },
                ..Default::default()
            },
        },
    );
    ok(
        &mut mock,
        ApplyProfile {
            profile_id: "cpu-limits".into(),
        },
    );
    ok(
        &mut mock,
        SetProcessorPowerSettings {
            ac: true,
            boost_mode: None,
            min_state: None,
            max_state: None,
            max_freq_mhz: None,
            min_parked_cores_pct: Some(50),
        },
    );
    ok(
        &mut mock,
        SetProcessorPowerSettings {
            ac: false,
            boost_mode: None,
            min_state: None,
            max_state: None,
            max_freq_mhz: Some(3200),
            min_parked_cores_pct: None,
        },
    );
    assert_eq!(mock.state.power.ac_max_freq_mhz, Some(0));
    assert_eq!(mock.state.power.ac_min_parked_cores_pct, Some(50));
    assert_eq!(mock.state.power.dc_max_freq_mhz, Some(3200));
    assert_eq!(mock.state.power.dc_min_parked_cores_pct, Some(10));
}

#[test]
fn settings_rules_and_subscription_are_session_local() {
    let mut mock = MockUiBackend::default();
    ok(&mut mock, SetTelemetrySubscription { active: true });
    assert!(mock.subscribed);
    ok(
        &mut mock,
        UpdateSettings {
            theme: ThemeMode::Light,
            start_with_windows: true,
            reapply_on_resume: false,
            apply_profile_on_startup: true,
            ryzenadj_dll_path: None,
            ryzenadj_cli_path: None,
            presentmon_path: None,
        },
    );
    ok(
        &mut mock,
        SetAdaptiveConfig {
            config: AdaptiveConfig {
                enabled: true,
                ..Default::default()
            },
        },
    );
    ok(
        &mut mock,
        UpsertAppRule {
            rule: AppRule {
                id: "first".into(),
                ..Default::default()
            },
        },
    );
    assert_eq!(mock.state.config.theme, ThemeMode::Light);
    assert!(mock.state.adaptive_state.active);
    assert_eq!(mock.state.config.app_rules.len(), 1);
    ok(
        &mut mock,
        DeleteAppRule {
            rule_id: "first".into(),
        },
    );
    assert!(mock.state.config.app_rules.is_empty());
    ok(&mut mock, SetTelemetrySubscription { active: false });
    assert!(!mock.subscribed);
    ok(&mut mock, Shutdown);
    assert!(matches!(
        mock.handle(GetStatus {
            include_telemetry: true
        }),
        IpcResponse::Error { .. }
    ));
    assert_eq!(MockUiBackend::default().state.config.theme, ThemeMode::Dark);
}

#[test]
fn overlay_config_and_toggle_update_status() {
    let mut mock = MockUiBackend::default();
    let config = OsdConfig {
        enabled: true,
        corner: OsdCorner::BottomRight,
        opacity_percent: 60,
        refresh_ms: 250,
        ..Default::default()
    };
    ok(
        &mut mock,
        SetOsdConfig {
            config: config.clone(),
        },
    );
    assert_eq!(mock.state.config.osd, config);
    assert!(mock.state.osd_status.active);
    ok(&mut mock, ToggleOsd);
    assert_eq!(
        mock.state.config.osd,
        OsdConfig {
            enabled: false,
            ..config
        }
    );
    assert!(!mock.state.osd_status.active);
    ok(&mut mock, ToggleOsd);
    assert!(mock.state.config.osd.enabled);
    assert!(mock.state.osd_status.active);
}

#[test]
fn automation_settings_are_saved_in_the_snapshot() {
    let mut mock = MockUiBackend::default();
    let power = PowerAutomationConfig {
        auto_switch_enabled: true,
        low_battery_threshold_percent: 35,
        ..Default::default()
    };
    let hotkeys = HotkeyConfig {
        enabled: true,
        tray_notifications_enabled: false,
        toggle_osd: Some("Ctrl+Shift+O".into()),
        ..Default::default()
    };
    let watchdog = WatchdogConfig {
        enabled: true,
        interval_s: 120,
    };
    ok(
        &mut mock,
        SetPowerAutomation {
            config: power.clone(),
        },
    );
    ok(
        &mut mock,
        SetHotkeyConfig {
            config: hotkeys.clone(),
        },
    );
    ok(
        &mut mock,
        SetWatchdogConfig {
            config: watchdog.clone(),
        },
    );
    assert_eq!(mock.state.config.power_automation, power);
    assert_eq!(mock.state.config.hotkeys, hotkeys);
    assert_eq!(mock.state.config.watchdog, watchdog);
}

#[test]
fn running_app_list_contains_sample_windows_with_executable_paths() {
    let mut mock = MockUiBackend::default();
    let IpcResponse::RunningApps { apps } = mock.handle(ListRunningApps) else {
        panic!("Expected running applications");
    };
    assert_eq!(apps.len(), 3);
    assert!(apps.iter().any(|app| app.exe_name == "Cyberpunk2077.exe"));
    for app in apps {
        assert_ne!(app.pid, 0);
        assert!(!app.window_title.is_empty());
        assert!(std::path::Path::new(&app.full_path).is_absolute());
        assert!(app.full_path.ends_with(&app.exe_name));
    }
}

#[test]
fn backup_round_trip_preserves_local_consent_and_baseline() {
    let mut source = MockUiBackend::default();
    source.state.config.theme = ThemeMode::Light;
    source.state.config.osd.enabled = true;
    source.state.config.power_automation.auto_switch_enabled = true;
    source.state.config.hotkeys.enabled = true;
    source.state.config.watchdog.enabled = true;
    source.state.config.consent.igpu_clock_accepted = true;
    source.state.config.active_profile_id = "gaming".into();
    source.state.config.oem_snapshot = None;
    let IpcResponse::ExportedConfigToml { toml_content } = source.handle(ExportFullConfigToml)
    else {
        panic!("Expected a full backup");
    };
    let parsed = toml::from_str::<RyzenTunerzConfig>(&toml_content).unwrap();
    assert_eq!(parsed, source.state.config);

    let mut recipient = MockUiBackend::default();
    recipient.state.config.consent.curve_optimizer_accepted = true;
    let mut expected = source.state.config.clone();
    expected.consent.clone_from(&recipient.state.config.consent);
    expected
        .oem_snapshot
        .clone_from(&recipient.state.config.oem_snapshot);
    ok(&mut recipient, ImportFullConfigToml { toml_content });
    assert_eq!(recipient.state.config, expected);
    assert_eq!(recipient.state.active_profile_id, "gaming");
    assert_eq!(recipient.state.effective_profile_id, "gaming");
    assert!(recipient.state.osd_status.active);

    assert!(matches!(
        recipient.handle(ImportFullConfigToml {
            toml_content: "[invalid".into()
        }),
        IpcResponse::Error { .. }
    ));
    assert_eq!(recipient.state.config, expected);
}

#[test]
fn advanced_processor_readback_keeps_ac_and_dc_separate() {
    let mut mock = MockUiBackend::default();
    let previous_ac = mock.state.power.ac_epp_percent;
    ok(
        &mut mock,
        SetAdvancedProcessorPower {
            ac: false,
            settings: AdvancedProcessorPowerRequest {
                epp_percent: Some(45),
                perf_dec_policy: Some(PerfScalingPolicy::Single),
                ..Default::default()
            },
        },
    );
    assert_eq!(mock.state.power.ac_epp_percent, previous_ac);
    assert_eq!(mock.state.power.dc_epp_percent, Some(45));
    assert_eq!(
        mock.state.power.dc_perf_dec_policy,
        Some(PerfScalingPolicy::Single)
    );
}

#[test]
fn benchmark_and_autotune_simulate_completion() {
    let mut mock = MockUiBackend::default();
    ok(
        &mut mock,
        StartBenchmark {
            config: BenchmarkConfig {
                target_exe: "game.exe".into(),
                duration_s: 10,
                ..Default::default()
            },
        },
    );
    mock.started_at_ms = Some(now_ms() - 11_000);
    mock.advance_capture();
    assert_eq!(mock.state.benchmark.phase, BenchmarkPhase::Completed);
    assert_eq!(
        mock.state.benchmark_history[0].metadata.capture_backend,
        BenchmarkCaptureBackend::Mock
    );
    ok(
        &mut mock,
        StartAutoTune {
            config: AutoTuneConfig {
                target_exe: "game.exe".into(),
                step_duration_s: 10,
                ..Default::default()
            },
        },
    );
    mock.started_at_ms = Some(now_ms() - 21_000);
    mock.advance_capture();
    assert_eq!(mock.state.autotune.phase, BenchmarkPhase::Completed);
    assert_eq!(mock.state.autotune.best_candidate_index, Some(1));
    let original = mock.tuning.clone();
    ok(
        &mut mock,
        ApplyAutoTuneBest {
            save_profile_name: None,
        },
    );
    assert_ne!(mock.tuning, original);
    ok(&mut mock, RollbackAutoTune);
    assert_eq!(mock.tuning, original);
}
