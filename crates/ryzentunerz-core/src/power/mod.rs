use ryzentunerz_common::{
    AdvancedProcessorPowerRequest, ApplyParamStatus, CoreParkingPolicy, MAX_CORE_PARKING_PCT,
    MAX_CPU_MAX_FREQ_MHZ, MIN_CORE_PARKING_PCT, MIN_CPU_MAX_FREQ_MHZ, ParamReadback,
    PerfScalingPolicy, PowerState, ProcessorBoostMode, WindowsPowerCapabilities,
    WindowsPowerConfig, WindowsPowerMode, WindowsPowerPlanInfo,
};
use thiserror::Error;

#[cfg(windows)]
mod win32;
#[cfg(windows)]
pub use win32::Win32PowerProvider;
#[cfg(windows)]
pub(crate) use win32::battery_rate_mw;
#[cfg(windows)]
pub(crate) use win32::restore_adaptive_indices;

pub const BALANCED_PLAN: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";
pub const HIGH_PERFORMANCE_PLAN: &str = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";

#[derive(Debug, Error)]
pub enum PowerError {
    #[error("Unknown or invalid power plan: {0}")]
    InvalidPlan(String),
    #[error("Power Mode requires a Balanced-based power plan and Windows overlay support")]
    OverlayUnsupported,
    #[error("Processor states must be in 0..=100, with minimum <= maximum")]
    InvalidRange,
    #[error(
        "CPU max frequency must be 0 (unlimited) or {MIN_CPU_MAX_FREQ_MHZ}..={MAX_CPU_MAX_FREQ_MHZ} MHz"
    )]
    InvalidMaxFrequency,
    #[error(
        "Unparked cores must be in {MIN_CORE_PARKING_PCT}..={MAX_CORE_PARKING_PCT}%, with minimum <= maximum"
    )]
    InvalidCoreParking,
    #[error("Invalid processor setting {0}: {1}")]
    InvalidProcessorSetting(&'static str, u32),
    #[error("Could not update {0}: {1}")]
    ProcessorUpdate(String, String),
    #[error("{0} failed: {1}")]
    Windows(&'static str, std::io::Error),
}

fn validate(min: Option<u8>, max: Option<u8>) -> Result<(), PowerError> {
    if min.unwrap_or(0) > max.unwrap_or(100) || max.is_some_and(|v| v > 100) {
        Err(PowerError::InvalidRange)
    } else {
        Ok(())
    }
}

fn validate_processor_limits(
    max_freq_mhz: Option<u32>,
    min_parked_cores_pct: Option<u8>,
) -> Result<(), PowerError> {
    if max_freq_mhz.is_some_and(|mhz| {
        mhz != 0 && !(MIN_CPU_MAX_FREQ_MHZ..=MAX_CPU_MAX_FREQ_MHZ).contains(&mhz)
    }) {
        return Err(PowerError::InvalidMaxFrequency);
    }
    if min_parked_cores_pct
        .is_some_and(|pct| !(MIN_CORE_PARKING_PCT..=MAX_CORE_PARKING_PCT).contains(&pct))
    {
        return Err(PowerError::InvalidCoreParking);
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum ProcessorSetting {
    Boost,
    Min,
    Max,
    MaxFrequency,
    MinUnparkedCores,
    EnergyPreference,
    PerfIncreasePolicy,
    PerfDecreasePolicy,
    PerfIncreaseThreshold,
    PerfDecreaseThreshold,
    PerfIncreaseInterval,
    PerfDecreaseInterval,
    MaxUnparkedCores,
    ParkingIncreasePolicy,
    ParkingDecreasePolicy,
}

impl ProcessorSetting {
    fn label(self) -> &'static str {
        match self {
            Self::Boost => "PERFBOOSTMODE",
            Self::Min => "PROCTHROTTLEMIN",
            Self::Max => "PROCTHROTTLEMAX",
            Self::MaxFrequency => "PROCFREQMAX",
            Self::MinUnparkedCores => "CPMINCORES",
            Self::EnergyPreference => "PERFEPP",
            Self::PerfIncreasePolicy => "PERFINCPOL",
            Self::PerfDecreasePolicy => "PERFDECPOL",
            Self::PerfIncreaseThreshold => "PERFINCTHRESH",
            Self::PerfDecreaseThreshold => "PERFDECTHRESH",
            Self::PerfIncreaseInterval => "PERFINCTIME",
            Self::PerfDecreaseInterval => "PERFDECTIME",
            Self::MaxUnparkedCores => "CPMAXCORES",
            Self::ParkingIncreasePolicy => "CPINCPOL",
            Self::ParkingDecreasePolicy => "CPDECPOL",
        }
    }

    fn unit(self) -> &'static str {
        match self {
            Self::Min
            | Self::Max
            | Self::MinUnparkedCores
            | Self::EnergyPreference
            | Self::PerfIncreaseThreshold
            | Self::PerfDecreaseThreshold
            | Self::MaxUnparkedCores => "%",
            Self::MaxFrequency => "MHz",
            Self::Boost
            | Self::PerfIncreasePolicy
            | Self::PerfDecreasePolicy
            | Self::ParkingIncreasePolicy
            | Self::ParkingDecreasePolicy => "index",
            Self::PerfIncreaseInterval | Self::PerfDecreaseInterval => "intervals",
        }
    }
}

fn processor_indices(
    req: &AdvancedProcessorPowerRequest,
) -> impl Iterator<Item = (ProcessorSetting, u32)> + '_ {
    use ProcessorSetting::*;
    [
        (Boost, req.boost_mode.map(ProcessorBoostMode::to_index)),
        (Min, req.min_state.map(u32::from)),
        (Max, req.max_state.map(u32::from)),
        (MaxFrequency, req.max_freq_mhz),
        (MinUnparkedCores, req.min_parked_cores_pct.map(u32::from)),
        (EnergyPreference, req.epp_percent.map(u32::from)),
        (
            PerfIncreasePolicy,
            req.perf_inc_policy.map(PerfScalingPolicy::to_index),
        ),
        (
            PerfDecreasePolicy,
            req.perf_dec_policy.map(PerfScalingPolicy::to_index),
        ),
        (
            PerfIncreaseThreshold,
            req.perf_inc_threshold_pct.map(u32::from),
        ),
        (
            PerfDecreaseThreshold,
            req.perf_dec_threshold_pct.map(u32::from),
        ),
        (PerfIncreaseInterval, req.perf_inc_time),
        (PerfDecreaseInterval, req.perf_dec_time),
        (MaxUnparkedCores, req.max_parked_cores_pct.map(u32::from)),
        (
            ParkingIncreasePolicy,
            req.core_parking_inc_policy.map(CoreParkingPolicy::to_index),
        ),
        (
            ParkingDecreasePolicy,
            req.core_parking_dec_policy.map(CoreParkingPolicy::to_index),
        ),
    ]
    .into_iter()
    .filter_map(|(setting, value)| value.map(|index| (setting, index)))
}

