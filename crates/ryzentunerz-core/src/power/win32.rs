use super::*;
use std::{
    ffi::CStr,
    io,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, FreeLibrary, HMODULE, LocalFree},
        System::{
            LibraryLoader::{GetProcAddress, LoadLibraryW},
            Power::*,
        },
    },
    core::{GUID, w},
};

const NO_SUBGROUP: GUID = GUID::from_u128(0xfea3413e_7e05_4911_9a71_700331f1c294);
const PERSONALITY: GUID = GUID::from_u128(0x245d8541_3943_4422_b025_13a784f679b7);
const PERSONALITY_BALANCED: u32 = 2;

const PROCESSOR: GUID = GUID::from_u128(0x54533251_82be_4824_96c1_47b60b740d00);
const BOOST: GUID = GUID::from_u128(0xbe337238_0d82_4146_a960_4f3749d470c7);
const MIN: GUID = GUID::from_u128(0x893dee8e_2bef_41e0_89c6_b55d0929964c);
const MAX: GUID = GUID::from_u128(0xbc5038f7_23e0_4960_96da_33abaf5935ec);
const PROCFREQMAX: GUID = GUID::from_u128(0x75b0ae3f_bce0_45a7_8c89_c9611c25e100);
const CPMINCORES: GUID = GUID::from_u128(0x0cc5b647_c1df_4637_891a_dec35c318583);

const PERFEPP: GUID = GUID::from_u128(0x36687f9e_e3a5_4dbf_b1dc_15eb381c6863);
const PERFINCPOL: GUID = GUID::from_u128(0x465e1f50_b610_473a_ab58_00d1077dc418);
const PERFDECPOL: GUID = GUID::from_u128(0x40fbefc7_2e9d_4d25_a185_0cfd8574bac6);
const PERFINCTHRESH: GUID = GUID::from_u128(0x06cadf0e_64ed_448a_8927_ce7bf90eb35d);
const PERFDECTHRESH: GUID = GUID::from_u128(0x12a0ab44_fe28_4fa9_b3bd_4b64f44960a6);
const PERFINCTIME: GUID = GUID::from_u128(0x984cf492_3bed_4488_a8f9_4286c97bf5aa);
const PERFDECTIME: GUID = GUID::from_u128(0xd8edeb9b_95cf_4f95_a73c_b061973693c8);
const CPMAXCORES: GUID = GUID::from_u128(0xea062031_0e34_4ff1_9b6d_eb1059334028);
const CPINCPOL: GUID = GUID::from_u128(0xc7be0679_2817_4d69_9d02_519a537ed0c6);
const CPDECPOL: GUID = GUID::from_u128(0x71021b41_c749_4d21_be74_a00f335d582b);
const PERF_AUTONOMOUS: GUID = GUID::from_u128(0x8baa4a8a_14c6_4451_8e8b_14bdbd197537);

impl ProcessorSetting {
    fn guid(self) -> GUID {
        match self {
            Self::Boost => BOOST,
            Self::Min => MIN,
            Self::Max => MAX,
            Self::MaxFrequency => PROCFREQMAX,
            Self::MinUnparkedCores => CPMINCORES,
            Self::EnergyPreference => PERFEPP,
            Self::PerfIncreasePolicy => PERFINCPOL,
            Self::PerfDecreasePolicy => PERFDECPOL,
            Self::PerfIncreaseThreshold => PERFINCTHRESH,
            Self::PerfDecreaseThreshold => PERFDECTHRESH,
            Self::PerfIncreaseInterval => PERFINCTIME,
            Self::PerfDecreaseInterval => PERFDECTIME,
            Self::MaxUnparkedCores => CPMAXCORES,
            Self::ParkingIncreasePolicy => CPINCPOL,
            Self::ParkingDecreasePolicy => CPDECPOL,
        }
    }
}

pub(crate) fn battery_rate_mw() -> Option<i32> {
    let mut battery = SYSTEM_BATTERY_STATE::default();
    // The Windows output buffer holds a SYSTEM_BATTERY_STATE value.
    let status = unsafe {
        CallNtPowerInformation(
            SystemBatteryState,
            null(),
            0,
            (&raw mut battery).cast(),
            size_of::<SYSTEM_BATTERY_STATE>() as u32,
        )
    };
    (status == 0 && battery.BatteryPresent && battery.Rate != 0x8000_0000)
        .then_some(battery.Rate as i32)
}

