use ryzentunerz_common::{
    MAX_CORE_PARKING_PCT, MAX_CPU_MAX_FREQ_MHZ, MIN_CORE_PARKING_PCT, MIN_CPU_MAX_FREQ_MHZ,
    PowerState, ProcessorBoostMode, WindowsPowerConfig, WindowsPowerMode, WindowsPowerPlanInfo,
};
use thiserror::Error;

#[cfg(windows)]
mod win32;
#[cfg(windows)]
pub use win32::Win32PowerProvider;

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
    #[error("Minimum unparked cores must be in {MIN_CORE_PARKING_PCT}..={MAX_CORE_PARKING_PCT}%")]
    InvalidCoreParking,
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

    fn apply_windows_config(
        &mut self,
        cfg: &WindowsPowerConfig,
        ac_online: bool,
    ) -> Result<(), PowerError> {
        validate(cfg.min_processor_state, cfg.max_processor_state)?;
        validate(cfg.dc_min_processor_state, cfg.dc_max_processor_state)?;
        validate_processor_limits(cfg.max_freq_mhz, cfg.min_parked_cores_pct)?;
        validate_processor_limits(cfg.dc_max_freq_mhz, cfg.dc_min_parked_cores_pct)?;
        if let Some(guid) = cfg.power_plan_guid.as_deref() {
            if cfg.power_mode.is_some() && !self.plan_supports_overlay(guid, ac_online) {
                return Err(PowerError::OverlayUnsupported);
            }
            self.set_power_plan(guid)?;
        }
        let has_dc_fields = cfg.dc_boost_mode.is_some()
            || cfg.dc_min_processor_state.is_some()
            || cfg.dc_max_processor_state.is_some()
            || cfg.dc_max_freq_mhz.is_some()
            || cfg.dc_min_parked_cores_pct.is_some();
        let has_ac_fields = cfg.boost_mode.is_some()
            || cfg.min_processor_state.is_some()
            || cfg.max_processor_state.is_some()
            || cfg.max_freq_mhz.is_some()
            || cfg.min_parked_cores_pct.is_some();

        if has_ac_fields || has_dc_fields {
            // Avoid writing indices if the requested overlay cannot be applied.
            if cfg.power_mode.is_some() && !self.read_state()?.overlay_supported_on_active_plan {
                return Err(PowerError::OverlayUnsupported);
            }
            if has_ac_fields {
                self.set_processor_settings(
                    has_dc_fields || ac_online,
                    cfg.boost_mode,
                    cfg.min_processor_state,
                    cfg.max_processor_state,
                    cfg.max_freq_mhz,
                    cfg.min_parked_cores_pct,
                )?;
            }
            if has_dc_fields {
                self.set_processor_settings(
                    false,
                    cfg.dc_boost_mode,
                    cfg.dc_min_processor_state,
                    cfg.dc_max_processor_state,
                    cfg.dc_max_freq_mhz,
                    cfg.dc_min_parked_cores_pct,
                )?;
            }
        }
        // Reactivating a plan after writing indices can reset its overlay.
        if let Some(mode) = cfg.power_mode {
            self.set_power_mode(mode)?;
        }
        Ok(())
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