fn readback(
    ac: bool,
    setting: ProcessorSetting,
    requested: u32,
    actual: Option<u32>,
    status: ApplyParamStatus,
    detail: Option<String>,
) -> ParamReadback {
    ParamReadback {
        name: format!("{} {}", if ac { "AC" } else { "DC" }, setting.label()),
        requested: Some(f64::from(requested)),
        actual: actual.map(f64::from),
        unit: setting.unit().into(),
        status,
        detail,
    }
}

fn verified_readback(
    ac: bool,
    setting: ProcessorSetting,
    requested: u32,
    actual: Option<u32>,
) -> ParamReadback {
    let (status, detail) = match actual {
        Some(index) if index == requested => (ApplyParamStatus::Applied, None),
        Some(_) => (
            ApplyParamStatus::ClampedByFirmware,
            Some("Windows returned a different index after activation".into()),
        ),
        None => (
            ApplyParamStatus::Failed,
            Some("Windows could not read the index after activation".into()),
        ),
    };
    readback(ac, setting, requested, actual, status, detail)
}

pub(crate) fn validate_advanced_request(
    req: &AdvancedProcessorPowerRequest,
) -> Result<(), PowerError> {
    validate(req.min_state, req.max_state)?;
    validate_processor_limits(req.max_freq_mhz, req.min_parked_cores_pct)?;
    use ProcessorSetting::*;
    for (setting, value) in processor_indices(req) {
        let valid = match setting {
            EnergyPreference | PerfIncreaseThreshold | PerfDecreaseThreshold | MaxUnparkedCores => {
                value <= 100
            }
            PerfDecreasePolicy => value <= 2,
            PerfIncreaseInterval | PerfDecreaseInterval => (1..=100).contains(&value),
            _ => true,
        };
        if !valid {
            return Err(PowerError::InvalidProcessorSetting(setting.label(), value));
        }
    }
    if req.min_parked_cores_pct.unwrap_or(0) > req.max_parked_cores_pct.unwrap_or(100) {
        return Err(PowerError::InvalidCoreParking);
    }
    Ok(())
}