fn guid_text(g: &GUID) -> String {
    let tail = u64::from_be_bytes(g.data4);
    format!(
        "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
        g.data1,
        g.data2,
        g.data3,
        tail >> 48,
        tail & 0xffff_ffff_ffff
    )
}

fn parse_guid(text: &str) -> Result<GUID, PowerError> {
    let invalid = || PowerError::InvalidPlan(text.to_owned());
    if text.len() != 36 {
        return Err(invalid());
    }
    let digits = text.replace('-', "");
    let g = GUID::from_u128(u128::from_str_radix(&digits, 16).map_err(|_| invalid())?);
    if !guid_text(&g).eq_ignore_ascii_case(text) {
        return Err(invalid());
    }
    Ok(g)
}

fn check(name: &'static str, code: u32) -> Result<(), PowerError> {
    if code == 0 {
        Ok(())
    } else {
        Err(PowerError::Windows(
            name,
            io::Error::from_raw_os_error(code as i32),
        ))
    }
}

fn active_plan() -> Result<GUID, PowerError> {
    let mut ptr = null_mut();
    unsafe {
        check(
            "PowerGetActiveScheme",
            PowerGetActiveScheme(null_mut(), &mut ptr),
        )?;
        if ptr.is_null() {
            return Err(PowerError::InvalidPlan("null GUID".into()));
        }
        let guid = *ptr;
        LocalFree(ptr.cast());
        Ok(guid)
    }
}

fn activate(plan: &GUID) -> Result<(), PowerError> {
    check("PowerSetActiveScheme", unsafe {
        PowerSetActiveScheme(null_mut(), plan)
    })
}

fn friendly_name(plan: &GUID) -> String {
    let mut size = 0;
    unsafe {
        let status = PowerReadFriendlyName(null_mut(), plan, null(), null(), null_mut(), &mut size);
        if !matches!(status, 0 | ERROR_MORE_DATA) || size < 2 {
            return guid_text(plan);
        }
        let mut name = vec![0u16; size.div_ceil(2) as usize];
        if PowerReadFriendlyName(
            null_mut(),
            plan,
            null(),
            null(),
            name.as_mut_ptr().cast(),
            &mut size,
        ) != 0
        {
            return guid_text(plan);
        }
        String::from_utf16_lossy(name.split(|&c| c == 0).next().unwrap_or_default())
    }
}

fn plans(active: &str) -> Result<Vec<WindowsPowerPlanInfo>, PowerError> {
    let mut plans = Vec::new();
    for index in 0.. {
        let mut plan = GUID::default();
        let mut size = size_of::<GUID>() as u32;
        let result = unsafe {
            PowerEnumerate(
                null_mut(),
                null(),
                null(),
                ACCESS_SCHEME,
                index,
                (&raw mut plan).cast(),
                &mut size,
            )
        };
        if result == ERROR_NO_MORE_ITEMS {
            break;
        }
        check("PowerEnumerate", result)?;
        let guid = guid_text(&plan);
        plans.push(WindowsPowerPlanInfo {
            is_active: guid == active,
            guid,
            name: friendly_name(&plan),
        });
    }
    Ok(plans)
}

fn read_setting(plan: &GUID, ac: bool, subgroup: &GUID, setting: &GUID) -> Option<u32> {
    let read = if ac {
        PowerReadACValueIndex
    } else {
        PowerReadDCValueIndex
    };
    let mut value = 0;
    let status = unsafe { read(null_mut(), plan, subgroup, setting, &mut value) };
    (status == 0).then_some(value)
}

fn read_index(plan: &GUID, ac: bool, setting: &GUID) -> Option<u32> {
    read_setting(plan, ac, &PROCESSOR, setting)
}

fn is_balanced_personality(personality: Option<u32>, plan_guid: &str) -> bool {
    match personality {
        Some(value) => value == PERSONALITY_BALANCED,
        None => plan_guid.eq_ignore_ascii_case(BALANCED_PLAN),
    }
}

fn plan_has_balanced_personality(plan: &GUID, ac: bool) -> bool {
    let value = read_setting(plan, ac, &NO_SUBGROUP, &PERSONALITY);
    is_balanced_personality(value, &guid_text(plan))
}

fn system_power_status() -> Result<SYSTEM_POWER_STATUS, PowerError> {
    let mut status = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
        return Err(PowerError::Windows(
            "GetSystemPowerStatus",
            io::Error::last_os_error(),
        ));
    }
    Ok(status)
}

