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
        },
    );
    assert_ne!(mock.state.power, original);
    assert_ne!(mock.tuning, tuning);
    ok(&mut mock, RestoreOemSettings);
    assert_eq!(mock.state.power, original);
    assert_eq!(mock.tuning, tuning);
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