fn config_requests(
    cfg: &WindowsPowerConfig,
    ac_online: bool,
) -> (AdvancedProcessorPowerRequest, AdvancedProcessorPowerRequest) {
    let mut ac = AdvancedProcessorPowerRequest {
        boost_mode: cfg.boost_mode,
        min_state: cfg.min_processor_state,
        max_state: cfg.max_processor_state,
        max_freq_mhz: cfg.max_freq_mhz,
        min_parked_cores_pct: cfg.min_parked_cores_pct,
        epp_percent: cfg.epp_percent,
        perf_inc_policy: cfg.perf_inc_policy,
        perf_dec_policy: cfg.perf_dec_policy,
        perf_inc_threshold_pct: cfg.perf_inc_threshold_pct,
        perf_dec_threshold_pct: cfg.perf_dec_threshold_pct,
        perf_inc_time: cfg.perf_inc_time,
        perf_dec_time: cfg.perf_dec_time,
        max_parked_cores_pct: cfg.max_parked_cores_pct,
        core_parking_inc_policy: cfg.core_parking_inc_policy,
        core_parking_dec_policy: cfg.core_parking_dec_policy,
    };
    let mut dc = AdvancedProcessorPowerRequest {
        boost_mode: cfg.dc_boost_mode,
        min_state: cfg.dc_min_processor_state,
        max_state: cfg.dc_max_processor_state,
        max_freq_mhz: cfg.dc_max_freq_mhz,
        min_parked_cores_pct: cfg.dc_min_parked_cores_pct,
        epp_percent: cfg.dc_epp_percent,
        perf_inc_policy: cfg.dc_perf_inc_policy,
        perf_dec_policy: cfg.dc_perf_dec_policy,
        perf_inc_threshold_pct: cfg.dc_perf_inc_threshold_pct,
        perf_dec_threshold_pct: cfg.dc_perf_dec_threshold_pct,
        perf_inc_time: cfg.dc_perf_inc_time,
        perf_dec_time: cfg.dc_perf_dec_time,
        max_parked_cores_pct: cfg.dc_max_parked_cores_pct,
        core_parking_inc_policy: cfg.dc_core_parking_inc_policy,
        core_parking_dec_policy: cfg.dc_core_parking_dec_policy,
    };
    // Legacy profiles with AC fields only applied the basic indices to the current source.
    if !ac_online
        && dc == AdvancedProcessorPowerRequest::default()
        && processor_indices(&ac).all(|(setting, _)| {
            matches!(
                setting,
                ProcessorSetting::Boost
                    | ProcessorSetting::Min
                    | ProcessorSetting::Max
                    | ProcessorSetting::MaxFrequency
                    | ProcessorSetting::MinUnparkedCores
            )
        })
    {
        dc = std::mem::take(&mut ac);
    }
    (ac, dc)
}

pub(crate) fn validate_windows_config(
    cfg: &WindowsPowerConfig,
    ac_online: bool,
) -> Result<(), PowerError> {
    let (ac, dc) = config_requests(cfg, ac_online);
    validate_advanced_request(&ac)?;
    validate_advanced_request(&dc)
}

pub trait PowerProvider: Send + Sync {
    fn read_state(&self) -> Result<PowerState, PowerError>;
    fn plan_supports_overlay(&self, guid: &str, _ac_online: bool) -> bool {
        guid.eq_ignore_ascii_case(BALANCED_PLAN)
    }
    fn set_power_mode(&mut self, mode: WindowsPowerMode) -> Result<(), PowerError>;
    fn set_power_plan(&mut self, guid: &str) -> Result<(), PowerError>;
    /// Updates supplied processor settings on the active plan for AC or DC.
    /// `None` leaves an index unchanged. A 0 MHz cap is unlimited, and 100%
    /// minimum unparked cores disables core parking.
    fn set_processor_settings(
        &mut self,
        ac: bool,
        boost_mode: Option<ProcessorBoostMode>,
        min_state: Option<u8>,
        max_state: Option<u8>,
        max_freq_mhz: Option<u32>,
        min_parked_cores_pct: Option<u8>,
    ) -> Result<(), PowerError>;

