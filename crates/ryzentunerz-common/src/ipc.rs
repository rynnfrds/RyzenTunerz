use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::types::{
    AdaptiveConfig, Adlx3DSettings, AdvancedProcessorPowerRequest, AppRule, AutoTuneConfig,
    BackgroundEfficiencyConfig, BenchmarkConfig, CoreStatusSnapshot, HotkeyConfig, OsdConfig,
    PowerAutomationConfig, ProcessorBoostMode, Profile, RunningAppInfo, TelemetrySnapshot,
    ThemeMode, TuningParams, WatchdogConfig, WindowsPowerConfig, WindowsPowerMode,
};

/// Named pipe endpoint for `ryzentunerz-core` <-> `ryzentunerz-ui` local communication.
pub const PIPE_NAME: &str = r"\\.\pipe\RyzenTunerzIpc";
/// Isolated named pipe endpoint used when `ryzentunerz.exe` runs with `--mock`.
pub const MOCK_PIPE_NAME: &str = r"\\.\pipe\RyzenTunerzIpcMock";
/// Maximum serialized JSON-line IPC frame size enforced by both core and UI.
pub const MAX_IPC_FRAME_BYTES: usize = 2 * 1024 * 1024;

/// Returns the Win32 Local named event used to signal a clean daemon shutdown for `pipe_name`.
pub fn shutdown_event_name(pipe_name: &str) -> String {
    let suffix: String = pipe_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("Local\\RyzenTunerzShutdown_{suffix}")
}

