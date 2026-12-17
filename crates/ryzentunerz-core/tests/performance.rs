use ryzentunerz_common::{
    AutoTuneConfig, AutoTuneObjective, BenchmarkConfig, BenchmarkPhase, CoreStatusSnapshot,
    IpcRequest, IpcResponse, ProfileKind,
};
use ryzentunerz_core::core::CoreApp;
use std::time::{Duration, Instant};

fn request(app: &mut CoreApp, request: IpcRequest) -> Box<CoreStatusSnapshot> {
    match app.handle_ipc_request(request).0 {
        IpcResponse::Status(status) => status,
        other => panic!("Expected status, got {other:?}"),
    }
}

fn start_tuning(app: &mut CoreApp) {
    let status = request(
        app,
        IpcRequest::StartAutoTune {
            config: AutoTuneConfig {
                target_exe: "test-game.exe".into(),
                objective: AutoTuneObjective::MaxFps,
                step_duration_s: 15,
                ..Default::default()
            },
        },
    );
    assert_eq!(status.autotune.phase, BenchmarkPhase::Running);
    assert_eq!(status.autotune.config.unwrap().min_improvement_pct, 2.);
}

#[test]
fn mock_benchmark_runs_then_supports_baseline_deletion_and_cancel() {
    let mut app = CoreApp::new(true, None).unwrap();
    let config = BenchmarkConfig {
        duration_s: 30,
        target_exe: "test-game.exe".into(),
        prefer_presentmon: true,
        ..Default::default()
    };
    let status = request(
        &mut app,
        IpcRequest::StartBenchmark {
            config: config.clone(),
        },
    );
    assert_eq!(status.benchmark.phase, BenchmarkPhase::Running);
    let now = Instant::now();
    for step in 0..4 {
        app.tick_autotune(now + Duration::from_millis(step * 10));
    }
    let status = app.status_snapshot();
    assert_eq!(status.benchmark.phase, BenchmarkPhase::Completed);
    let record = &status.benchmark_history[0];
    assert_eq!(record.metrics.frame_count, 1200);
    assert!(record.metrics.avg_fps > 70.);
    assert!(record.metrics.fps_per_watt.is_some());
    assert!(record.metrics.avg_cpu_temp_c.is_some());
    assert!(record.metrics.avg_gpu_temp_c.is_some());
    let id = record.id.clone();
    let status = request(
        &mut app,
        IpcRequest::SetBenchmarkBaseline { id: id.clone() },
    );
    assert!(status.benchmark_history[0].is_baseline);
    let status = request(&mut app, IpcRequest::DeleteBenchmark { id });
    assert!(status.benchmark_history.is_empty());
    request(&mut app, IpcRequest::StartBenchmark { config });
    let status = request(&mut app, IpcRequest::CancelBenchmark);
    assert_eq!(status.benchmark.phase, BenchmarkPhase::Cancelled);
    assert!(status.benchmark_history.is_empty());
}

#[test]
fn mock_autotune_restores_after_trials_then_applies_and_rolls_back_saved_custom_profile() {
    let mut app = CoreApp::new(true, None).unwrap();
    let limits = app.backend_mut().read_current_limits().unwrap();
    let power = app.power_mut().read_state().unwrap();
    let initial_id = app.status_snapshot().active_profile_id;
    start_tuning(&mut app);
    let now = Instant::now();
    for step in 0..100 {
        app.tick_autotune(now + Duration::from_millis(step * 10));
        if app.status_snapshot().autotune.phase != BenchmarkPhase::Running {
            break;
        }
    }
    let state = app.status_snapshot().autotune;
    assert_eq!(state.phase, BenchmarkPhase::Completed, "{state:?}");
    assert!(state.baseline.unwrap().metrics.frame_count >= 1000);
    assert!(state.best_candidate_index.is_some());
    assert!(state.candidates.iter().any(|candidate| candidate.accepted));
    assert!(state.candidates.iter().any(|candidate| !candidate.accepted));
    assert_eq!(app.backend_mut().read_current_limits().unwrap(), limits);
    assert_eq!(app.power_mut().read_state().unwrap(), power);
    let status = request(
        &mut app,
        IpcRequest::ApplyAutoTuneBest {
            save_profile_name: Some("Measured Gaming".into()),
        },
    );
    assert_ne!(app.backend_mut().read_current_limits().unwrap(), limits);
    let profile = status
        .config
        .profiles
        .iter()
        .find(|profile| profile.id == status.active_profile_id)
        .unwrap();
    assert_eq!(profile.name, "Measured Gaming");
    assert_eq!(profile.kind, ProfileKind::Custom);

    let status = request(&mut app, IpcRequest::RollbackAutoTune);
    assert_eq!(status.active_profile_id, initial_id);
    assert_eq!(status.autotune.phase, BenchmarkPhase::Cancelled);
    assert_eq!(app.backend_mut().read_current_limits().unwrap(), limits);
    assert_eq!(app.power_mut().read_state().unwrap(), power);
    assert!(
        status
            .config
            .profiles
            .iter()
            .any(|profile| profile.name == "Measured Gaming")
    );
}

#[test]
fn mock_autotune_cancel_during_candidate_restores_exact_hardware_and_windows_state() {
    let mut app = CoreApp::new(true, None).unwrap();
    let limits = app.backend_mut().read_current_limits().unwrap();
    let power = app.power_mut().read_state().unwrap();
    let initial_id = app.status_snapshot().active_profile_id;
    start_tuning(&mut app);
    let now = Instant::now();
    for step in 0..10 {
        app.tick_autotune(now + Duration::from_millis(step * 10));
        if app.backend_mut().read_current_limits().unwrap() != limits {
            break;
        }
    }
    assert_ne!(app.backend_mut().read_current_limits().unwrap(), limits);
    let status = request(&mut app, IpcRequest::CancelAutoTune);
    assert_eq!(status.autotune.phase, BenchmarkPhase::Cancelled);
    assert_eq!(status.active_profile_id, initial_id);
    assert_eq!(app.backend_mut().read_current_limits().unwrap(), limits);
    assert_eq!(app.power_mut().read_state().unwrap(), power);
}

#[test]
fn mock_autotune_cancel_restores_windows_policy_after_it_was_written() {
    let mut app = CoreApp::new(true, None).unwrap();
    let limits = app.backend_mut().read_current_limits().unwrap();
    let power = app.power_mut().read_state().unwrap();
    start_tuning(&mut app);
    let now = Instant::now();
    for step in 0..100 {
        app.tick_autotune(now + Duration::from_millis(step * 10));
        if app.power_mut().read_state().unwrap().ac_epp_percent != power.ac_epp_percent {
            break;
        }
    }
    assert_ne!(
        app.power_mut().read_state().unwrap().ac_epp_percent,
        power.ac_epp_percent
    );
    let status = request(&mut app, IpcRequest::CancelAutoTune);
    assert_eq!(status.autotune.phase, BenchmarkPhase::Cancelled);
    assert_eq!(app.backend_mut().read_current_limits().unwrap(), limits);
    assert_eq!(app.power_mut().read_state().unwrap(), power);
}