    fn apply_advanced_processor_settings(
        &mut self,
        ac: bool,
        req: &AdvancedProcessorPowerRequest,
    ) -> Result<Vec<ParamReadback>, PowerError> {
        validate_advanced_request(req)?;
        if processor_indices(req).next().is_none() {
            return Ok(Vec::new());
        }
        if req.boost_mode.is_some()
            || req.min_state.is_some()
            || req.max_state.is_some()
            || req.max_freq_mhz.is_some()
            || req.min_parked_cores_pct.is_some()
        {
            self.set_processor_settings(
                ac,
                req.boost_mode,
                req.min_state,
                req.max_state,
                req.max_freq_mhz,
                req.min_parked_cores_pct,
            )?;
        }
        let state = self.read_state()?;
        Ok(processor_indices(req)
            .map(|(setting, index)| {
                let actual = match (ac, setting) {
                    (true, ProcessorSetting::Boost) => {
                        state.ac_boost_mode.map(ProcessorBoostMode::to_index)
                    }
                    (false, ProcessorSetting::Boost) => {
                        state.dc_boost_mode.map(ProcessorBoostMode::to_index)
                    }
                    (true, ProcessorSetting::Min) => state.ac_min_state.map(u32::from),
                    (false, ProcessorSetting::Min) => state.dc_min_state.map(u32::from),
                    (true, ProcessorSetting::Max) => state.ac_max_state.map(u32::from),
                    (false, ProcessorSetting::Max) => state.dc_max_state.map(u32::from),
                    (true, ProcessorSetting::MaxFrequency) => state.ac_max_freq_mhz,
                    (false, ProcessorSetting::MaxFrequency) => state.dc_max_freq_mhz,
                    (true, ProcessorSetting::MinUnparkedCores) => {
                        state.ac_min_parked_cores_pct.map(u32::from)
                    }
                    (false, ProcessorSetting::MinUnparkedCores) => {
                        state.dc_min_parked_cores_pct.map(u32::from)
                    }
                    _ => {
                        return readback(
                            ac,
                            setting,
                            index,
                            None,
                            ApplyParamStatus::Unsupported,
                            None,
                        );
                    }
                };
                verified_readback(ac, setting, index, actual)
            })
            .collect())
    }

    fn apply_windows_config(
        &mut self,
        cfg: &WindowsPowerConfig,
        ac_online: bool,
    ) -> Result<(), PowerError> {
        self.apply_windows_config_with_readback(cfg, ac_online)
            .map(|_| ())
    }

    fn apply_windows_config_with_readback(
        &mut self,
        cfg: &WindowsPowerConfig,
        ac_online: bool,
    ) -> Result<Vec<ParamReadback>, PowerError> {
        let (ac, dc) = config_requests(cfg, ac_online);
        validate_advanced_request(&ac)?;
        validate_advanced_request(&dc)?;
        if let Some(guid) = cfg.power_plan_guid.as_deref() {
            if cfg.power_mode.is_some() && !self.plan_supports_overlay(guid, ac_online) {
                return Err(PowerError::OverlayUnsupported);
            }
            self.set_power_plan(guid)?;
        }
        let mut entries = Vec::new();
        if ac != AdvancedProcessorPowerRequest::default()
            || dc != AdvancedProcessorPowerRequest::default()
        {
            if cfg.power_mode.is_some() && !self.read_state()?.overlay_supported_on_active_plan {
                return Err(PowerError::OverlayUnsupported);
            }
            for (is_ac, request) in [(true, &ac), (false, &dc)] {
                entries.extend(self.apply_advanced_processor_settings(is_ac, request)?);
            }
        }
        // Reactivating a plan after writing indices can reset its overlay.
        if let Some(mode) = cfg.power_mode {
            self.set_power_mode(mode)?;
        }
        Ok(entries)
    }
}

#[derive(Debug, Clone)]
pub struct MockPowerProvider {
    pub state: PowerState,
    other_plan: PowerState,
    overlay_plans: Vec<String>,
}

