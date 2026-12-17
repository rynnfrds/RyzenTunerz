use ryzentunerz_common::{
    BackendKind, BackendStatus, HardwareInfo, RyzenFamily, SecurityStatus, TelemetrySnapshot,
    TuningParams,
};
use thiserror::Error;

mod cli;
mod mock;
mod native;
pub use cli::RyzenAdjCliBackend;
pub use mock::MockHardwareBackend;
pub use native::LibRyzenAdjBackend;

#[derive(Debug, Error)]
pub enum BackendError {
    #[error("SMU backend not initialized")]
    NotInitialized,
    #[error("unsupported CPU family")]
    FamUnsupported,
    #[error("SMU request timed out")]
    SmuTimeout,
    #[error("command unsupported by SMU")]
    SmuUnsupported,
    #[error("command rejected by SMU")]
    SmuRejected,
    #[error("PM table memory access failed")]
    MemoryAccess,
    #[error("RyzenAdj returned error {0}")]
    UnexpectedCode(i32),
    #[error("RyzenAdj library: {0}")]
    Library(#[from] libloading::Error),
    #[error("RyzenAdj I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("RyzenAdj CLI: {0}")]
    Cli(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TuningParamCommand {
    StapmLimitMw(u32),
    FastLimitMw(u32),
    SlowLimitMw(u32),
    TctlTempC(u32),
    StapmTimeS(u32),
    SlowTimeS(u32),
    VrmCurrentMa(u32),
    VrmMaxCurrentMa(u32),
    VrmSocCurrentMa(u32),
    VrmSocMaxCurrentMa(u32),
    ApuSkinTempC(u32),
    DgpuSkinTempC(u32),
    MinGfxClkMhz(u32),
    MaxGfxClkMhz(u32),
    MinFclkMhz(u32),
    MaxFclkMhz(u32),
    GfxClkMhz(u32),
    CoAllCoreEncoded(u32),
    PowerSaving,
    MaxPerformance,
}

#[derive(Debug, Clone, Default)]
pub struct BackendTelemetryReadout {
    pub telemetry: TelemetrySnapshot,
    pub limits: TuningParams,
}

// PM table clocks below 10 are GHz. CLI builds can also print MHz.
fn clock_to_mhz(value: f32) -> f32 {
    if value < 10.0 { value * 1000.0 } else { value }
}

fn rounded_limit(value: Option<f32>, scale: f32) -> Option<u32> {
    value
        .filter(|v| v.is_finite() && *v >= 0.)
        .map(|v| (v * scale).round())
        .filter(|v| *v < u32::MAX as f32)
        .map(|v| v as u32)
}

impl BackendTelemetryReadout {
    // Only PM limit fields are suitable for verification. Instantaneous GFX clock
    // and CCLK setpoint cannot verify a forced frequency or a power hint.
    fn populate_limits(
        &mut self,
        tctl: Option<f32>,
        stapm_time: Option<f32>,
        slow_time: Option<f32>,
    ) {
        let positive = |value, scale| rounded_limit(value, scale).filter(|v| *v > 0);
        self.limits.stapm_limit_mw = positive(self.telemetry.stapm_limit_w, 1000.);
        self.limits.fast_limit_mw = positive(self.telemetry.fast_limit_w, 1000.);
        self.limits.slow_limit_mw = positive(self.telemetry.slow_limit_w, 1000.);
        self.limits.tctl_temp_c = positive(tctl, 1.);
        self.limits.stapm_time_s = positive(stapm_time, 1.);
        self.limits.slow_time_s = positive(slow_time, 1.);
    }
}

pub trait HardwareBackend: Send + Sync {
    fn kind(&self) -> BackendKind;
    fn status(&self) -> BackendStatus;
    fn family(&self) -> RyzenFamily;
    fn bios_if_ver(&self) -> Option<i32>;
    fn refresh_table(&mut self) -> Result<(), BackendError>;
    fn read_pm_telemetry(&self) -> Result<BackendTelemetryReadout, BackendError>;
    fn read_current_limits(&self) -> Result<TuningParams, BackendError> {
        Ok(self.read_pm_telemetry()?.limits)
    }
    fn apply_param(&mut self, cmd: TuningParamCommand) -> Result<(), BackendError>;
}

#[derive(Default)]
pub struct PowerOnlyBackend {
    family: RyzenFamily,
    reason: String,
}

impl PowerOnlyBackend {
    pub fn new(family: RyzenFamily, reason: impl Into<String>) -> Self {
        Self {
            family,
            reason: reason.into(),
        }
    }
}

impl HardwareBackend for PowerOnlyBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::PowerOnly
    }
    fn status(&self) -> BackendStatus {
        BackendStatus {
            kind: self.kind(),
            degraded_reason: Some(self.reason.clone()),
            ..Default::default()
        }
    }
    fn family(&self) -> RyzenFamily {
        self.family
    }
    fn bios_if_ver(&self) -> Option<i32> {
        None
    }
    fn refresh_table(&mut self) -> Result<(), BackendError> {
        Err(BackendError::NotInitialized)
    }
    fn read_pm_telemetry(&self) -> Result<BackendTelemetryReadout, BackendError> {
        Err(BackendError::NotInitialized)
    }
    fn apply_param(&mut self, _: TuningParamCommand) -> Result<(), BackendError> {
        Err(BackendError::NotInitialized)
    }
}

pub fn create_backend(
    mock: bool,
    info: &HardwareInfo,
    security: &SecurityStatus,
) -> Box<dyn HardwareBackend> {
    if mock {
        return Box::new(MockHardwareBackend::default());
    }
    if !info.family.is_ryzen_mobile_supported() {
        return Box::new(PowerOnlyBackend::new(
            info.family,
            "CPU unsupported by RyzenAdj",
        ));
    }
    let mut reasons = Vec::new();
    if let Some(path) = &security.ryzenadj_dll_found {
        match LibRyzenAdjBackend::new(path, info.physical_cores) {
            Ok(lib) if lib.family() == info.family => return Box::new(lib),
            Ok(_) => reasons.push("DLL family disagrees with CPUID".into()),
            Err(e) => reasons.push(format!("DLL: {e}")),
        }
    }
    if let Some(path) = &security.ryzenadj_cli_found {
        match RyzenAdjCliBackend::new(path, info.family) {
            Ok(cli) => return Box::new(cli),
            Err(e) => reasons.push(format!("CLI: {e}")),
        }
    }
    if reasons.is_empty() {
        reasons.push("RyzenAdj DLL and CLI not found".into());
    }
    Box::new(PowerOnlyBackend::new(info.family, reasons.join(". ")))
}