#[derive(Debug, Error)]
pub enum IpcCodecError {
    #[error("IPC JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Encodes an IPC message into a newline-delimited JSON line.
pub fn encode_json_line<T: Serialize>(msg: &T) -> Result<String, IpcCodecError> {
    let mut line = serde_json::to_string(msg)?;
    line.push('\n');
    Ok(line)
}

/// Decodes a newline-delimited JSON IPC message.
pub fn decode_json_line<T: for<'de> Deserialize<'de>>(line: &str) -> Result<T, IpcCodecError> {
    Ok(serde_json::from_str(line.trim())?)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum IpcRequest {
    GetStatus {
        include_telemetry: bool,
    },
    SetTelemetrySubscription {
        active: bool,
    },
    ApplyProfile {
        profile_id: String,
    },
    UpsertProfile {
        profile: Profile,
    },
    DeleteProfile {
        profile_id: String,
    },
    DuplicateProfile {
        source_id: String,
        new_name: String,
    },
    ImportProfileToml {
        toml_content: String,
    },
    ExportProfileToml {
        profile_id: String,
    },
    ApplyAdHocTuning {
        tuning: TuningParams,
        windows_power: WindowsPowerConfig,
    },
    SetWindowsPowerMode {
        mode: WindowsPowerMode,
    },
    SetWindowsPowerPlan {
        guid: String,
    },
    SetProcessorPowerSettings {
        ac: bool,
        boost_mode: Option<ProcessorBoostMode>,
        min_state: Option<u8>,
        max_state: Option<u8>,
        #[serde(default)]
        max_freq_mhz: Option<u32>,
        #[serde(default)]
        min_parked_cores_pct: Option<u8>,
    },
    SetAdvancedProcessorPower {
        ac: bool,
        settings: AdvancedProcessorPowerRequest,
    },
    SetBackgroundEfficiencyConfig {
        config: BackgroundEfficiencyConfig,
    },
    RunMemoryBenchmark,
    SetAdlx3DSettings {
        settings: Adlx3DSettings,
    },
    StartBenchmark {
        config: BenchmarkConfig,
    },
    CancelBenchmark,
    DeleteBenchmark {
        id: String,
    },
    SetBenchmarkBaseline {
        id: String,
    },
    StartAutoTune {
        config: AutoTuneConfig,
    },
    CancelAutoTune,
    ApplyAutoTuneBest {
        #[serde(default)]
        save_profile_name: Option<String>,
    },
    RollbackAutoTune,
    SetAdaptiveConfig {
        config: AdaptiveConfig,
    },
    UpsertAppRule {
        rule: AppRule,
    },
    DeleteAppRule {
        rule_id: String,
    },
    GrantConsent {
        curve_optimizer: Option<bool>,
        igpu_clock: Option<bool>,
    },
    RestoreOemSettings,
    RecaptureOemSnapshot,
    UpdateSettings {
        theme: ThemeMode,
        start_with_windows: bool,
        reapply_on_resume: bool,
        apply_profile_on_startup: bool,
        ryzenadj_dll_path: Option<String>,
        ryzenadj_cli_path: Option<String>,
        #[serde(default)]
        presentmon_path: Option<String>,
    },
    SetOsdConfig {
        config: OsdConfig,
    },
    ToggleOsd,
    SetPowerAutomation {
        config: PowerAutomationConfig,
    },
    SetHotkeyConfig {
        config: HotkeyConfig,
    },
    SetWatchdogConfig {
        config: WatchdogConfig,
    },
    ListRunningApps,
    ExportFullConfigToml,
    ImportFullConfigToml {
        toml_content: String,
    },
    Shutdown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
// Keep the existing public response shape and avoid a heap allocation for each sample.
#[allow(clippy::large_enum_variant)]
pub enum IpcResponse {
    Status(Box<CoreStatusSnapshot>),
    Telemetry(TelemetrySnapshot),
    ExportedToml {
        profile_name: String,
        toml_content: String,
    },
    RunningApps {
        apps: Vec<RunningAppInfo>,
    },
    ExportedConfigToml {
        toml_content: String,
    },
    Shutdown,
    Ok {
        message: String,
    },
    Error {
        code: String,
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shutdown_event_name_is_sanitized() {
        assert_eq!(
            shutdown_event_name(PIPE_NAME),
            "Local\\RyzenTunerzShutdown_____pipe_RyzenTunerzIpc"
        );
        assert_eq!(
            shutdown_event_name(MOCK_PIPE_NAME),
            "Local\\RyzenTunerzShutdown_____pipe_RyzenTunerzIpcMock"
        );
    }

    #[test]
    fn new_ipc_variants_round_trip() {
        let requests = [
            IpcRequest::SetAdvancedProcessorPower {
                ac: false,
                settings: AdvancedProcessorPowerRequest {
                    epp_percent: Some(45),
                    ..Default::default()
                },
            },
            IpcRequest::SetBackgroundEfficiencyConfig {
                config: BackgroundEfficiencyConfig::default(),
            },
            IpcRequest::RunMemoryBenchmark,
            IpcRequest::SetAdlx3DSettings {
                settings: Adlx3DSettings::default(),
            },
            IpcRequest::StartBenchmark {
                config: BenchmarkConfig::default(),
            },
            IpcRequest::CancelBenchmark,
            IpcRequest::DeleteBenchmark {
                id: "sample".into(),
            },
            IpcRequest::SetBenchmarkBaseline {
                id: "sample".into(),
            },
            IpcRequest::StartAutoTune {
                config: AutoTuneConfig::default(),
            },
            IpcRequest::CancelAutoTune,
            IpcRequest::ApplyAutoTuneBest {
                save_profile_name: Some("New profile".into()),
            },
            IpcRequest::RollbackAutoTune,
            IpcRequest::SetOsdConfig {
                config: OsdConfig::default(),
            },
            IpcRequest::ToggleOsd,
            IpcRequest::SetPowerAutomation {
                config: PowerAutomationConfig::default(),
            },
            IpcRequest::SetHotkeyConfig {
                config: HotkeyConfig::default(),
            },
            IpcRequest::SetWatchdogConfig {
                config: WatchdogConfig::default(),
            },
            IpcRequest::ListRunningApps,
            IpcRequest::ExportFullConfigToml,
            IpcRequest::ImportFullConfigToml {
                toml_content: "schema_version = 1".into(),
            },
            IpcRequest::SetProcessorPowerSettings {
                ac: true,
                boost_mode: Some(ProcessorBoostMode::EfficientAggressive),
                min_state: Some(5),
                max_state: Some(100),
                max_freq_mhz: Some(4_200),
                min_parked_cores_pct: Some(100),
            },
        ];
        for req in requests {
            let encoded = encode_json_line(&req).unwrap();
            let decoded: IpcRequest = decode_json_line(&encoded).unwrap();
            assert_eq!(decoded, req);
        }

        let legacy_proc: IpcRequest = decode_json_line(
            r#"{"cmd":"set_processor_power_settings","ac":false,"boost_mode":null,"min_state":5,"max_state":80}"#,
        )
        .unwrap();
        assert_eq!(
            legacy_proc,
            IpcRequest::SetProcessorPowerSettings {
                ac: false,
                boost_mode: None,
                min_state: Some(5),
                max_state: Some(80),
                max_freq_mhz: None,
                min_parked_cores_pct: None,
            }
        );

        let legacy_settings: IpcRequest = decode_json_line(
            r#"{"cmd":"update_settings","theme":"dark","start_with_windows":false,
                "reapply_on_resume":true,"apply_profile_on_startup":false}"#,
        )
        .unwrap();
        assert!(matches!(
            legacy_settings,
            IpcRequest::UpdateSettings {
                presentmon_path: None,
                ..
            }
        ));

        let responses = [
            IpcResponse::Status(Box::new(CoreStatusSnapshot {
                benchmark: crate::BenchmarkSessionState {
                    phase: crate::BenchmarkPhase::Running,
                    ..Default::default()
                },
                ..Default::default()
            })),
            IpcResponse::Telemetry(TelemetrySnapshot {
                per_core_util_percent: vec![5., 25.],
                igpu_util_percent: Some(15.),
                gpu_telemetry_source: crate::GpuTelemetrySource::Pdh,
                battery_rate_mw: Some(-12_500),
                ..Default::default()
            }),
            IpcResponse::RunningApps {
                apps: vec![RunningAppInfo {
                    pid: 4242,
                    exe_name: "game.exe".into(),
                    full_path: r"C:\Games\game.exe".into(),
                    window_title: "Game".into(),
                }],
            },
            IpcResponse::ExportedConfigToml {
                toml_content: "schema_version = 1".into(),
            },
            IpcResponse::Shutdown,
        ];
        for resp in responses {
            let encoded = encode_json_line(&resp).unwrap();
            let decoded: IpcResponse = decode_json_line(&encoded).unwrap();
            assert_eq!(decoded, resp);
        }
    }
}