impl Default for MockPowerProvider {
    fn default() -> Self {
        let plans = vec![
            WindowsPowerPlanInfo {
                guid: BALANCED_PLAN.into(),
                name: "Balanced".into(),
                is_active: true,
            },
            WindowsPowerPlanInfo {
                guid: HIGH_PERFORMANCE_PLAN.into(),
                name: "High Performance".into(),
                is_active: false,
            },
        ];
        let state = PowerState {
            available_plans: plans,
            ac_min_state: Some(5),
            dc_min_state: Some(5),
            ac_max_state: Some(100),
            dc_max_state: Some(100),
            battery_rate_mw: Some(14_000),
            windows_capabilities: WindowsPowerCapabilities {
                epp: true,
                boost_mode: true,
                min_max_state: true,
                max_freq: true,
                core_parking_min: true,
                core_parking_max: true,
                core_parking_policies: true,
                perf_policies: true,
                perf_thresholds: true,
                perf_intervals: true,
                autonomous_cppc_enabled: Some(true),
                cppc_explanation: "Mock autonomous CPPC enabled".into(),
            },
            ac_epp_percent: Some(35),
            dc_epp_percent: Some(65),
            ac_perf_inc_policy: Some(PerfScalingPolicy::Ideal),
            dc_perf_inc_policy: Some(PerfScalingPolicy::Ideal),
            ac_perf_dec_policy: Some(PerfScalingPolicy::Ideal),
            dc_perf_dec_policy: Some(PerfScalingPolicy::Ideal),
            ac_perf_inc_threshold_pct: Some(65),
            dc_perf_inc_threshold_pct: Some(65),
            ac_perf_dec_threshold_pct: Some(35),
            dc_perf_dec_threshold_pct: Some(35),
            ac_perf_inc_time: Some(1),
            dc_perf_inc_time: Some(1),
            ac_perf_dec_time: Some(1),
            dc_perf_dec_time: Some(1),
            ac_max_parked_cores_pct: Some(100),
            dc_max_parked_cores_pct: Some(100),
            ac_core_parking_inc_policy: Some(CoreParkingPolicy::Ideal),
            dc_core_parking_inc_policy: Some(CoreParkingPolicy::Ideal),
            ac_core_parking_dec_policy: Some(CoreParkingPolicy::Ideal),
            dc_core_parking_dec_policy: Some(CoreParkingPolicy::Ideal),

            ..Default::default()
        };
        let mut other_plan = PowerState {
            active_plan_guid: HIGH_PERFORMANCE_PLAN.into(),
            active_plan_name: "High Performance".into(),
            overlay_supported_on_active_plan: false,
            ..state.clone()
        };
        for plan in &mut other_plan.available_plans {
            plan.is_active = !plan.is_active;
        }
        Self {
            state,
            other_plan,
            overlay_plans: vec![BALANCED_PLAN.into()],
        }
    }
}

impl MockPowerProvider {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn with_custom_balanced_plan(guid: &str, name: &str) -> Self {
        let mut provider = Self::default();
        provider.overlay_plans.push(guid.into());
        provider.other_plan.active_plan_guid = guid.into();
        provider.other_plan.active_plan_name = name.into();
        provider.other_plan.overlay_supported_on_active_plan = true;
        if let Some(slot) = provider.state.available_plans.get_mut(1) {
            slot.guid = guid.into();
            slot.name = name.into();
        }
        if let Some(slot) = provider.other_plan.available_plans.get_mut(1) {
            slot.guid = guid.into();
            slot.name = name.into();
            slot.is_active = true;
        }
        if let Some(slot) = provider.other_plan.available_plans.first_mut() {
            slot.is_active = false;
        }
        provider
    }
    pub fn set_ac_online(&mut self, online: bool) {
        self.state.ac_online = online;
        self.state.battery_rate_mw = Some(if online { 14_000 } else { -11_000 });
    }
}

impl PowerProvider for MockPowerProvider {
    fn read_state(&self) -> Result<PowerState, PowerError> {
        Ok(self.state.clone())
    }
    fn plan_supports_overlay(&self, guid: &str, _ac_online: bool) -> bool {
        self.overlay_plans
            .iter()
            .any(|plan| plan.eq_ignore_ascii_case(guid))
    }

