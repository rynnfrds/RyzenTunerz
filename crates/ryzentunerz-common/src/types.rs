use serde::{Deserialize, Serialize};

/// Shared hardware safety tuning bounds used across UI validation, adaptive config, and core safety checks.
pub const MIN_POWER_LIMIT_MW: u32 = 8_000;
pub const MIN_TCTL_TEMP_C: u32 = 50;
pub const MAX_TCTL_TEMP_C: u32 = 100;
pub const MIN_TIME_CONSTANT_S: u32 = 1;
pub const MAX_TIME_CONSTANT_S: u32 = 900;
pub const MIN_IGPU_CLOCK_MHZ: u32 = 200;
pub const MAX_IGPU_CLOCK_MHZ: u32 = 3_000;
pub const MIN_CO_ALL_CORE: i32 = -30;
pub const MAX_CO_ALL_CORE: i32 = 0;
pub const MIN_VRM_CURRENT_MA: u32 = 5_000;
pub const MAX_VRM_CURRENT_MA: u32 = 200_000;
pub const MIN_SKIN_TEMP_C: u32 = 30;
pub const MAX_SKIN_TEMP_C: u32 = 95;
pub const MIN_GFXCLK_MHZ: u32 = MIN_IGPU_CLOCK_MHZ;
pub const MAX_GFXCLK_MHZ: u32 = MAX_IGPU_CLOCK_MHZ;
pub const MIN_FCLK_MHZ: u32 = 400;
pub const MAX_FCLK_MHZ: u32 = 3_000;
/// Non-zero `PROCFREQMAX` cap bounds in MHz (`0` disables the frequency cap).
pub const MIN_CPU_MAX_FREQ_MHZ: u32 = 800;
pub const MAX_CPU_MAX_FREQ_MHZ: u32 = 6_000;
/// `CPMINCORES` percentage of logical cores kept unparked (`100` disables core parking).
pub const MIN_CORE_PARKING_PCT: u8 = 0;
pub const MAX_CORE_PARKING_PCT: u8 = 100;

/// Supported AMD Ryzen Mobile processor families matching FlyGoat RyzenAdj `enum ryzen_family`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RyzenFamily {
    Raven,
    Picasso,
    Dali,
    Renoir,
    Lucienne,
    VanGogh,
    Cezanne,
    Rembrandt,
    Mendocino,
    Phoenix,
    HawkPoint,
    DragonRange,
    KrackanPoint,
    StrixPoint,
    StrixHalo,
    FireRange,
    #[default]
    Unsupported,
    NonAmd,
}

impl RyzenFamily {
    /// Converts a raw `ryzenadj.h` `enum ryzen_family` integer into `RyzenFamily`.
    pub fn from_ryzenadj_id(id: i32) -> Self {
        match id {
            0 => Self::Raven,
            1 => Self::Picasso,
            2 => Self::Renoir,
            3 => Self::Cezanne,
            4 => Self::Dali,
            5 => Self::Lucienne,
            6 => Self::VanGogh,
            7 => Self::Rembrandt,
            8 => Self::Mendocino,
            9 => Self::Phoenix,
            10 => Self::HawkPoint,
            11 => Self::DragonRange,
            12 => Self::KrackanPoint,
            13 => Self::StrixPoint,
            14 => Self::StrixHalo,
            15 => Self::FireRange,
            _ => Self::Unsupported,
        }
    }

    /// Returns the corresponding `ryzenadj.h` enum value if supported by RyzenAdj.
    pub fn to_ryzenadj_id(self) -> Option<i32> {
        match self {
            Self::Raven => Some(0),
            Self::Picasso => Some(1),
            Self::Renoir => Some(2),
            Self::Cezanne => Some(3),
            Self::Dali => Some(4),
            Self::Lucienne => Some(5),
            Self::VanGogh => Some(6),
            Self::Rembrandt => Some(7),
            Self::Mendocino => Some(8),
            Self::Phoenix => Some(9),
            Self::HawkPoint => Some(10),
            Self::DragonRange => Some(11),
            Self::KrackanPoint => Some(12),
            Self::StrixPoint => Some(13),
            Self::StrixHalo => Some(14),
            Self::FireRange => Some(15),
            Self::Unsupported | Self::NonAmd => None,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Raven => "Raven Ridge (Zen / Ryzen 2000 Mobile)",
            Self::Picasso => "Picasso (Zen+ / Ryzen 3000 Mobile)",
            Self::Dali => "Dali (Zen / Athlon Mobile)",
            Self::Renoir => "Renoir (Zen 2 / Ryzen 4000 Mobile)",
            Self::Lucienne => "Lucienne (Zen 2 / Ryzen 5000U)",
            Self::VanGogh => "Van Gogh (Zen 2 Custom APU)",
            Self::Cezanne => "Cezanne / Barcelo (Zen 3 / Ryzen 5000)",
            Self::Rembrandt => "Rembrandt (Zen 3+ / Ryzen 6000 Mobile)",
            Self::Mendocino => "Mendocino (Zen 2 / Ryzen 7020)",
            Self::Phoenix => "Phoenix (Zen 4 / Ryzen 7040)",
            Self::HawkPoint => "Hawk Point (Zen 4 / Ryzen 8040)",
            Self::DragonRange => "Dragon Range (Zen 4 / Ryzen 7045HX)",
            Self::KrackanPoint => "Krackan Point (Zen 5 / Ryzen AI 300)",
            Self::StrixPoint => "Strix Point (Zen 5 / Ryzen AI 300)",
            Self::StrixHalo => "Strix Halo (Zen 5 / Ryzen AI Max)",
            Self::FireRange => "Fire Range (Zen 5 / Ryzen 9000HX)",
            Self::Unsupported => "Unsupported AMD Family",
            Self::NonAmd => "Non-AMD Processor",
        }
    }

    pub fn is_ryzen_mobile_supported(self) -> bool {
        !matches!(self, Self::Unsupported | Self::NonAmd)
    }

    /// Conservative baseline TDP (mW) used ONLY as an initial fallback when hardware OEM PM table
    /// values cannot be read.
    pub fn conservative_baseline_mw(self, brand_name: &str) -> u32 {
        let upper = brand_name.to_ascii_uppercase();
        if upper.contains("HX") && matches!(self, Self::DragonRange | Self::FireRange) {
            return 55_000;
        }
        if upper.contains("HS") || upper.contains('H') {
            return match self {
                Self::Rembrandt | Self::Phoenix | Self::HawkPoint | Self::Cezanne => 45_000,
                Self::StrixHalo => 55_000,
                Self::StrixPoint | Self::KrackanPoint => 45_000,
                _ => 35_000,
            };
        }
        if upper.contains('U') || upper.contains('E') {
            return match self {
                Self::Mendocino | Self::VanGogh => 15_000,
                _ => 18_000,
            };
        }
        match self {
            Self::VanGogh | Self::Mendocino => 15_000,
            Self::Raven | Self::Picasso | Self::Dali => 15_000,
            Self::Renoir | Self::Lucienne | Self::Cezanne => 25_000,
            Self::Rembrandt | Self::Phoenix | Self::HawkPoint => 35_000,
            Self::DragonRange | Self::FireRange | Self::StrixHalo => 55_000,
            Self::KrackanPoint | Self::StrixPoint => 28_000,
            Self::Unsupported | Self::NonAmd => 25_000,
        }
    }