fn percentage(plan: &GUID, ac: bool, setting: &GUID) -> Option<u8> {
    read_index(plan, ac, setting)
        .filter(|&value| value <= 100)
        .map(|value| value as u8)
}

const EFFICIENCY: u128 = 0x961cc777_2547_4f9d_8174_7d86181b8a7a;
const PERFORMANCE: u128 = 0xded574b5_45a0_4f42_8737_46345c09c238;

fn overlay_guid(mode: WindowsPowerMode) -> GUID {
    GUID::from_u128(match mode {
        WindowsPowerMode::BestPowerEfficiency => EFFICIENCY,
        WindowsPowerMode::Balanced => 0,
        WindowsPowerMode::BestPerformance => PERFORMANCE,
    })
}

struct Overlay(HMODULE);
impl Drop for Overlay {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.0);
        }
    }
}
impl Overlay {
    fn load() -> Option<Self> {
        let module = unsafe { LoadLibraryW(w!("powrprof.dll")) };
        if module.is_null() {
            None
        } else {
            Some(Self(module))
        }
    }
    fn query(&self, name: &CStr) -> Option<WindowsPowerMode> {
        // Both optional overlay getters take a caller-owned GUID, unlike PowerGetActiveScheme.
        let mut guid = GUID::default();
        unsafe {
            let address = GetProcAddress(self.0, name.as_ptr().cast())?;
            let get: unsafe extern "system" fn(*mut GUID) -> u32 = std::mem::transmute(address);
            if get(&mut guid) != 0 {
                return None;
            }
        }
        [
            WindowsPowerMode::BestPowerEfficiency,
            WindowsPowerMode::Balanced,
            WindowsPowerMode::BestPerformance,
        ]
        .into_iter()
        .find(|&mode| guid_text(&guid) == guid_text(&overlay_guid(mode)))
    }
    fn current(&self) -> Option<WindowsPowerMode> {
        self.query(c"PowerGetEffectiveOverlayScheme")
            .or_else(|| self.query(c"PowerGetActualOverlayScheme"))
    }
    fn set(&self, mode: WindowsPowerMode) -> Result<(), PowerError> {
        unsafe {
            let address = GetProcAddress(self.0, c"PowerSetActiveOverlayScheme".as_ptr().cast())
                .ok_or(PowerError::OverlayUnsupported)?;
            let set: unsafe extern "system" fn(*const GUID) -> u32 = std::mem::transmute(address);
            check("PowerSetActiveOverlayScheme", set(&overlay_guid(mode)))
        }
    }
}

#[derive(Default, Debug)]
pub struct Win32PowerProvider;
impl Win32PowerProvider {
    pub fn new() -> Self {
        Self
    }
}