    fn set_power_mode(&mut self, mode: WindowsPowerMode) -> Result<(), PowerError> {
        if !self.state.overlay_supported_on_active_plan {
            return Err(PowerError::OverlayUnsupported);
        }
        self.state.active_power_mode = mode;
        Ok(())
    }
    fn set_power_plan(&mut self, guid: &str) -> Result<(), PowerError> {
        if self.state.active_plan_guid.eq_ignore_ascii_case(guid) {
            return Ok(());
        }
        if !self.other_plan.active_plan_guid.eq_ignore_ascii_case(guid) {
            return Err(PowerError::InvalidPlan(guid.into()));
        }
        self.other_plan.ac_online = self.state.ac_online;
        self.other_plan.battery_percent = self.state.battery_percent;
        self.other_plan.battery_rate_mw = self.state.battery_rate_mw;
        self.other_plan.energy_saver_active = self.state.energy_saver_active;
        std::mem::swap(&mut self.state, &mut self.other_plan);
        Ok(())
    }
    fn set_processor_settings(
        &mut self,
        ac: bool,
        boost: Option<ProcessorBoostMode>,
        min: Option<u8>,
        max: Option<u8>,
        max_freq_mhz: Option<u32>,
        min_parked_cores_pct: Option<u8>,
    ) -> Result<(), PowerError> {
        validate_processor_limits(max_freq_mhz, min_parked_cores_pct)?;
        let s = &mut self.state;
        let (b, lo, hi, freq, parking) = if ac {
            (
                &mut s.ac_boost_mode,
                &mut s.ac_min_state,
                &mut s.ac_max_state,
                &mut s.ac_max_freq_mhz,
                &mut s.ac_min_parked_cores_pct,
            )
        } else {
            (
                &mut s.dc_boost_mode,
                &mut s.dc_min_state,
                &mut s.dc_max_state,
                &mut s.dc_max_freq_mhz,
                &mut s.dc_min_parked_cores_pct,
            )
        };
        validate(min.or(*lo), max.or(*hi))?;
        *b = boost.or(*b);
        *lo = min.or(*lo);
        *hi = max.or(*hi);
        *freq = max_freq_mhz.or(*freq);
        *parking = min_parked_cores_pct.or(*parking);
        Ok(())
    }
    fn apply_advanced_processor_settings(
        &mut self,
        ac: bool,
        req: &AdvancedProcessorPowerRequest,
    ) -> Result<Vec<ParamReadback>, PowerError> {
        validate_advanced_request(req)?;
        let (min, max) = if ac {
            (
                self.state.ac_min_parked_cores_pct,
                self.state.ac_max_parked_cores_pct,
            )
        } else {
            (
                self.state.dc_min_parked_cores_pct,
                self.state.dc_max_parked_cores_pct,
            )
        };
        if req.min_parked_cores_pct.or(min).unwrap_or(0)
            > req.max_parked_cores_pct.or(max).unwrap_or(100)
        {
            return Err(PowerError::InvalidCoreParking);
        }
        self.set_processor_settings(
            ac,
            req.boost_mode,
            req.min_state,
            req.max_state,
            req.max_freq_mhz,
            req.min_parked_cores_pct,
        )?;
        let state = &mut self.state;
        if ac {
            state.ac_epp_percent = req.epp_percent.or(state.ac_epp_percent);
        } else {
            state.dc_epp_percent = req.epp_percent.or(state.dc_epp_percent);
        }
        if ac {
            state.ac_perf_inc_policy = req.perf_inc_policy.or(state.ac_perf_inc_policy);
        } else {
            state.dc_perf_inc_policy = req.perf_inc_policy.or(state.dc_perf_inc_policy);
        }
        if ac {
            state.ac_perf_dec_policy = req.perf_dec_policy.or(state.ac_perf_dec_policy);
        } else {
            state.dc_perf_dec_policy = req.perf_dec_policy.or(state.dc_perf_dec_policy);
        }
        if ac {
            state.ac_perf_inc_threshold_pct = req
                .perf_inc_threshold_pct
                .or(state.ac_perf_inc_threshold_pct);
        } else {
            state.dc_perf_inc_threshold_pct = req
                .perf_inc_threshold_pct
                .or(state.dc_perf_inc_threshold_pct);
        }
        if ac {
            state.ac_perf_dec_threshold_pct = req
                .perf_dec_threshold_pct
                .or(state.ac_perf_dec_threshold_pct);
        } else {
            state.dc_perf_dec_threshold_pct = req
                .perf_dec_threshold_pct
                .or(state.dc_perf_dec_threshold_pct);
        }
        if ac {
            state.ac_perf_inc_time = req.perf_inc_time.or(state.ac_perf_inc_time);
        } else {
            state.dc_perf_inc_time = req.perf_inc_time.or(state.dc_perf_inc_time);
        }
        if ac {
            state.ac_perf_dec_time = req.perf_dec_time.or(state.ac_perf_dec_time);
        } else {
            state.dc_perf_dec_time = req.perf_dec_time.or(state.dc_perf_dec_time);
        }
        if ac {
            state.ac_max_parked_cores_pct =
                req.max_parked_cores_pct.or(state.ac_max_parked_cores_pct);
        } else {
            state.dc_max_parked_cores_pct =
                req.max_parked_cores_pct.or(state.dc_max_parked_cores_pct);
        }
        if ac {
            state.ac_core_parking_inc_policy = req
                .core_parking_inc_policy
                .or(state.ac_core_parking_inc_policy);
        } else {
            state.dc_core_parking_inc_policy = req
                .core_parking_inc_policy
                .or(state.dc_core_parking_inc_policy);
        }
        if ac {
            state.ac_core_parking_dec_policy = req
                .core_parking_dec_policy
                .or(state.ac_core_parking_dec_policy);
        } else {
            state.dc_core_parking_dec_policy = req
                .core_parking_dec_policy
                .or(state.dc_core_parking_dec_policy);
        }
        Ok(processor_indices(req)
            .map(|(setting, index)| verified_readback(ac, setting, index, Some(index)))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overlay_does_not_change_the_plan() {
        let mut provider = MockPowerProvider::new();
        provider
            .set_power_mode(WindowsPowerMode::BestPerformance)
            .unwrap();
        assert_eq!(
            provider.read_state().unwrap().active_plan_guid,
            BALANCED_PLAN
        );
        provider.set_power_plan(HIGH_PERFORMANCE_PLAN).unwrap();
        assert!(!provider.state.overlay_supported_on_active_plan);
        assert!(provider.set_power_mode(WindowsPowerMode::Balanced).is_err());
        assert!(provider.set_power_plan("bad").is_err());
        assert_eq!(
            provider
                .state
                .available_plans
                .iter()
                .filter(|p| p.is_active)
                .count(),
            1
        );
    }
    #[test]
    fn indices_are_per_plan_and_source() {
        let mut p = MockPowerProvider::new();
        p.set_ac_online(false);
        let cfg = WindowsPowerConfig {
            boost_mode: Some(ProcessorBoostMode::Disabled),
            min_processor_state: Some(10),
            max_processor_state: Some(70),
            max_freq_mhz: Some(2800),
            min_parked_cores_pct: Some(60),
            power_mode: Some(WindowsPowerMode::BestPowerEfficiency),
            ..Default::default()
        };
        p.apply_windows_config(&cfg, false).unwrap();
        let state = p.read_state().unwrap();
        assert_eq!(state.dc_boost_mode, cfg.boost_mode);
        assert_eq!(state.ac_max_state, Some(100));
        assert_eq!(state.dc_max_state, Some(70));
        assert_eq!(state.dc_max_freq_mhz, Some(2800));
        assert_eq!(state.dc_min_parked_cores_pct, Some(60));
        assert_eq!(state.ac_max_freq_mhz, None);
        assert_eq!(state.ac_min_parked_cores_pct, None);
        assert!(
            p.set_processor_settings(false, None, Some(80), None, None, None)
                .is_err()
        );
        assert!(
            p.set_processor_settings(true, None, None, Some(101), None, None)
                .is_err()
        );
        p.set_power_plan(HIGH_PERFORMANCE_PLAN).unwrap();
        assert_eq!(p.state.dc_max_state, Some(100));
        assert!(!p.state.ac_online);
        p.set_power_plan(BALANCED_PLAN).unwrap();
        assert_eq!(p.state, state);
    }

    #[test]
    fn advanced_indices_are_verified_and_independent_by_power_source() {
        let mut power = MockPowerProvider::new();
        let config = WindowsPowerConfig {
            epp_percent: Some(30),
            dc_epp_percent: Some(80),
            perf_inc_policy: Some(PerfScalingPolicy::IdealAggressive),
            dc_core_parking_inc_policy: Some(CoreParkingPolicy::Rocket),
            ..Default::default()
        };
        let entries = power
            .apply_windows_config_with_readback(&config, false)
            .unwrap();
        assert_eq!(entries.len(), 4);
        assert!(
            entries
                .iter()
                .all(|entry| entry.status == ApplyParamStatus::Applied)
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry.name == "AC PERFEPP" && entry.actual == Some(30.))
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry.name == "DC PERFEPP" && entry.actual == Some(80.))
        );
        let after = power.read_state().unwrap();
        assert_eq!(after.ac_perf_inc_policy, config.perf_inc_policy);
        assert_eq!(
            after.dc_core_parking_inc_policy,
            config.dc_core_parking_inc_policy
        );

        let invalid = AdvancedProcessorPowerRequest {
            epp_percent: Some(35),
            perf_dec_policy: Some(PerfScalingPolicy::IdealAggressive),
            ..Default::default()
        };
        assert!(matches!(
            power.apply_advanced_processor_settings(false, &invalid),
            Err(PowerError::InvalidProcessorSetting("PERFDECPOL", 3))
        ));
        assert_eq!(power.read_state().unwrap(), after);
    }