    /// Hard upper safety ceiling for sustained STAPM limit (mW).
    pub fn max_safe_stapm_mw(self) -> u32 {
        match self {
            Self::DragonRange | Self::FireRange | Self::StrixHalo => 120_000,
            // Ryzen 5 6600H reference: 45 W base TDP, 54 W configurable TDP up, 35 W down.
            Self::Rembrandt => 54_000,
            Self::Phoenix | Self::HawkPoint | Self::Cezanne => 75_000,
            Self::Renoir | Self::Lucienne | Self::StrixPoint | Self::KrackanPoint => 65_000,
            Self::VanGogh | Self::Mendocino => 35_000,
            Self::Raven | Self::Picasso | Self::Dali => 45_000,
            Self::Unsupported | Self::NonAmd => 45_000,
        }
    }

    /// Maximum Tctl thermal ceiling (degrees Celsius) from the processor thermal spec.
    pub fn max_safe_tctl_temp_c(self) -> u32 {
        match self {
            // Ryzen 5 6600H: Tjmax 95 C.
            Self::Rembrandt => 95,
            _ => MAX_TCTL_TEMP_C,
        }
    }

    /// Hard upper safety ceiling for Fast/Slow PPT limit (mW).
    pub fn max_safe_ppt_mw(self) -> u32 {
        match self {
            Self::DragonRange | Self::FireRange | Self::StrixHalo => 140_000,
            Self::Rembrandt | Self::Phoenix | Self::HawkPoint | Self::Cezanne => 90_000,
            Self::Renoir | Self::Lucienne | Self::StrixPoint | Self::KrackanPoint => 80_000,
            Self::VanGogh | Self::Mendocino => 45_000,
            Self::Raven | Self::Picasso | Self::Dali => 54_000,
            Self::Unsupported | Self::NonAmd => 54_000,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GpuVendor {
    Amd,
    Nvidia,
    Intel,
    Virtual,
    #[default]
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuAdapterInfo {
    pub name: String,
    pub vendor: GpuVendor,
    pub is_discrete: bool,
    pub driver_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardwareInfo {
    pub vendor: String,
    pub brand_name: String,
    pub family: RyzenFamily,
    pub raw_family: u32,
    pub raw_model: u32,
    pub stepping: u32,
    pub logical_cores: u32,
    pub physical_cores: u32,
    pub is_amd: bool,
    pub bios_if_ver: Option<i32>,
    pub gpus: Vec<GpuAdapterInfo>,
    pub has_dgpu: bool,
    #[serde(default)]
    pub topology: Option<CpuTopologyInfo>,
    #[serde(default)]
    pub gpu_pci_device_ids: Vec<String>,
}

impl Default for HardwareInfo {
    fn default() -> Self {
        Self {
            vendor: "Unknown".to_string(),
            brand_name: "Unknown Processor".to_string(),
            family: RyzenFamily::Unsupported,
            raw_family: 0,
            raw_model: 0,
            stepping: 0,
            logical_cores: 1,
            physical_cores: 1,
            is_amd: false,
            bios_if_ver: None,
            gpus: Vec::new(),
            has_dgpu: false,
            topology: None,
            gpu_pci_device_ids: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Capabilities {
    pub stapm_limit: bool,
    pub fast_limit: bool,
    pub slow_limit: bool,
    pub tctl_temp: bool,
    pub stapm_time: bool,
    pub slow_time: bool,
    pub cpu_boost_mode: bool,
    pub igpu_clock: bool,
    pub vrm_current_limits: bool,
    pub skin_temp_limits: bool,
    pub igpu_clock_range: bool,
    pub fclk_clock_range: bool,
    pub curve_optimizer_all_core: bool,
    pub curve_optimizer_per_core: bool,
    pub pm_table_telemetry: bool,
    pub power_saving_hint: bool,
    pub max_performance_hint: bool,
    pub windows_power_plan: bool,
    pub windows_power_mode: bool,
    pub notes: Vec<String>,
    #[serde(default)]
    pub epp: bool,
    #[serde(default)]
    pub perf_scaling_policies: bool,
    #[serde(default)]
    pub core_parking_policies: bool,
    #[serde(default)]
    pub adlx_available: bool,
    #[serde(default)]
    pub adlx_telemetry: bool,
    #[serde(default)]
    pub adlx_3d_settings: bool,
    #[serde(default)]
    pub adlx_gpu_tuning: bool,
    #[serde(default)]
    pub presentmon_available: bool,
    #[serde(default)]
    pub etw_capture_available: bool,
    #[serde(default)]
    pub fan_telemetry: bool,
    #[serde(default)]
    pub fan_control: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SecurityStatus {
    pub is_elevated: bool,
    /// Windows Win32_DeviceGuard VirtualizationBasedSecurityStatus (0=Off, 1=Enabled not running, 2=Running, u32::MAX=Unknown).
    pub vbs_status: u32,
    pub hvci_enabled: bool,
    pub pawnio_installed: bool,
    pub pawnio_service_running: bool,
    pub pawnio_lib_path: Option<String>,
    pub ryzenadj_dll_found: Option<String>,
    pub ryzenadj_cli_found: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BackendKind {
    Mock,
    LibRyzenAdj,
    RyzenAdjCli,
    #[default]
    PowerOnly,
}

impl BackendKind {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Mock => "Mock Hardware Backend",
            Self::LibRyzenAdj => "libryzenadj.dll (Native FFI)",
            Self::RyzenAdjCli => "ryzenadj.exe (CLI Backend)",
            Self::PowerOnly => "Windows Power Only (No SMU Backend)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct BackendStatus {
    pub kind: BackendKind,
    pub available: bool,
    pub pm_table_ready: bool,
    pub table_version: Option<u32>,
    pub last_error: Option<String>,
    pub degraded_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowsPowerPlanInfo {
    pub guid: String,
    pub name: String,
    pub is_active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WindowsPowerMode {
    BestPowerEfficiency,
    #[default]
    Balanced,
    BestPerformance,
}

impl WindowsPowerMode {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::BestPowerEfficiency => "Best Power Efficiency",
            Self::Balanced => "Balanced",
            Self::BestPerformance => "Best Performance",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProcessorBoostMode {
    Disabled,
    Enabled,
    Aggressive,
    EfficientEnabled,
    #[default]
    EfficientAggressive,
    AggressiveAtGuaranteed,
    EfficientAggressiveAtGuaranteed,
}

impl ProcessorBoostMode {
    pub fn to_index(self) -> u32 {
        match self {
            Self::Disabled => 0,
            Self::Enabled => 1,
            Self::Aggressive => 2,
            Self::EfficientEnabled => 3,
            Self::EfficientAggressive => 4,
            Self::AggressiveAtGuaranteed => 5,
            Self::EfficientAggressiveAtGuaranteed => 6,
        }
    }

    pub fn from_index(idx: u32) -> Option<Self> {
        match idx {
            0 => Some(Self::Disabled),
            1 => Some(Self::Enabled),
            2 => Some(Self::Aggressive),
            3 => Some(Self::EfficientEnabled),
            4 => Some(Self::EfficientAggressive),
            5 => Some(Self::AggressiveAtGuaranteed),
            6 => Some(Self::EfficientAggressiveAtGuaranteed),
            _ => None,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Disabled => "Disabled",
            Self::Enabled => "Enabled",
            Self::Aggressive => "Aggressive",
            Self::EfficientEnabled => "Efficient Enabled",
            Self::EfficientAggressive => "Efficient Aggressive",
            Self::AggressiveAtGuaranteed => "Aggressive at Guaranteed",
            Self::EfficientAggressiveAtGuaranteed => "Efficient Aggressive at Guaranteed",
        }
    }

    pub fn all() -> &'static [Self] {
        &[
            Self::Disabled,
            Self::Enabled,
            Self::Aggressive,
            Self::EfficientEnabled,
            Self::EfficientAggressive,
            Self::AggressiveAtGuaranteed,
            Self::EfficientAggressiveAtGuaranteed,
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct WindowsPowerConfig {
    pub power_mode: Option<WindowsPowerMode>,
    pub power_plan_guid: Option<String>,
    pub boost_mode: Option<ProcessorBoostMode>,
    pub min_processor_state: Option<u8>,
    pub max_processor_state: Option<u8>,
    /// `PROCFREQMAX` cap on AC (`0` = unlimited, `800..=6000` MHz).
    pub max_freq_mhz: Option<u32>,
    /// `CPMINCORES` percentage on AC (`0..=100`, `100` = core parking disabled).
    pub min_parked_cores_pct: Option<u8>,
    pub dc_boost_mode: Option<ProcessorBoostMode>,
    pub dc_min_processor_state: Option<u8>,
    pub dc_max_processor_state: Option<u8>,
    /// `PROCFREQMAX` cap on DC (`0` = unlimited, `800..=6000` MHz).
    pub dc_max_freq_mhz: Option<u32>,
    /// `CPMINCORES` percentage on DC (`0..=100`, `100` = core parking disabled).
    pub dc_min_parked_cores_pct: Option<u8>,
    #[serde(default)]
    pub epp_percent: Option<u8>,
    #[serde(default)]
    pub perf_inc_policy: Option<PerfScalingPolicy>,
    #[serde(default)]
    pub perf_dec_policy: Option<PerfScalingPolicy>,
    #[serde(default)]
    pub perf_inc_threshold_pct: Option<u8>,
    #[serde(default)]
    pub perf_dec_threshold_pct: Option<u8>,
    #[serde(default)]
    pub perf_inc_time: Option<u32>,
    #[serde(default)]
    pub perf_dec_time: Option<u32>,
    /// `CPMAXCORES` maximum percentage of logical cores Windows can keep unparked.
    #[serde(default)]
    pub max_parked_cores_pct: Option<u8>,
    #[serde(default)]
    pub core_parking_inc_policy: Option<CoreParkingPolicy>,
    #[serde(default)]
    pub core_parking_dec_policy: Option<CoreParkingPolicy>,
    #[serde(default)]
    pub dc_epp_percent: Option<u8>,
    #[serde(default)]
    pub dc_perf_inc_policy: Option<PerfScalingPolicy>,
    #[serde(default)]
    pub dc_perf_dec_policy: Option<PerfScalingPolicy>,
    #[serde(default)]
    pub dc_perf_inc_threshold_pct: Option<u8>,
    #[serde(default)]
    pub dc_perf_dec_threshold_pct: Option<u8>,
    #[serde(default)]
    pub dc_perf_inc_time: Option<u32>,
    #[serde(default)]
    pub dc_perf_dec_time: Option<u32>,
    #[serde(default)]
    pub dc_max_parked_cores_pct: Option<u8>,
    #[serde(default)]
    pub dc_core_parking_inc_policy: Option<CoreParkingPolicy>,
    #[serde(default)]
    pub dc_core_parking_dec_policy: Option<CoreParkingPolicy>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PowerState {
    pub active_plan_guid: String,
    pub active_plan_name: String,
    pub available_plans: Vec<WindowsPowerPlanInfo>,
    pub active_power_mode: WindowsPowerMode,
    pub overlay_supported_on_active_plan: bool,
    pub ac_online: bool,
    pub battery_percent: Option<u8>,
    pub energy_saver_active: bool,
    pub ac_boost_mode: Option<ProcessorBoostMode>,
    pub dc_boost_mode: Option<ProcessorBoostMode>,
    pub ac_min_state: Option<u8>,
    pub ac_max_state: Option<u8>,
    pub dc_min_state: Option<u8>,
    pub dc_max_state: Option<u8>,
    pub ac_max_freq_mhz: Option<u32>,
    pub dc_max_freq_mhz: Option<u32>,
    pub ac_min_parked_cores_pct: Option<u8>,
    pub dc_min_parked_cores_pct: Option<u8>,
    #[serde(default)]
    pub ac_epp_percent: Option<u8>,
    #[serde(default)]
    pub ac_perf_inc_policy: Option<PerfScalingPolicy>,
    #[serde(default)]
    pub ac_perf_dec_policy: Option<PerfScalingPolicy>,
    #[serde(default)]
    pub ac_perf_inc_threshold_pct: Option<u8>,
    #[serde(default)]
    pub ac_perf_dec_threshold_pct: Option<u8>,
    #[serde(default)]
    pub ac_perf_inc_time: Option<u32>,
    #[serde(default)]
    pub ac_perf_dec_time: Option<u32>,
    #[serde(default)]
    pub ac_max_parked_cores_pct: Option<u8>,
    #[serde(default)]
    pub ac_core_parking_inc_policy: Option<CoreParkingPolicy>,
    #[serde(default)]
    pub ac_core_parking_dec_policy: Option<CoreParkingPolicy>,
    #[serde(default)]
    pub dc_epp_percent: Option<u8>,
    #[serde(default)]
    pub dc_perf_inc_policy: Option<PerfScalingPolicy>,
    #[serde(default)]
    pub dc_perf_dec_policy: Option<PerfScalingPolicy>,
    #[serde(default)]
    pub dc_perf_inc_threshold_pct: Option<u8>,
    #[serde(default)]
    pub dc_perf_dec_threshold_pct: Option<u8>,
    #[serde(default)]
    pub dc_perf_inc_time: Option<u32>,
    #[serde(default)]
    pub dc_perf_dec_time: Option<u32>,
    #[serde(default)]
    pub dc_max_parked_cores_pct: Option<u8>,
    #[serde(default)]
    pub dc_core_parking_inc_policy: Option<CoreParkingPolicy>,
    #[serde(default)]
    pub dc_core_parking_dec_policy: Option<CoreParkingPolicy>,
    #[serde(default)]
    pub windows_capabilities: WindowsPowerCapabilities,
    /// Positive while charging, negative while discharging.
    #[serde(default)]
    pub battery_rate_mw: Option<i32>,
}

impl Default for PowerState {
    fn default() -> Self {
        Self {
            active_plan_guid: "381b4222-f694-41f0-9685-ff5bb260df2e".to_string(),
            active_plan_name: "Balanced".to_string(),
            available_plans: Vec::new(),
            active_power_mode: WindowsPowerMode::Balanced,
            overlay_supported_on_active_plan: true,
            ac_online: true,
            battery_percent: None,
            energy_saver_active: false,
            ac_boost_mode: None,
            dc_boost_mode: None,
            ac_min_state: None,
            ac_max_state: None,
            dc_min_state: None,
            dc_max_state: None,
            ac_max_freq_mhz: None,
            dc_max_freq_mhz: None,
            ac_min_parked_cores_pct: None,
            dc_min_parked_cores_pct: None,
            ac_epp_percent: None,
            ac_perf_inc_policy: None,
            ac_perf_dec_policy: None,
            ac_perf_inc_threshold_pct: None,
            ac_perf_dec_threshold_pct: None,
            ac_perf_inc_time: None,
            ac_perf_dec_time: None,
            ac_max_parked_cores_pct: None,
            ac_core_parking_inc_policy: None,
            ac_core_parking_dec_policy: None,
            dc_epp_percent: None,
            dc_perf_inc_policy: None,
            dc_perf_dec_policy: None,
            dc_perf_inc_threshold_pct: None,
            dc_perf_dec_threshold_pct: None,
            dc_perf_inc_time: None,
            dc_perf_dec_time: None,
            dc_max_parked_cores_pct: None,
            dc_core_parking_inc_policy: None,
            dc_core_parking_dec_policy: None,
            windows_capabilities: Default::default(),
            battery_rate_mw: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CpuPowerHint {
    PowerSaving,
    MaxPerformance,
}

impl CpuPowerHint {
    /// Human-friendly label shown in tuning selectors and reports.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::PowerSaving => "Power Saving",
            Self::MaxPerformance => "Max Performance",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TuningParams {
    pub stapm_limit_mw: Option<u32>,
    pub fast_limit_mw: Option<u32>,
    pub slow_limit_mw: Option<u32>,
    pub tctl_temp_c: Option<u32>,
    pub stapm_time_s: Option<u32>,
    pub slow_time_s: Option<u32>,
    pub igpu_clock_mhz: Option<u32>,
    pub co_all_core: Option<i32>,
    pub cpu_boost_hint: Option<CpuPowerHint>,
    pub vrm_current_ma: Option<u32>,
    pub vrmmax_current_ma: Option<u32>,
    pub vrmsoc_current_ma: Option<u32>,
    pub vrmsocmax_current_ma: Option<u32>,
    pub apu_skin_temp_c: Option<u32>,
    pub dgpu_skin_temp_c: Option<u32>,
    pub min_gfxclk_mhz: Option<u32>,
    pub max_gfxclk_mhz: Option<u32>,
    pub min_fclk_mhz: Option<u32>,
    pub max_fclk_mhz: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ApplyParamStatus {
    Applied,
    ClampedByFirmware,
    RejectedByFirmware,
    Unsupported,
    SkippedNoConsent,
    #[default]
    NotVerified,
    Pending,
    Failed,
}

impl ApplyParamStatus {
    pub fn display_label(self) -> &'static str {
        match self {
            Self::Applied => "Applied",
            Self::ClampedByFirmware => "Clamped by Firmware",
            Self::RejectedByFirmware => "Rejected by Firmware",
            Self::Unsupported => "Unsupported",
            Self::SkippedNoConsent => "Consent Required",
            Self::NotVerified => "Not Verified",
            Self::Pending => "Pending",
            Self::Failed => "Failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParamReadback {
    pub name: String,
    pub requested: Option<f64>,
    pub actual: Option<f64>,
    pub unit: String,
    pub status: ApplyParamStatus,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct RequestedVsActual {
    pub applied_at_unix_ms: u64,
    pub profile_id: String,
    pub entries: Vec<ParamReadback>,
    pub firmware_rejections: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OemSnapshotSource {
    HardwarePmTable,
    #[default]
    FamilyRatedFallback,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OemSnapshot {
    pub captured_at_unix_s: u64,
    pub cpu_brand: String,
    pub family: RyzenFamily,
    pub source: OemSnapshotSource,
    pub tuning: TuningParams,
    pub windows_power: WindowsPowerConfig,
    pub verified: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProfileKind {
    OemDefault,
    Eco,
    #[default]
    Balanced,
    Performance,
    Gaming,
    Custom,
}

impl ProfileKind {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::OemDefault => "OEM Default",
            Self::Eco => "Eco",
            Self::Balanced => "Balanced",
            Self::Performance => "Performance",
            Self::Gaming => "Gaming",
            Self::Custom => "Custom",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub kind: ProfileKind,
    pub description: String,
    pub tuning: TuningParams,
    pub windows_power: WindowsPowerConfig,
    pub is_builtin: bool,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            id: "balanced".to_string(),
            name: "Balanced".to_string(),
            kind: ProfileKind::Balanced,
            description: "Balanced power and thermal configuration.".to_string(),
            tuning: TuningParams::default(),
            windows_power: WindowsPowerConfig::default(),
            is_builtin: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AdaptiveConfig {
    pub enabled: bool,
    pub base_interval_ms: u64,
    pub idle_interval_ms: u64,
    pub cooldown_ms: u64,
    pub temp_high_c: f32,
    pub temp_recover_c: f32,
    pub cpu_high_percent: f32,
    pub cpu_low_percent: f32,
    pub dgpu_headroom_enabled: bool,
    pub dgpu_temp_threshold_c: f32,
    pub dgpu_util_threshold_percent: f32,
    pub dgpu_cpu_cap_ratio: f32,
    pub battery_eco_bias: bool,
    pub step_mw: u32,
    pub min_stapm_mw: u32,
    pub max_stapm_mw: u32,
    #[serde(default)]
    pub strategy: AdaptiveStrategy,
    #[serde(default)]
    pub igpu_balance_enabled: bool,
    #[serde(default)]
    pub allow_epp_adaptation: bool,
    #[serde(default)]
    pub allow_boost_adaptation: bool,
    #[serde(default = "default_observation_window_samples")]
    pub observation_window_samples: u32,
    #[serde(default = "default_ema_alpha")]
    pub ema_alpha: f32,
}

fn default_observation_window_samples() -> u32 {
    12
}

fn default_ema_alpha() -> f32 {
    0.25
}

impl Default for AdaptiveConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            base_interval_ms: 2_500,
            idle_interval_ms: 6_000,
            cooldown_ms: 10_000,
            temp_high_c: 82.0,
            temp_recover_c: 74.0,
            cpu_high_percent: 70.0,
            cpu_low_percent: 20.0,
            dgpu_headroom_enabled: true,
            dgpu_temp_threshold_c: 78.0,
            dgpu_util_threshold_percent: 65.0,
            dgpu_cpu_cap_ratio: 0.78,
            battery_eco_bias: true,
            step_mw: 2_500,
            min_stapm_mw: 15_000,
            max_stapm_mw: 54_000,
            strategy: Default::default(),
            igpu_balance_enabled: false,
            allow_epp_adaptation: false,
            allow_boost_adaptation: false,
            observation_window_samples: default_observation_window_samples(),
            ema_alpha: default_ema_alpha(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdaptiveDecisionEntry {
    pub timestamp_unix_ms: u64,
    pub action: String,
    pub reason: String,
    pub target_stapm_mw: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AdaptiveState {
    pub active: bool,
    pub current_interval_ms: u64,
    pub last_action: String,
    pub last_reason: String,
    pub last_adjustment_unix_ms: Option<u64>,
    pub recent_decisions: Vec<AdaptiveDecisionEntry>,
    #[serde(default)]
    pub workload: WorkloadClass,
    #[serde(default)]
    pub strategy: AdaptiveStrategy,
    #[serde(default)]
    pub confidence: f32,
    #[serde(default)]
    pub cooldown_remaining_ms: u64,
    #[serde(default)]
    pub current_adjustment: Option<String>,
    #[serde(default)]
    pub previous_adjustment: Option<String>,
    #[serde(default)]
    pub decision_reason: String,
    #[serde(default)]
    pub igpu_power_headroom_active: bool,
}

/// Windows scheduling priority boost applied only while a matching foreground app owns focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AppProcessPriority {
    #[default]
    Unchanged,
    AboveNormal,
    High,
}

impl AppProcessPriority {
    /// Human-friendly label shown in application rule selectors.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Unchanged => "Unchanged",
            Self::AboveNormal => "Above Normal",
            Self::High => "High",
        }
    }
}

/// Zero-injection per-app Windows boost options active only while the matched window is focused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AppBoostOptions {
    pub process_priority: AppProcessPriority,
    pub disable_core_parking: bool,
    pub high_precision_timer: bool,
    #[serde(default)]
    pub qos_mode: ProcessQosMode,
    #[serde(default)]
    pub affinity_policy: CpuAffinityPolicy,
    #[serde(default)]
    pub custom_affinity_mask: Option<u64>,
    #[serde(default)]
    pub use_cpu_sets: bool,
}

impl AppBoostOptions {
    /// Returns `true` when at least one temporary boost option is enabled.
    pub fn any_enabled(&self) -> bool {
        self.process_priority != AppProcessPriority::Unchanged
            || self.disable_core_parking
            || self.high_precision_timer
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppRule {
    pub id: String,
    pub name: String,
    pub exe_pattern: String,
    pub match_full_path: bool,
    pub profile_id: String,
    pub priority: i32,
    pub enabled: bool,
    pub boost: AppBoostOptions,
}

impl Default for AppRule {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            exe_pattern: String::new(),
            match_full_path: false,
            profile_id: "gaming".to_string(),
            priority: 10,
            enabled: true,
            boost: AppBoostOptions::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ActiveAppOverride {
    pub rule_id: String,
    pub rule_name: String,
    pub exe_name: String,
    pub profile_id: String,
    pub previous_profile_id: String,
    pub boost_applied: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TelemetrySource {
    PmTableAndWin32,
    #[default]
    Win32Only,
    Mock,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct TelemetrySnapshot {
    pub timestamp_unix_ms: u64,
    pub cpu_util_percent: f32,
    pub tctl_temp_c: Option<f32>,
    pub core_avg_clk_mhz: Option<f32>,
    pub core_max_clk_mhz: Option<f32>,
    pub stapm_limit_w: Option<f32>,
    pub stapm_value_w: Option<f32>,
    pub fast_limit_w: Option<f32>,
    pub fast_value_w: Option<f32>,
    pub slow_limit_w: Option<f32>,
    pub slow_value_w: Option<f32>,
    pub socket_power_w: Option<f32>,
    pub soc_power_w: Option<f32>,
    pub igpu_clk_mhz: Option<f32>,
    pub igpu_temp_c: Option<f32>,
    pub dgpu_util_percent: Option<f32>,
    pub dgpu_temp_c: Option<f32>,
    pub ac_online: bool,
    pub battery_percent: Option<u8>,
    pub source: TelemetrySource,
    #[serde(default)]
    pub per_core_util_percent: Vec<f32>,
    #[serde(default)]
    pub per_core_clk_mhz: Vec<f32>,
    #[serde(default)]
    pub igpu_util_percent: Option<f32>,
    #[serde(default)]
    pub igpu_power_w: Option<f32>,
    #[serde(default)]
    pub igpu_vram_used_mb: Option<f32>,
    #[serde(default)]
    pub gpu_busy_ms: Option<f32>,
    #[serde(default)]
    pub tdc_vdd_a: Option<f32>,
    #[serde(default)]
    pub tdc_vdd_limit_a: Option<f32>,
    #[serde(default)]
    pub edc_vdd_a: Option<f32>,
    #[serde(default)]
    pub edc_vdd_limit_a: Option<f32>,
    #[serde(default)]
    pub tdc_soc_a: Option<f32>,
    #[serde(default)]
    pub tdc_soc_limit_a: Option<f32>,
    #[serde(default)]
    pub edc_soc_a: Option<f32>,
    #[serde(default)]
    pub edc_soc_limit_a: Option<f32>,
    #[serde(default)]
    pub apu_skin_temp_c: Option<f32>,
    #[serde(default)]
    pub dgpu_skin_temp_c: Option<f32>,
    #[serde(default)]
    pub mem_clk_mhz: Option<f32>,
    #[serde(default)]
    pub fclk_mhz: Option<f32>,
    #[serde(default)]
    pub memory_used_mb: Option<u64>,
    #[serde(default)]
    pub memory_available_mb: Option<u64>,
    #[serde(default)]
    pub memory_pressure_percent: Option<f32>,
    /// Positive while charging, negative while discharging.
    #[serde(default)]
    pub battery_rate_mw: Option<i32>,
    #[serde(default)]
    pub fps: Option<f32>,
    #[serde(default)]
    pub frametime_ms: Option<f32>,
    #[serde(default)]
    pub low_1pct_fps: Option<f32>,
    #[serde(default)]
    pub gpu_telemetry_source: GpuTelemetrySource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OsdLayout {
    #[default]
    SingleLine,
    Stacked,
}

impl OsdLayout {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::SingleLine => "Single line",
            Self::Stacked => "Stacked",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OsdCorner {
    #[default]
    TopLeft,
    TopCenter,
    TopRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl OsdCorner {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::TopLeft => "Top left",
            Self::TopCenter => "Top center",
            Self::TopRight => "Top right",
            Self::BottomLeft => "Bottom left",
            Self::BottomCenter => "Bottom center",
            Self::BottomRight => "Bottom right",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OsdConfig {
    pub enabled: bool,
    pub layout: OsdLayout,
    pub corner: OsdCorner,
    pub font_size: u8,
    pub opacity_percent: u8,
    pub refresh_ms: u32,
    pub show_fps: bool,
    pub show_frametime: bool,
    pub show_cpu_temp: bool,
    pub show_power: bool,
    pub show_cpu_clock: bool,
    pub show_cpu_usage: bool,
    pub show_profile: bool,
    pub show_power_source: bool,
}

impl Default for OsdConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            layout: OsdLayout::SingleLine,
            corner: OsdCorner::TopLeft,
            font_size: 13,
            opacity_percent: 70,
            refresh_ms: 1000,
            show_fps: true,
            show_frametime: true,
            show_cpu_temp: true,
            show_power: true,
            show_cpu_clock: true,
            show_cpu_usage: true,
            show_profile: false,
            show_power_source: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct OsdMetrics {
    pub profile_name: String,
    pub cpu_temp_c: Option<f32>,
    pub power_w: Option<f32>,
    pub cpu_avg_mhz: Option<f32>,
    pub cpu_peak_mhz: Option<f32>,
    pub cpu_usage_percent: Option<f32>,
    pub ac_online: bool,
    pub battery_percent: Option<u8>,
    pub foreground_pid: Option<u32>,
    pub foreground_exe: Option<String>,
    pub fps: Option<f32>,
    pub frametime_ms: Option<f32>,
    pub low_1pct_fps: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct OsdStatus {
    pub active: bool,
    pub etw_fps_active: bool,
    pub etw_note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PowerAutomationConfig {
    pub auto_switch_enabled: bool,
    pub ac_profile_id: Option<String>,
    pub dc_profile_id: Option<String>,
    pub low_battery_enabled: bool,
    pub low_battery_threshold_percent: u8,
    pub low_battery_profile_id: Option<String>,
}

impl Default for PowerAutomationConfig {
    fn default() -> Self {
        Self {
            auto_switch_enabled: false,
            ac_profile_id: Some("performance".to_string()),
            dc_profile_id: Some("eco".to_string()),
            low_battery_enabled: false,
            low_battery_threshold_percent: 20,
            low_battery_profile_id: Some("eco".to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunningAppInfo {
    pub pid: u32,
    pub exe_name: String,
    pub full_path: String,
    pub window_title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeyConfig {
    pub enabled: bool,
    pub tray_notifications_enabled: bool,
    pub profile_eco: Option<String>,
    pub profile_balanced: Option<String>,
    pub profile_performance: Option<String>,
    pub profile_gaming: Option<String>,
    pub toggle_adaptive: Option<String>,
    pub toggle_osd: Option<String>,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            tray_notifications_enabled: true,
            profile_eco: Some("Ctrl+Alt+1".to_string()),
            profile_balanced: Some("Ctrl+Alt+2".to_string()),
            profile_performance: Some("Ctrl+Alt+3".to_string()),
            profile_gaming: Some("Ctrl+Alt+4".to_string()),
            toggle_adaptive: Some("Ctrl+Alt+A".to_string()),
            toggle_osd: Some("Ctrl+Alt+O".to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WatchdogConfig {
    pub enabled: bool,
    pub interval_s: u32,
}

impl Default for WatchdogConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_s: 30,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct UserConsent {
    pub curve_optimizer_accepted: bool,
    pub igpu_clock_accepted: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RyzenTunerzConfig {
    pub schema_version: u32,
    pub theme: ThemeMode,
    pub start_with_windows: bool,
    pub reapply_on_resume: bool,
    pub apply_profile_on_startup: bool,
    pub ryzenadj_dll_path: Option<String>,
    pub ryzenadj_cli_path: Option<String>,
    pub active_profile_id: String,
    pub consent: UserConsent,
    pub adaptive: AdaptiveConfig,
    pub osd: OsdConfig,
    pub power_automation: PowerAutomationConfig,
    pub hotkeys: HotkeyConfig,
    pub watchdog: WatchdogConfig,
    pub profiles: Vec<Profile>,
    pub app_rules: Vec<AppRule>,
    pub oem_snapshot: Option<OemSnapshot>,
    #[serde(default)]
    pub presentmon_path: Option<String>,
    #[serde(default)]
    pub background_efficiency: BackgroundEfficiencyConfig,
}

impl Default for RyzenTunerzConfig {
    fn default() -> Self {
        Self {
            schema_version: 1,
            theme: ThemeMode::Dark,
            start_with_windows: false,
            reapply_on_resume: true,
            apply_profile_on_startup: false,
            ryzenadj_dll_path: None,
            ryzenadj_cli_path: None,
            active_profile_id: "oem_default".to_string(),
            consent: UserConsent::default(),
            adaptive: AdaptiveConfig::default(),
            osd: OsdConfig::default(),
            power_automation: PowerAutomationConfig::default(),
            hotkeys: HotkeyConfig::default(),
            watchdog: WatchdogConfig::default(),
            profiles: Vec::new(),
            app_rules: Vec::new(),
            oem_snapshot: None,
            presentmon_path: None,
            background_efficiency: Default::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventSeverity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventLogEntry {
    pub timestamp_unix_ms: u64,
    pub severity: EventSeverity,
    pub category: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CoreStatusSnapshot {
    pub version: String,
    pub is_mock: bool,
    pub hardware: HardwareInfo,
    pub capabilities: Capabilities,
    pub security: SecurityStatus,
    pub backend: BackendStatus,
    pub power: PowerState,
    pub active_profile_id: String,
    pub effective_profile_id: String,
    pub active_app_override: Option<ActiveAppOverride>,
    pub requested_vs_actual: Option<RequestedVsActual>,
    pub adaptive_state: AdaptiveState,
    pub telemetry: Option<TelemetrySnapshot>,
    pub osd_status: OsdStatus,
    pub config: RyzenTunerzConfig,
    pub recent_events: Vec<EventLogEntry>,
    #[serde(default)]
    pub diagnostics: DiagnosticsSummary,
    #[serde(default)]
    pub memory: MemoryDiagnostics,
    #[serde(default)]
    pub cooling: CoolingStatus,
    #[serde(default)]
    pub adlx: AdlxStatus,
    #[serde(default)]
    pub benchmark: BenchmarkSessionState,
    #[serde(default)]
    pub benchmark_history: Vec<BenchmarkRecord>,
    #[serde(default)]
    pub autotune: AutoTuneState,
    #[serde(default)]
    pub last_memory_benchmark: Option<MemoryBandwidthResult>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GpuTelemetrySource {
    #[default]
    None,
    PmTable,
    Adlx,
    Pdh,
    AdlxAndPmTable,
    Mock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PerfScalingPolicy {
    #[default]
    Ideal,
    Single,
    Rocket,
    IdealAggressive,
}

impl PerfScalingPolicy {
    pub fn to_index(self) -> u32 {
        self as u32
    }

    pub fn from_index(index: u32) -> Option<Self> {
        match index {
            0 => Some(Self::Ideal),
            1 => Some(Self::Single),
            2 => Some(Self::Rocket),
            3 => Some(Self::IdealAggressive),
            _ => None,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Ideal => "Ideal",
            Self::Single => "Single",
            Self::Rocket => "Rocket",
            Self::IdealAggressive => "Ideal Aggressive",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CoreParkingPolicy {
    #[default]
    Ideal,
    Single,
    Rocket,
}

impl CoreParkingPolicy {
    pub fn to_index(self) -> u32 {
        self as u32
    }

    pub fn from_index(index: u32) -> Option<Self> {
        match index {
            0 => Some(Self::Ideal),
            1 => Some(Self::Single),
            2 => Some(Self::Rocket),
            _ => None,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Ideal => "Ideal",
            Self::Single => "Single",
            Self::Rocket => "Rocket",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WorkloadClass {
    Idle,
    Light,
    CpuBound,
    GpuBound,
    Mixed,
    ThermalConstrained,
    PowerConstrained,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AdaptiveStrategy {
    #[default]
    Balanced,
    PreferGpu,
    PreferCpu,
    QuietThermal,
    BatterySaver,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BottleneckKind {
    CpuBottleneck,
    GpuBottleneck,
    MemoryBandwidth,
    ThermalThrottling,
    PowerLimit,
    CurrentLimit,
    FramePacing,
    BackgroundCpuActivity,
    Balanced,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticConfidence {
    #[default]
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProcessQosMode {
    #[default]
    Unchanged,
    HighQos,
    EcoQos,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CpuAffinityPolicy {
    #[default]
    Unchanged,
    PreferPhysicalCores,
    CustomMask,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BenchmarkCaptureBackend {
    #[default]
    PresentMon,
    NativeEtw,
    Mock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BenchmarkPhase {
    #[default]
    Idle,
    Running,
    Completed,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AutoTuneObjective {
    MaxFps,
    StableFrametime,
    Best1PctLow,
    PerfPerWatt,
    LowerTemp,
    #[default]
    BalancedGaming,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct WindowsPowerCapabilities {
    pub epp: bool,
    pub boost_mode: bool,
    pub min_max_state: bool,
    pub max_freq: bool,
    pub core_parking_min: bool,
    pub core_parking_max: bool,
    pub core_parking_policies: bool,
    pub perf_policies: bool,
    pub perf_thresholds: bool,
    pub perf_intervals: bool,
    pub autonomous_cppc_enabled: Option<bool>,
    pub cppc_explanation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CpuTopologyInfo {
    pub physical_cores: u32,
    pub logical_cores: u32,
    pub smt_enabled: bool,
    pub package_count: u32,
    pub numa_nodes: u32,
    pub l3_cache_groups: u32,
    pub primary_core_logical_ids: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct MemoryModuleInfo {
    pub slot: String,
    pub bank_label: String,
    pub manufacturer: String,
    pub part_number: String,
    pub capacity_bytes: u64,
    pub configured_speed_mts: Option<u32>,
    pub rated_speed_mts: Option<u32>,
    pub data_width_bits: Option<u32>,
    pub total_width_bits: Option<u32>,
    pub technology: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct MemoryDiagnostics {
    pub installed_ram_mb: u64,
    pub usable_ram_mb: u64,
    pub available_ram_mb: u64,
    pub used_ram_mb: u64,
    pub memory_pressure_percent: f32,
    pub uma_reserved_mb: Option<u64>,
    pub technology: String,
    pub configured_speed_mts: Option<u32>,
    pub effective_transfer_mts: Option<u32>,
    pub populated_slots: u32,
    pub total_slots: Option<u32>,
    pub aggregate_bus_width_bits: Option<u32>,
    pub topology_note: String,
    pub theoretical_peak_gbps: Option<f32>,
    pub bandwidth_limitation_note: String,
    pub modules: Vec<MemoryModuleInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct MemoryBandwidthResult {
    pub measured_at_unix_ms: u64,
    pub buffer_size_mb: u64,
    pub read_gbps: f32,
    pub copy_gbps: f32,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ChassisInfo {
    pub manufacturer: String,
    pub model: String,
    pub bios_version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CoolingStatus {
    pub chassis: Option<ChassisInfo>,
    pub fan_rpm: Option<u32>,
    pub fan_percent: Option<f32>,
    pub fan_telemetry_supported: bool,
    pub fan_control_supported: bool,
    pub fan_telemetry_source: Option<String>,
    pub explanation: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BottleneckDiagnostic {
    pub kind: BottleneckKind,
    pub confidence: DiagnosticConfidence,
    pub confidence_score: f32,
    pub summary: String,
    pub supporting_measurements: Vec<String>,
    pub observation_period_s: f32,
    pub suggested_action: String,
    pub auto_applicable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DiagnosticsSummary {
    pub primary: Option<BottleneckDiagnostic>,
    pub findings: Vec<BottleneckDiagnostic>,
    pub updated_at_unix_ms: u64,
    pub sample_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BackgroundEfficiencyConfig {
    pub enabled: bool,
    pub apply_below_normal_priority: bool,
    pub target_exes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AdlxCapabilities {
    pub gpu_metrics: bool,
    pub gpu_usage: bool,
    pub gpu_clock: bool,
    pub gpu_temp: bool,
    pub gpu_hotspot_temp: bool,
    pub gpu_power: bool,
    pub gpu_vram: bool,
    pub fan_speed: bool,
    pub anti_lag: bool,
    pub radeon_boost: bool,
    pub radeon_chill: bool,
    pub frtc: bool,
    pub image_sharpening: bool,
    pub gpu_tuning: bool,
    pub vram_tuning: bool,
    pub fan_control: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Adlx3DSettings {
    pub anti_lag: Option<bool>,
    pub radeon_boost: Option<bool>,
    pub radeon_boost_min_res_pct: Option<u32>,
    pub radeon_chill: Option<bool>,
    pub chill_min_fps: Option<u32>,
    pub chill_max_fps: Option<u32>,
    pub frtc_enabled: Option<bool>,
    pub frtc_fps: Option<u32>,
    pub image_sharpening: Option<bool>,
    pub sharpening_pct: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AdlxGpuState {
    pub gpu_name: String,
    pub driver_version: Option<String>,
    pub is_apu: bool,
    pub usage_percent: Option<f32>,
    pub clock_mhz: Option<f32>,
    pub temp_c: Option<f32>,
    pub hotspot_temp_c: Option<f32>,
    pub power_w: Option<f32>,
    pub vram_used_mb: Option<f32>,
    pub fan_rpm: Option<u32>,
    pub settings_3d: Adlx3DSettings,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AdlxStatus {
    pub available: bool,
    pub initialized: bool,
    pub dll_path: Option<String>,
    pub error: Option<String>,
    pub capabilities: AdlxCapabilities,
    pub gpu: Option<AdlxGpuState>,
    pub unsupported_notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BenchmarkConfig {
    pub target_pid: Option<u32>,
    pub target_exe: String,
    pub duration_s: u32,
    pub notes: String,
    pub prefer_presentmon: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BenchmarkMetadata {
    pub cpu_brand: String,
    pub family: RyzenFamily,
    pub profile_id: String,
    pub profile_name: String,
    pub ac_online: bool,
    pub capture_backend: BenchmarkCaptureBackend,
    pub target_exe: String,
    pub duration_s: u32,
    pub notes: String,
    pub recorded_at_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BenchmarkMetrics {
    pub frame_count: u64,
    pub avg_fps: f32,
    pub low_1pct_fps: f32,
    pub low_0_1pct_fps: Option<f32>,
    pub frametime_p50_ms: f32,
    pub frametime_p95_ms: f32,
    pub frametime_p99_ms: f32,
    pub frametime_stddev_ms: f32,
    pub stutter_count: u32,
    pub stutter_definition: String,
    pub avg_power_w: Option<f32>,
    pub peak_power_w: Option<f32>,
    pub avg_cpu_temp_c: Option<f32>,
    pub peak_cpu_temp_c: Option<f32>,
    pub avg_gpu_temp_c: Option<f32>,
    pub peak_gpu_temp_c: Option<f32>,
    pub fps_per_watt: Option<f32>,
    pub avg_gpu_busy_ms: Option<f32>,
    pub frametime_samples_ms: Vec<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BenchmarkRecord {
    pub id: String,
    pub label: String,
    pub metadata: BenchmarkMetadata,
    pub metrics: BenchmarkMetrics,
    pub is_baseline: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BenchmarkSessionState {
    pub phase: BenchmarkPhase,
    pub config: Option<BenchmarkConfig>,
    pub elapsed_s: f32,
    pub frames_captured: u64,
    pub live_fps: Option<f32>,
    pub status_message: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AutoTuneConfig {
    pub objective: AutoTuneObjective,
    pub target_pid: Option<u32>,
    pub target_exe: String,
    pub step_duration_s: u32,
    pub min_improvement_pct: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AutoTuneCandidateResult {
    pub index: u32,
    pub name: String,
    pub tuning: TuningParams,
    pub windows_power: WindowsPowerConfig,
    pub metrics: Option<BenchmarkMetrics>,
    pub score: f64,
    pub delta_vs_baseline_pct: f64,
    pub accepted: bool,
    pub rejection_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AutoTuneState {
    pub phase: BenchmarkPhase,
    pub config: Option<AutoTuneConfig>,
    pub current_step: u32,
    pub total_steps: u32,
    pub current_candidate_name: String,
    pub baseline: Option<BenchmarkRecord>,
    pub candidates: Vec<AutoTuneCandidateResult>,
    pub best_candidate_index: Option<u32>,
    pub status_message: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AdvancedProcessorPowerRequest {
    pub boost_mode: Option<ProcessorBoostMode>,
    pub min_state: Option<u8>,
    pub max_state: Option<u8>,
    pub max_freq_mhz: Option<u32>,
    pub min_parked_cores_pct: Option<u8>,
    pub epp_percent: Option<u8>,
    pub perf_inc_policy: Option<PerfScalingPolicy>,
    pub perf_dec_policy: Option<PerfScalingPolicy>,
    pub perf_inc_threshold_pct: Option<u8>,
    pub perf_dec_threshold_pct: Option<u8>,
    pub perf_inc_time: Option<u32>,
    pub perf_dec_time: Option<u32>,
    pub max_parked_cores_pct: Option<u8>,
    pub core_parking_inc_policy: Option<CoreParkingPolicy>,
    pub core_parking_dec_policy: Option<CoreParkingPolicy>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_v1_config_deserializes_with_new_defaults() {
        let legacy_json = r#"{
            "schema_version": 1,
            "theme": "light",
            "active_profile_id": "balanced"
        }"#;
        let cfg: RyzenTunerzConfig = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(cfg.theme, ThemeMode::Light);
        assert_eq!(cfg.active_profile_id, "balanced");
        assert!(!cfg.osd.enabled);
        assert_eq!(cfg.osd.layout, OsdLayout::SingleLine);
        assert_eq!(cfg.osd.font_size, 13);
        assert_eq!(cfg.osd.opacity_percent, 70);
        assert!(!cfg.osd.show_profile);
        assert!(!cfg.power_automation.auto_switch_enabled);
        assert!(!cfg.hotkeys.enabled);
        assert!(cfg.hotkeys.tray_notifications_enabled);
        assert!(!cfg.watchdog.enabled);
        assert_eq!(cfg.watchdog.interval_s, 30);
    }

    #[test]
    fn performance_pack_structs_are_backward_compatible() {
        let caps: Capabilities = serde_json::from_str(r#"{"stapm_limit":true}"#).unwrap();
        assert!(caps.stapm_limit);
        assert!(!caps.vrm_current_limits);
        assert!(!caps.skin_temp_limits);
        assert!(!caps.igpu_clock_range);
        assert!(!caps.fclk_clock_range);

        let win: WindowsPowerConfig = serde_json::from_str(r#"{"min_processor_state":5}"#).unwrap();
        assert_eq!(win.min_processor_state, Some(5));
        assert_eq!(win.max_freq_mhz, None);
        assert_eq!(win.min_parked_cores_pct, None);

        let pstate: PowerState = serde_json::from_str(r#"{"ac_online":false}"#).unwrap();
        assert!(!pstate.ac_online);
        assert_eq!(pstate.ac_max_freq_mhz, None);
        assert_eq!(pstate.dc_min_parked_cores_pct, None);

        let tuning: TuningParams = serde_json::from_str(r#"{"stapm_limit_mw":35000}"#).unwrap();
        assert_eq!(tuning.stapm_limit_mw, Some(35_000));
        assert_eq!(tuning.vrm_current_ma, None);
        assert_eq!(tuning.max_fclk_mhz, None);

        let rule: AppRule = serde_json::from_str(
            r#"{"id":"g1","name":"Game","exe_pattern":"game.exe","profile_id":"gaming"}"#,
        )
        .unwrap();
        assert!(!rule.boost.any_enabled());
        assert_eq!(rule.boost.process_priority, AppProcessPriority::Unchanged);

        let ov: ActiveAppOverride = serde_json::from_str(r#"{"rule_id":"g1"}"#).unwrap();
        assert!(!ov.boost_applied);
    }

    #[test]
    fn legacy_toml_and_current_config_preserve_processor_settings() {
        let legacy = r#"
            schema_version = 1
            active_profile_id = "balanced"

            [adaptive]
            enabled = true

            [[profiles]]
            id = "balanced"

            [profiles.windows_power]
            min_processor_state = 10
            dc_max_processor_state = 75

            [[app_rules]]
            id = "game"
            [app_rules.boost]
            high_precision_timer = true
        "#;
        let mut config: RyzenTunerzConfig = toml::from_str(legacy).unwrap();
        assert_eq!(config.schema_version, 1);
        assert_eq!(config.presentmon_path, None);
        assert_eq!(
            config.background_efficiency,
            BackgroundEfficiencyConfig::default()
        );
        assert_eq!(
            config.adaptive,
            AdaptiveConfig {
                enabled: true,
                ..Default::default()
            }
        );
        assert_eq!(
            config.profiles[0].windows_power.min_processor_state,
            Some(10)
        );
        assert_eq!(
            config.profiles[0].windows_power.dc_max_processor_state,
            Some(75)
        );
        assert_eq!(config.profiles[0].windows_power.epp_percent, None);
        assert!(config.app_rules[0].boost.high_precision_timer);
        assert_eq!(
            config.app_rules[0].boost.qos_mode,
            ProcessQosMode::Unchanged
        );

        config.presentmon_path = Some(r"C:\Tools\PresentMon.exe".into());
        config.profiles[0].windows_power.epp_percent = Some(25);
        config.profiles[0].windows_power.dc_epp_percent = Some(80);
        config.profiles[0].windows_power.perf_inc_policy = Some(PerfScalingPolicy::IdealAggressive);
        config.profiles[0].windows_power.dc_core_parking_dec_policy =
            Some(CoreParkingPolicy::Single);
        assert_eq!(
            toml::from_str::<RyzenTunerzConfig>(&toml::to_string(&config).unwrap()).unwrap(),
            config
        );
        assert_eq!(
            serde_json::from_str::<RyzenTunerzConfig>(&serde_json::to_string(&config).unwrap())
                .unwrap(),
            config
        );
    }

    #[test]
    fn legacy_status_defaults_new_telemetry_and_diagnostics() {
        let mut value = serde_json::to_value(CoreStatusSnapshot {
            telemetry: Some(TelemetrySnapshot::default()),
            ..Default::default()
        })
        .unwrap();
        let telemetry = value["telemetry"].as_object_mut().unwrap();
        telemetry.retain(|key, _| {
            matches!(
                key.as_str(),
                "timestamp_unix_ms" | "cpu_util_percent" | "ac_online" | "source"
            )
        });
        let hardware = value["hardware"].as_object_mut().unwrap();
        hardware.remove("topology");
        hardware.remove("gpu_pci_device_ids");
        for key in [
            "diagnostics",
            "memory",
            "cooling",
            "adlx",
            "benchmark",
            "benchmark_history",
            "autotune",
            "last_memory_benchmark",
        ] {
            value.as_object_mut().unwrap().remove(key);
        }
        let status: CoreStatusSnapshot = serde_json::from_value(value).unwrap();
        assert!(status.hardware.topology.is_none());
        assert!(status.hardware.gpu_pci_device_ids.is_empty());
        assert_eq!(status.telemetry, Some(TelemetrySnapshot::default()));
        assert_eq!(status.diagnostics, DiagnosticsSummary::default());
        assert_eq!(status.benchmark.phase, BenchmarkPhase::Idle);
    }

    #[test]
    fn rembrandt_limits_match_primary_cpu_reference_without_changing_other_families() {
        let family = RyzenFamily::Rembrandt;
        assert_eq!(
            family.conservative_baseline_mw("AMD Ryzen 5 6600H with Radeon Graphics"),
            45_000
        );
        assert_eq!(family.max_safe_stapm_mw(), 54_000);
        // Fast and slow PPT retain the existing family safety ceiling; cTDP-up
        // is the separate sustained STAPM ceiling above.
        assert_eq!(family.max_safe_ppt_mw(), 90_000);
        assert_eq!(family.max_safe_tctl_temp_c(), 95);

        assert_eq!(RyzenFamily::Phoenix.max_safe_stapm_mw(), 75_000);
        assert_eq!(RyzenFamily::Phoenix.max_safe_ppt_mw(), 90_000);
        assert_eq!(RyzenFamily::Phoenix.max_safe_tctl_temp_c(), MAX_TCTL_TEMP_C);
    }
}