impl PowerProvider for Win32PowerProvider {
    fn read_state(&self) -> Result<PowerState, PowerError> {
        let plan = active_plan()?;
        let guid = guid_text(&plan);
        let available = plans(&guid)?;
        let name = available
            .iter()
            .find(|p| p.is_active)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| friendly_name(&plan));
        let status = system_power_status()?;
        let ac_online = status.ACLineStatus == 1;
        let mode = Overlay::load().and_then(|overlay| overlay.current());
        let mut state = PowerState {
            overlay_supported_on_active_plan: plan_has_balanced_personality(&plan, ac_online)
                && mode.is_some(),
            active_power_mode: mode.unwrap_or_default(),
            active_plan_guid: guid,
            active_plan_name: name,
            available_plans: available,
            ac_online,
            battery_percent: (status.BatteryLifePercent <= 100 && status.BatteryFlag & 128 == 0)
                .then_some(status.BatteryLifePercent),
            energy_saver_active: status.SystemStatusFlag == 1,
            battery_rate_mw: battery_rate_mw(),
            ac_boost_mode: read_index(&plan, true, &BOOST).and_then(ProcessorBoostMode::from_index),
            dc_boost_mode: read_index(&plan, false, &BOOST)
                .and_then(ProcessorBoostMode::from_index),
            ac_min_state: percentage(&plan, true, &MIN),
            dc_min_state: percentage(&plan, false, &MIN),
            ac_max_state: percentage(&plan, true, &MAX),
            dc_max_state: percentage(&plan, false, &MAX),
            ac_max_freq_mhz: read_index(&plan, true, &PROCFREQMAX),
            dc_max_freq_mhz: read_index(&plan, false, &PROCFREQMAX),
            ac_min_parked_cores_pct: percentage(&plan, true, &CPMINCORES),
            dc_min_parked_cores_pct: percentage(&plan, false, &CPMINCORES),
            ac_epp_percent: percentage(&plan, true, &PERFEPP),
            dc_epp_percent: percentage(&plan, false, &PERFEPP),
            ac_perf_inc_policy: read_index(&plan, true, &PERFINCPOL)
                .and_then(PerfScalingPolicy::from_index),
            dc_perf_inc_policy: read_index(&plan, false, &PERFINCPOL)
                .and_then(PerfScalingPolicy::from_index),
            ac_perf_dec_policy: read_index(&plan, true, &PERFDECPOL)
                .and_then(PerfScalingPolicy::from_index)
                .filter(|policy| policy.to_index() <= 2),
            dc_perf_dec_policy: read_index(&plan, false, &PERFDECPOL)
                .and_then(PerfScalingPolicy::from_index)
                .filter(|policy| policy.to_index() <= 2),
            ac_perf_inc_threshold_pct: percentage(&plan, true, &PERFINCTHRESH),
            dc_perf_inc_threshold_pct: percentage(&plan, false, &PERFINCTHRESH),
            ac_perf_dec_threshold_pct: percentage(&plan, true, &PERFDECTHRESH),
            dc_perf_dec_threshold_pct: percentage(&plan, false, &PERFDECTHRESH),
            ac_perf_inc_time: read_index(&plan, true, &PERFINCTIME),
            dc_perf_inc_time: read_index(&plan, false, &PERFINCTIME),
            ac_perf_dec_time: read_index(&plan, true, &PERFDECTIME),
            dc_perf_dec_time: read_index(&plan, false, &PERFDECTIME),
            ac_max_parked_cores_pct: percentage(&plan, true, &CPMAXCORES),
            dc_max_parked_cores_pct: percentage(&plan, false, &CPMAXCORES),
            ac_core_parking_inc_policy: read_index(&plan, true, &CPINCPOL)
                .and_then(CoreParkingPolicy::from_index),
            dc_core_parking_inc_policy: read_index(&plan, false, &CPINCPOL)
                .and_then(CoreParkingPolicy::from_index),
            ac_core_parking_dec_policy: read_index(&plan, true, &CPDECPOL)
                .and_then(CoreParkingPolicy::from_index),
            dc_core_parking_dec_policy: read_index(&plan, false, &CPDECPOL)
                .and_then(CoreParkingPolicy::from_index),
            ..Default::default()
        };
        let autonomous =
            read_index(&plan, ac_online, &PERF_AUTONOMOUS).and_then(|index| match index {
                0 => Some(false),
                1 => Some(true),
                _ => None,
            });
        state.windows_capabilities = WindowsPowerCapabilities {
            epp: state.ac_epp_percent.is_some() || state.dc_epp_percent.is_some(),
            boost_mode: state.ac_boost_mode.is_some() || state.dc_boost_mode.is_some(),
            min_max_state: (state.ac_min_state.is_some() || state.dc_min_state.is_some()) && (state.ac_max_state.is_some() || state.dc_max_state.is_some()),
            max_freq: state.ac_max_freq_mhz.is_some() || state.dc_max_freq_mhz.is_some(),
            core_parking_min: state.ac_min_parked_cores_pct.is_some() || state.dc_min_parked_cores_pct.is_some(),
            core_parking_max: state.ac_max_parked_cores_pct.is_some() || state.dc_max_parked_cores_pct.is_some(),
            core_parking_policies: (state.ac_core_parking_inc_policy.is_some() || state.dc_core_parking_inc_policy.is_some()) && (state.ac_core_parking_dec_policy.is_some() || state.dc_core_parking_dec_policy.is_some()),
            perf_policies: (state.ac_perf_inc_policy.is_some() || state.dc_perf_inc_policy.is_some()) && (state.ac_perf_dec_policy.is_some() || state.dc_perf_dec_policy.is_some()),
            perf_thresholds: (state.ac_perf_inc_threshold_pct.is_some() || state.dc_perf_inc_threshold_pct.is_some()) && (state.ac_perf_dec_threshold_pct.is_some() || state.dc_perf_dec_threshold_pct.is_some()),
            perf_intervals: (state.ac_perf_inc_time.is_some() || state.dc_perf_inc_time.is_some()) && (state.ac_perf_dec_time.is_some() || state.dc_perf_dec_time.is_some()),
            autonomous_cppc_enabled: autonomous,
            cppc_explanation: match autonomous {
                Some(true) => "Autonomous CPPC is enabled on the active power source. Hardware selects performance within Windows policy.",
                Some(false) => "Autonomous CPPC is disabled on the active power source.",
                None => "The active plan does not expose autonomous CPPC status for this power source.",
            }.into(),
        };
        Ok(state)
    }

    fn plan_supports_overlay(&self, guid: &str, ac_online: bool) -> bool {
        parse_guid(guid).is_ok_and(|plan| plan_has_balanced_personality(&plan, ac_online))
    }

    fn set_power_mode(&mut self, mode: WindowsPowerMode) -> Result<(), PowerError> {
        let plan = active_plan()?;
        let ac_online = system_power_status()
            .map(|s| s.ACLineStatus == 1)
            .unwrap_or(true);
        if !plan_has_balanced_personality(&plan, ac_online) {
            return Err(PowerError::OverlayUnsupported);
        }
        Overlay::load()
            .ok_or(PowerError::OverlayUnsupported)?
            .set(mode)
    }
    fn set_power_plan(&mut self, guid: &str) -> Result<(), PowerError> {
        activate(&parse_guid(guid)?)
    }
    fn set_processor_settings(
        &mut self,
        ac: bool,
        boost_mode: Option<ProcessorBoostMode>,
        min_state: Option<u8>,
        max_state: Option<u8>,
        max_freq_mhz: Option<u32>,
        min_parked_cores_pct: Option<u8>,
    ) -> Result<(), PowerError> {
        let req = AdvancedProcessorPowerRequest {
            boost_mode,
            min_state,
            max_state,
            max_freq_mhz,
            min_parked_cores_pct,
            ..Default::default()
        };
        let entries = self.apply_advanced_processor_settings(ac, &req)?;
        if let Some(entry) = entries.iter().find(|entry| {
            matches!(
                entry.status,
                ApplyParamStatus::Unsupported | ApplyParamStatus::Failed
            )
        }) {
            return Err(PowerError::ProcessorUpdate(
                entry.name.clone(),
                entry.detail.clone().unwrap_or_default(),
            ));
        }
        Ok(())
    }

    fn apply_advanced_processor_settings(
        &mut self,
        ac: bool,
        req: &AdvancedProcessorPowerRequest,
    ) -> Result<Vec<ParamReadback>, PowerError> {
        validate_advanced_request(req)?;
        if processor_indices(req).next().is_none() {
            return Ok(Vec::new());
        }
        let plan = active_plan()?;
        if req.min_state.is_some() || req.max_state.is_some() {
            validate(
                req.min_state.or_else(|| percentage(&plan, ac, &MIN)),
                req.max_state.or_else(|| percentage(&plan, ac, &MAX)),
            )?;
        }
        if req.min_parked_cores_pct.is_some() || req.max_parked_cores_pct.is_some() {
            let min = req
                .min_parked_cores_pct
                .or_else(|| percentage(&plan, ac, &CPMINCORES));
            let max = req
                .max_parked_cores_pct
                .or_else(|| percentage(&plan, ac, &CPMAXCORES));
            if min.unwrap_or(0) > max.unwrap_or(100) {
                return Err(PowerError::InvalidCoreParking);
            }
        }

        let write = if ac {
            PowerWriteACValueIndex
        } else {
            PowerWriteDCValueIndex
        };
        let mut entries = Vec::new();
        let mut written = Vec::new();
        for (setting, requested) in processor_indices(req) {
            let guid = setting.guid();
            let Some(previous) = read_index(&plan, ac, &guid) else {
                entries.push(readback(ac, setting, requested, None, ApplyParamStatus::Unsupported,
                    Some("The active plan does not expose this setting for the requested power source".into())));
                continue;
            };
            if requested == previous {
                entries.push(verified_readback(ac, setting, requested, Some(previous)));
                continue;
            }
            let status = unsafe { write(null_mut(), &plan, &PROCESSOR, &guid, requested) };
            if let Err(err) = check("PowerWriteValueIndex", status) {
                entries.push(readback(
                    ac,
                    setting,
                    requested,
                    Some(previous),
                    ApplyParamStatus::Failed,
                    Some(err.to_string()),
                ));
            } else {
                written.push((setting, requested, previous));
            }
        }
        if written.is_empty() {
            return Ok(entries);
        }
        let activate_result = active_plan().and_then(|active| {
            if guid_text(&active) == guid_text(&plan) {
                activate(&plan)
            } else {
                Err(PowerError::ProcessorUpdate(
                    "power_plan".into(),
                    "Active power plan changed during processor update".into(),
                ))
            }
        });
        if let Err(err) = activate_result {
            for (setting, requested, previous) in written {
                let guid = setting.guid();
                let rollback = unsafe { write(null_mut(), &plan, &PROCESSOR, &guid, previous) };
                let detail = if rollback == 0 {
                    err.to_string()
                } else {
                    format!("{err}. Restoring the previous index returned Windows error {rollback}")
                };
                entries.push(readback(
                    ac,
                    setting,
                    requested,
                    read_index(&plan, ac, &guid),
                    ApplyParamStatus::Failed,
                    Some(detail),
                ));
            }
            return Ok(entries);
        }
        for (setting, requested, _) in written {
            entries.push(verified_readback(
                ac,
                setting,
                requested,
                read_index(&plan, ac, &setting.guid()),
            ));
        }
        Ok(entries)
    }
}