    #[test]
    fn profile_processor_limits_are_independent_for_ac_and_dc() {
        let mut p = MockPowerProvider::new();
        let cfg = WindowsPowerConfig {
            max_freq_mhz: Some(0),
            dc_max_freq_mhz: Some(MIN_CPU_MAX_FREQ_MHZ),
            min_parked_cores_pct: Some(MAX_CORE_PARKING_PCT),
            dc_min_parked_cores_pct: Some(MIN_CORE_PARKING_PCT),
            ..Default::default()
        };
        p.apply_windows_config(&cfg, false).unwrap();
        p.set_processor_settings(false, None, None, None, Some(MAX_CPU_MAX_FREQ_MHZ), None)
            .unwrap();
        let state = p.read_state().unwrap();
        assert_eq!(state.ac_max_freq_mhz, Some(0));
        assert_eq!(state.dc_max_freq_mhz, Some(MAX_CPU_MAX_FREQ_MHZ));
        assert_eq!(state.ac_min_parked_cores_pct, Some(100));
        assert_eq!(state.dc_min_parked_cores_pct, Some(0));
    }

    #[test]
    fn rejects_invalid_limits_before_changing_plan_or_indices() {
        let mut p = MockPowerProvider::new();
        let before = p.read_state().unwrap();
        let mut cfg = WindowsPowerConfig {
            power_plan_guid: Some(HIGH_PERFORMANCE_PLAN.into()),
            max_freq_mhz: Some(3200),
            dc_max_freq_mhz: Some(MIN_CPU_MAX_FREQ_MHZ - 1),
            ..Default::default()
        };
        assert!(matches!(
            p.apply_windows_config(&cfg, true),
            Err(PowerError::InvalidMaxFrequency)
        ));
        cfg.dc_max_freq_mhz = Some(0);
        cfg.dc_min_parked_cores_pct = Some(MAX_CORE_PARKING_PCT + 1);
        assert!(matches!(
            p.apply_windows_config(&cfg, true),
            Err(PowerError::InvalidCoreParking)
        ));
        assert!(matches!(
            p.set_processor_settings(
                true,
                None,
                None,
                Some(90),
                Some(MAX_CPU_MAX_FREQ_MHZ + 1),
                None
            ),
            Err(PowerError::InvalidMaxFrequency)
        ));
        assert_eq!(p.read_state().unwrap(), before);
    }
    #[test]
    fn unsupported_mode_does_not_partially_update_indices() {
        let mut p = MockPowerProvider::new();
        p.set_power_plan(HIGH_PERFORMANCE_PLAN).unwrap();
        let before = p.read_state().unwrap();
        let cfg = WindowsPowerConfig {
            power_mode: Some(WindowsPowerMode::Balanced),
            max_processor_state: Some(50),
            ..Default::default()
        };
        assert!(p.apply_windows_config(&cfg, true).is_err());
        assert_eq!(before, p.read_state().unwrap());
    }

