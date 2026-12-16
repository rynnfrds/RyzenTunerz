use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::types::{
    AdaptiveConfig, AppRule, CoreStatusSnapshot, ProcessorBoostMode, Profile, TelemetrySnapshot,
    ThemeMode, TuningParams, WindowsPowerConfig, WindowsPowerMode,
};

/// Named pipe endpoint for `ryzentunerz-core` <-> `ryzentunerz-ui` local communication.
pub const PIPE_NAME: &str = r"\\.\pipe\RyzenTunerzIpc";
/// Isolated named pipe endpoint used when `ryzentunerz.exe` runs with `--mock`.
pub const MOCK_PIPE_NAME: &str = r"\\.\pipe\RyzenTunerzIpcMock";
/// Maximum serialized JSON-line IPC frame size enforced by both core and UI.
pub const MAX_IPC_FRAME_BYTES: usize = 2 * 1024 * 1024;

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
    },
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
    },
    Shutdown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcResponse {
    Status(Box<CoreStatusSnapshot>),
    Telemetry(TelemetrySnapshot),
    ExportedToml {
        profile_name: String,
        toml_content: String,
    },
    Ok {
        message: String,
    },
    Error {
        code: String,
        message: String,
    },
}