/// Restore indices still owned by adaptive tuning, including on a plan that is no longer active.
pub(crate) fn restore_adaptive_indices(
    plan: &str,
    ac: bool,
    original: &AdvancedProcessorPowerRequest,
    applied: &AdvancedProcessorPowerRequest,
) -> Result<(), PowerError> {
    let plan = parse_guid(plan)?;
    let write = if ac {
        PowerWriteACValueIndex
    } else {
        PowerWriteDCValueIndex
    };
    let entries = [
        (
            PERFEPP,
            original.epp_percent.map(u32::from),
            applied.epp_percent.map(u32::from),
        ),
        (
            BOOST,
            original.boost_mode.map(ProcessorBoostMode::to_index),
            applied.boost_mode.map(ProcessorBoostMode::to_index),
        ),
    ];
    let mut changed = false;
    let mut failure = Ok(());
    for (guid, original, applied) in entries {
        if let (Some(original), Some(applied)) = (original, applied)
            && original != applied
            && read_index(&plan, ac, &guid) == Some(applied)
        {
            match check("Restore adaptive processor setting", unsafe {
                write(null_mut(), &plan, &PROCESSOR, &guid, original)
            }) {
                Ok(()) => changed = true,
                Err(err) => failure = Err(err),
            }
        }
    }
    if changed && guid_text(&active_plan()?) == guid_text(&plan) {
        activate(&plan)?;
    }
    failure
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plan_and_overlay_guid_formats() {
        assert_eq!(
            guid_text(&parse_guid(BALANCED_PLAN).unwrap()),
            BALANCED_PLAN
        );
        assert!(parse_guid("xxx").is_err());
        assert_eq!(
            guid_text(&overlay_guid(WindowsPowerMode::BestPerformance)),
            "ded574b5-45a0-4f42-8737-46345c09c238"
        );
        assert_eq!(
            guid_text(&overlay_guid(WindowsPowerMode::BestPowerEfficiency)),
            "961cc777-2547-4f9d-8174-7d86181b8a7a"
        );
        assert_eq!(
            guid_text(&overlay_guid(WindowsPowerMode::Balanced)),
            "00000000-0000-0000-0000-000000000000"
        );
        assert_eq!(
            guid_text(&NO_SUBGROUP),
            "fea3413e-7e05-4911-9a71-700331f1c294"
        );
        assert_eq!(
            guid_text(&PERSONALITY),
            "245d8541-3943-4422-b025-13a784f679b7"
        );
        assert_eq!(
            guid_text(&PROCFREQMAX),
            "75b0ae3f-bce0-45a7-8c89-c9611c25e100"
        );
        assert_eq!(
            guid_text(&CPMINCORES),
            "0cc5b647-c1df-4637-891a-dec35c318583"
        );
    }

    #[test]
    fn balanced_personality_determines_overlay_support() {
        assert!(is_balanced_personality(
            Some(2),
            "1ca707e5-02a5-45b8-9fa6-911f20ed938e"
        ));
        assert!(!is_balanced_personality(
            Some(1),
            "ce9fa8b3-8e9e-42db-b4e1-e6297f6cdd7e"
        ));
        assert!(!is_balanced_personality(Some(0), BALANCED_PLAN));
        assert!(is_balanced_personality(None, BALANCED_PLAN));
        assert!(!is_balanced_personality(None, HIGH_PERFORMANCE_PLAN));
    }
}