    #[test]
    fn incompatible_pair_is_rejected_before_changes() {
        let mut p = MockPowerProvider::new();
        let cfg = WindowsPowerConfig {
            power_plan_guid: Some(HIGH_PERFORMANCE_PLAN.into()),
            power_mode: Some(WindowsPowerMode::Balanced),
            ..Default::default()
        };
        assert!(p.apply_windows_config(&cfg, true).is_err());
        assert_eq!(p.state.active_plan_guid, BALANCED_PLAN);
    }

    #[test]
    fn custom_balanced_personality_plan_supports_overlay() {
        let oem_guid = "1ca707e5-02a5-45b8-9fa6-911f20ed938e";
        let mut p = MockPowerProvider::with_custom_balanced_plan(oem_guid, "Laptop");
        let cfg = WindowsPowerConfig {
            power_plan_guid: Some(oem_guid.into()),
            power_mode: Some(WindowsPowerMode::BestPowerEfficiency),
            ..Default::default()
        };
        p.apply_windows_config(&cfg, true).unwrap();
        let state = p.read_state().unwrap();
        assert_eq!(state.active_plan_guid, oem_guid);
        assert!(state.overlay_supported_on_active_plan);
        assert_eq!(
            state.active_power_mode,
            WindowsPowerMode::BestPowerEfficiency
        );
    }
}
