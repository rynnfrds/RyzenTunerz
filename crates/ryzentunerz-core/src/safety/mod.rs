use crate::{
    backend::{BackendError, HardwareBackend, TuningParamCommand},
    power::{PowerError, validate_windows_config},
};
use ryzentunerz_common::{
    ApplyParamStatus, Capabilities, CpuPowerHint, HardwareInfo, MAX_CO_ALL_CORE, MAX_FCLK_MHZ,
    MAX_GFXCLK_MHZ, MAX_IGPU_CLOCK_MHZ, MAX_SKIN_TEMP_C, MAX_TIME_CONSTANT_S, MAX_VRM_CURRENT_MA,
    MIN_CO_ALL_CORE, MIN_FCLK_MHZ, MIN_GFXCLK_MHZ, MIN_IGPU_CLOCK_MHZ, MIN_POWER_LIMIT_MW,
    MIN_SKIN_TEMP_C, MIN_TCTL_TEMP_C, MIN_TIME_CONSTANT_S, MIN_VRM_CURRENT_MA, OemSnapshot,
    OemSnapshotSource, ParamReadback, RequestedVsActual, RyzenFamily, TuningParams, UserConsent,
    WindowsPowerConfig,
};
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SafetyError {
    #[error("{name} must be within {min}..={max}, got {value}")]
    OutOfRange {
        name: &'static str,
        min: i64,
        max: i64,
        value: i64,
    },
    #[error("Power limits must satisfy STAPM <= slow PPT <= fast PPT")]
    InvalidHierarchy,
    #[error(
        "Cannot verify STAPM <= slow PPT <= fast PPT because firmware readback is missing a peer limit"
    )]
    UnverifiedHierarchy,
    #[error("OEM snapshot does not match this CPU")]
    SnapshotMismatch,
    #[error("Backend CPU family does not match detected hardware")]
    FamilyMismatch,
    #[error(transparent)]
    Backend(#[from] BackendError),
    #[error(transparent)]
    ProcessorPower(#[from] PowerError),
}

pub(crate) fn validate_windows_power(
    settings: &WindowsPowerConfig,
    ac_online: bool,
) -> Result<(), SafetyError> {
    Ok(validate_windows_config(settings, ac_online)?)
}

fn bound(name: &'static str, value: i64, min: i64, max: i64) -> Result<(), SafetyError> {
    if !(min..=max).contains(&value) {
        return Err(SafetyError::OutOfRange {
            name,
            min,
            max,
            value,
        });
    }
    Ok(())
}

pub fn encode_coall(offset: i32) -> Result<u32, SafetyError> {
    bound(
        "co_all_core",
        offset.into(),
        MIN_CO_ALL_CORE.into(),
        MAX_CO_ALL_CORE.into(),
    )?;
    Ok(if offset == 0 {
        0
    } else {
        0x10_0000u32 - (-offset) as u32
    })
}

fn hierarchy(stapm: Option<u32>, slow: Option<u32>, fast: Option<u32>) -> Result<(), SafetyError> {
    let mut prev = 0;
    for limit in [stapm, slow, fast].into_iter().flatten() {
        if limit < prev {
            return Err(SafetyError::InvalidHierarchy);
        }
        prev = limit;
    }
    Ok(())
}

struct Request {
    name: &'static str,
    unit: &'static str,
    value: f64,
    cmd: TuningParamCommand,
    supported: bool,
    consented: bool,
    read: Option<fn(&TuningParams) -> Option<f64>>,
}

impl Request {
    fn transition_preserves_pair(
        old_a: Option<u32>,
        new_a: Option<u32>,
        old_b: Option<u32>,
        new_b: Option<u32>,
    ) -> bool {
        let violation = |lower: Option<u32>, upper: Option<u32>| {
            lower
                .zip(upper)
                .map_or(0, |(lower, upper)| lower.saturating_sub(upper))
        };
        violation(new_a, new_b) <= violation(old_a, old_b)
    }

    fn fits_limits(&self, current: &TuningParams) -> bool {
        use TuningParamCommand::*;
        let (stapm, slow, fast) = (
            current.stapm_limit_mw,
            current.slow_limit_mw,
            current.fast_limit_mw,
        );
        match self.cmd {
            StapmLimitMw(v) => {
                let new = Some(v);
                Self::transition_preserves_pair(stapm, new, slow, slow)
                    && Self::transition_preserves_pair(stapm, new, fast, fast)
            }
            SlowLimitMw(v) => {
                let new = Some(v);
                Self::transition_preserves_pair(stapm, stapm, slow, new)
                    && Self::transition_preserves_pair(slow, new, fast, fast)
            }
            FastLimitMw(v) => {
                let new = Some(v);
                Self::transition_preserves_pair(stapm, stapm, fast, new)
                    && Self::transition_preserves_pair(slow, slow, fast, new)
            }
            _ => true,
        }
    }

    fn matches(&self, value: f64) -> bool {
        let tolerance = match self.unit {
            "mW" => 100.,
            "mA" => 1000.,
            "°C" => 1.,
            _ => 0.,
        };
        (self.value - value).abs() <= tolerance
    }
}

fn hint_value(h: CpuPowerHint) -> f64 {
    match h {
        CpuPowerHint::PowerSaving => 0.,
        CpuPowerHint::MaxPerformance => 1.,
    }
}

// Build the complete, bounds-checked list before the first write. Both validation
// warnings and execution use this list so their capability and consent gates agree.
fn requests(
    p: &TuningParams,
    info: &HardwareInfo,
    c: &Capabilities,
    consent: &UserConsent,
) -> Result<Vec<Request>, SafetyError> {
    use TuningParamCommand::*;
    let mut result = Vec::new();
    let ppt = info.family.max_safe_ppt_mw();
    let tctl_max = info.family.max_safe_tctl_temp_c();
    macro_rules! add {
        ($field:ident,$unit:literal,$min:expr,$max:expr,$cmd:ident,$cap:ident,$allowed:expr) => {
            add!(
                $field,
                $unit,
                $min,
                $max,
                $cmd,
                c.$cap,
                $allowed,
                Some(|a| a.$field.map(f64::from))
            );
        };
        ($field:ident,$unit:literal,$min:expr,$max:expr,$cmd:ident,$supported:expr,$allowed:expr,$read:expr) => {
            if let Some(v) = p.$field {
                bound(
                    stringify!($field),
                    v.into(),
                    i64::from($min),
                    i64::from($max),
                )?;
                result.push(Request {
                    name: stringify!($field),
                    unit: $unit,
                    value: v.into(),
                    cmd: $cmd(v),
                    supported: $supported,
                    consented: $allowed,
                    read: $read,
                });
            }
        };
    }
    add!(
        stapm_limit_mw,
        "mW",
        i64::from(MIN_POWER_LIMIT_MW),
        info.family.max_safe_stapm_mw(),
        StapmLimitMw,
        stapm_limit,
        true
    );
    add!(
        slow_limit_mw,
        "mW",
        i64::from(MIN_POWER_LIMIT_MW),
        ppt,
        SlowLimitMw,
        slow_limit,
        true
    );
    add!(
        fast_limit_mw,
        "mW",
        i64::from(MIN_POWER_LIMIT_MW),
        ppt,
        FastLimitMw,
        fast_limit,
        true
    );
    hierarchy(p.stapm_limit_mw, p.slow_limit_mw, p.fast_limit_mw)?;
    add!(
        tctl_temp_c,
        "°C",
        i64::from(MIN_TCTL_TEMP_C),
        tctl_max,
        TctlTempC,
        tctl_temp,
        true
    );
    add!(
        stapm_time_s,
        "s",
        i64::from(MIN_TIME_CONSTANT_S),
        MAX_TIME_CONSTANT_S,
        StapmTimeS,
        stapm_time,
        true
    );
    add!(
        slow_time_s,
        "s",
        i64::from(MIN_TIME_CONSTANT_S),
        MAX_TIME_CONSTANT_S,
        SlowTimeS,
        slow_time,
        true
    );
    add!(
        igpu_clock_mhz,
        "MHz",
        i64::from(MIN_IGPU_CLOCK_MHZ),
        MAX_IGPU_CLOCK_MHZ,
        GfxClkMhz,
        igpu_clock,
        consent.igpu_clock_accepted
    );
    add!(
        vrm_current_ma,
        "mA",
        MIN_VRM_CURRENT_MA,
        MAX_VRM_CURRENT_MA,
        VrmCurrentMa,
        c.vrm_current_limits,
        true,
        Some(|a| a.vrm_current_ma.map(f64::from))
    );
    add!(
        vrmmax_current_ma,
        "mA",
        MIN_VRM_CURRENT_MA,
        MAX_VRM_CURRENT_MA,
        VrmMaxCurrentMa,
        c.vrm_current_limits,
        true,
        Some(|a| a.vrmmax_current_ma.map(f64::from))
    );
    add!(
        vrmsoc_current_ma,
        "mA",
        MIN_VRM_CURRENT_MA,
        MAX_VRM_CURRENT_MA,
        VrmSocCurrentMa,
        c.vrm_current_limits,
        true,
        Some(|a| a.vrmsoc_current_ma.map(f64::from))
    );
    add!(
        vrmsocmax_current_ma,
        "mA",
        MIN_VRM_CURRENT_MA,
        MAX_VRM_CURRENT_MA,
        VrmSocMaxCurrentMa,
        c.vrm_current_limits,
        true,
        Some(|a| a.vrmsocmax_current_ma.map(f64::from))
    );
    add!(
        apu_skin_temp_c,
        "°C",
        MIN_SKIN_TEMP_C,
        MAX_SKIN_TEMP_C,
        ApuSkinTempC,
        c.skin_temp_limits && info.family != RyzenFamily::StrixPoint,
        true,
        Some(|a| a.apu_skin_temp_c.map(f64::from))
    );
    add!(
        dgpu_skin_temp_c,
        "°C",
        MIN_SKIN_TEMP_C,
        MAX_SKIN_TEMP_C,
        DgpuSkinTempC,
        c.skin_temp_limits,
        true,
        Some(|a| a.dgpu_skin_temp_c.map(f64::from))
    );
    add!(
        min_gfxclk_mhz,
        "MHz",
        MIN_GFXCLK_MHZ,
        MAX_GFXCLK_MHZ,
        MinGfxClkMhz,
        c.igpu_clock_range,
        consent.igpu_clock_accepted,
        None
    );
    add!(
        max_gfxclk_mhz,
        "MHz",
        MIN_GFXCLK_MHZ,
        MAX_GFXCLK_MHZ,
        MaxGfxClkMhz,
        c.igpu_clock_range,
        consent.igpu_clock_accepted,
        None
    );
    add!(
        min_fclk_mhz,
        "MHz",
        MIN_FCLK_MHZ,
        MAX_FCLK_MHZ,
        MinFclkMhz,
        c.fclk_clock_range,
        consent.igpu_clock_accepted,
        None
    );
    add!(
        max_fclk_mhz,
        "MHz",
        MIN_FCLK_MHZ,
        MAX_FCLK_MHZ,
        MaxFclkMhz,
        c.fclk_clock_range,
        consent.igpu_clock_accepted,
        None
    );
    if let Some(offset) = p.co_all_core {
        result.push(Request {
            name: "co_all_core",
            unit: "steps",
            value: offset.into(),
            cmd: CoAllCoreEncoded(encode_coall(offset)?),
            supported: c.curve_optimizer_all_core,
            consented: consent.curve_optimizer_accepted,
            read: Some(|a| a.co_all_core.map(f64::from)),
        });
    }
    if let Some(hint) = p.cpu_boost_hint {
        let (cmd, supported) = match hint {
            CpuPowerHint::PowerSaving => (PowerSaving, c.power_saving_hint),
            CpuPowerHint::MaxPerformance => (MaxPerformance, c.max_performance_hint),
        };
        result.push(Request {
            name: "cpu_boost_hint",
            unit: "",
            value: hint_value(hint),
            cmd,
            supported,
            consented: true,
            read: Some(|a| a.cpu_boost_hint.map(hint_value)),
        });
    }
    Ok(result)
}

fn warnings(requests: &[Request]) -> Vec<String> {
    requests
        .iter()
        .filter_map(|r| {
            if !r.supported {
                Some(format!("{} unsupported on this backend", r.name))
            } else if !r.consented {
                Some(format!("{} requires explicit consent", r.name))
            } else {
                None
            }
        })
        .collect()
}

pub fn validate_tuning_params(
    params: &TuningParams,
    info: &HardwareInfo,
    caps: &Capabilities,
    consent: &UserConsent,
) -> Result<Vec<String>, SafetyError> {
    Ok(warnings(&requests(params, info, caps, consent)?))
}

fn now() -> std::time::Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

fn limits(backend: &mut dyn HardwareBackend) -> Result<TuningParams, BackendError> {
    backend.refresh_table()?;
    backend.read_current_limits()
}

pub fn capture_oem_snapshot(
    backend: &mut dyn HardwareBackend,
    info: &HardwareInfo,
    win_power: WindowsPowerConfig,
) -> OemSnapshot {
    let actual = limits(backend)
        .ok()
        .map(|mut p| {
            // Some PM tables report zero or a value outside the writable range.
            // Keep the usable OEM limits so those readings don't invalidate the snapshot.
            let caps = crate::hardware::hardware_capabilities(info.family);
            let current = |value: Option<u32>| {
                value.filter(|v| {
                    caps.vrm_current_limits && (MIN_VRM_CURRENT_MA..=MAX_VRM_CURRENT_MA).contains(v)
                })
            };
            let temperature = |value: Option<u32>| {
                value.filter(|v| {
                    caps.skin_temp_limits && (MIN_SKIN_TEMP_C..=MAX_SKIN_TEMP_C).contains(v)
                })
            };
            p.vrm_current_ma = current(p.vrm_current_ma);
            p.vrmmax_current_ma = current(p.vrmmax_current_ma);
            p.vrmsoc_current_ma = current(p.vrmsoc_current_ma);
            p.vrmsocmax_current_ma = current(p.vrmsocmax_current_ma);
            p.tctl_temp_c = p
                .tctl_temp_c
                .filter(|v| (MIN_TCTL_TEMP_C..=info.family.max_safe_tctl_temp_c()).contains(v));
            p.apu_skin_temp_c =
                temperature(p.apu_skin_temp_c).filter(|_| info.family != RyzenFamily::StrixPoint);
            p.dgpu_skin_temp_c = temperature(p.dgpu_skin_temp_c);
            p
        })
        .filter(|p| {
            backend.family() == info.family
                && p.stapm_limit_mw.is_some()
                && p.fast_limit_mw.is_some()
                && p.slow_limit_mw.is_some()
                && validate_tuning_params(
                    p,
                    info,
                    &Capabilities::default(),
                    &UserConsent::default(),
                )
                .is_ok()
        });
    let verified = actual.is_some();
    let tuning = actual.unwrap_or_else(|| {
        let baseline = Some(info.family.conservative_baseline_mw(&info.brand_name));
        TuningParams {
            stapm_limit_mw: baseline,
            slow_limit_mw: baseline,
            fast_limit_mw: baseline,
            ..Default::default()
        }
    });
    OemSnapshot {
        captured_at_unix_s: now().as_secs(),
        cpu_brand: info.brand_name.clone(),
        family: info.family,
        source: if verified {
            OemSnapshotSource::HardwarePmTable
        } else {
            OemSnapshotSource::FamilyRatedFallback
        },
        tuning,
        windows_power: win_power,
        verified,
    }
}

fn rejection_status(error: &BackendError) -> ApplyParamStatus {
    use ApplyParamStatus::*;
    match error {
        BackendError::SmuRejected => RejectedByFirmware,
        BackendError::SmuUnsupported | BackendError::FamUnsupported => Unsupported,
        _ => Failed,
    }
}

pub fn apply_safe_tuning(
    backend: &mut dyn HardwareBackend,
    profile_id: &str,
    params: &TuningParams,
    info: &HardwareInfo,
    caps: &Capabilities,
    consent: &UserConsent,
) -> Result<RequestedVsActual, SafetyError> {
    use ApplyParamStatus::*;
    let mut pending = requests(params, info, caps, consent)?;
    if backend.family() != info.family && backend.status().available {
        return Err(SafetyError::FamilyMismatch);
    }
    let mut report = RequestedVsActual {
        applied_at_unix_ms: now().as_millis() as u64,
        profile_id: profile_id.into(),
        warnings: warnings(&pending),
        ..Default::default()
    };
    let mut required_power_limits = (false, false, false);
    if pending.iter().any(|r| r.supported && r.unit == "mW") {
        let before = limits(backend)?;
        let req_stapm = params.stapm_limit_mw.filter(|_| caps.stapm_limit);
        let req_slow = params.slow_limit_mw.filter(|_| caps.slow_limit);
        let req_fast = params.fast_limit_mw.filter(|_| caps.fast_limit);
        let eff_stapm = req_stapm.or(before.stapm_limit_mw);
        let eff_slow = req_slow.or(before.slow_limit_mw);
        let eff_fast = req_fast.or(before.fast_limit_mw);
        let need_stapm = caps.stapm_limit && (req_slow.is_some() || req_fast.is_some());
        let need_slow = caps.slow_limit && (req_stapm.is_some() || req_fast.is_some());
        let need_fast = caps.fast_limit && (req_stapm.is_some() || req_slow.is_some());
        required_power_limits = (need_stapm, need_slow, need_fast);
        if (need_stapm && eff_stapm.is_none())
            || (need_slow && eff_slow.is_none())
            || (need_fast && eff_fast.is_none())
        {
            return Err(SafetyError::UnverifiedHierarchy);
        }
        // Partial profiles must also respect unchanged limits.
        hierarchy(eff_stapm, eff_slow, eff_fast)?;
        // Raise upper limits first, lower sustained power first.
        pending.sort_by_key(|r| {
            if r.unit != "mW" {
                return 4;
            }
            let rank = match r.cmd {
                TuningParamCommand::FastLimitMw(_) => 0,
                TuningParamCommand::SlowLimitMw(_) => 1,
                _ => 2,
            };
            if r.read
                .and_then(|read| read(&before))
                .is_some_and(|v| r.value > v)
            {
                rank
            } else {
                3
            }
        });
    }
    let mut attempted = false;
    for r in &pending {
        let mut entry = ParamReadback {
            name: r.name.into(),
            requested: Some(r.value),
            actual: None,
            unit: r.unit.into(),
            status: NotVerified,
            detail: None,
        };
        if !r.supported {
            entry.status = Unsupported;
        } else if !r.consented {
            entry.status = SkippedNoConsent;
        } else {
            if r.unit == "mW" {
                // Previous writes can change a peer limit or be rejected by firmware.
                // Validate every power write against the latest PM table readback.
                let before = match limits(backend) {
                    Ok(actual) => actual,
                    Err(error) => {
                        let reason = format!("Cannot verify current firmware limits: {error}");
                        entry.status = Failed;
                        report.warnings.push(format!("{}: {reason}", r.name));
                        entry.detail = Some(reason);
                        report.entries.push(entry);
                        continue;
                    }
                };
                use TuningParamCommand::*;
                let missing_required = (required_power_limits.0
                    && !matches!(r.cmd, StapmLimitMw(_))
                    && before.stapm_limit_mw.is_none())
                    || (required_power_limits.1
                        && !matches!(r.cmd, SlowLimitMw(_))
                        && before.slow_limit_mw.is_none())
                    || (required_power_limits.2
                        && !matches!(r.cmd, FastLimitMw(_))
                        && before.fast_limit_mw.is_none());
                let reason = if missing_required {
                    Some("Cannot verify required peer power limits".to_owned())
                } else if !r.fits_limits(&before) {
                    Some("Conflicts with current firmware limits".to_owned())
                } else {
                    None
                };
                if let Some(reason) = reason {
                    entry.status = Failed;
                    report.warnings.push(format!("{}: {reason}", r.name));
                    entry.detail = Some(reason);
                    report.entries.push(entry);
                    continue;
                }
            }
            attempted = true;
            match backend.apply_param(r.cmd) {
                Ok(()) => {
                    if r.read.is_none() {
                        entry.detail = Some("No PM readback for this setting".into());
                    }
                }
                Err(e) => {
                    entry.status = rejection_status(&e);
                    entry.detail = Some(e.to_string());
                    let message = format!("{}: {e}", r.name);
                    if matches!(
                        e,
                        BackendError::SmuRejected
                            | BackendError::SmuUnsupported
                            | BackendError::SmuTimeout
                    ) {
                        report.firmware_rejections.push(message);
                    } else {
                        report.warnings.push(message);
                    }
                }
            }
        }
        report.entries.push(entry);
    }
    if attempted {
        match limits(backend) {
            Ok(actual) => {
                for (r, e) in pending.iter().zip(&mut report.entries) {
                    if r.supported && r.consented {
                        e.actual = r.read.and_then(|read| read(&actual));
                    }
                    if e.status != NotVerified {
                        continue;
                    }
                    if let Some(v) = e.actual {
                        e.status = if r.matches(v) {
                            Applied
                        } else {
                            ClampedByFirmware
                        };
                    } else if e.detail.is_none() {
                        e.detail = Some("No PM readback for this setting".into());
                    }
                }
            }
            Err(e) => report
                .warnings
                .push(format!("Could not verify applied limits: {e}")),
        }
    }
    Ok(report)
}

pub fn detect_sleep_reset(
    backend: &mut dyn HardwareBackend,
    expected: &TuningParams,
) -> Result<bool, SafetyError> {
    let actual = limits(backend)?;
    let info = HardwareInfo {
        family: backend.family(),
        ..Default::default()
    };
    let expected = requests(
        expected,
        &info,
        &Capabilities::default(),
        &UserConsent::default(),
    )?;
    Ok(expected.iter().any(|r| {
        r.read
            .and_then(|read| read(&actual))
            .is_some_and(|v| !r.matches(v))
    }))
}

pub fn restore_oem_settings(
    backend: &mut dyn HardwareBackend,
    oem: &OemSnapshot,
    info: &HardwareInfo,
    caps: &Capabilities,
) -> Result<RequestedVsActual, SafetyError> {
    if info.family != oem.family || info.brand_name != oem.cpu_brand {
        return Err(SafetyError::SnapshotMismatch);
    }
    let mut params = oem.tuning.clone();
    let stapm_max = info.family.max_safe_stapm_mw();
    let clamped_stapm = params.stapm_limit_mw.filter(|value| *value > stapm_max);
    if clamped_stapm.is_some() {
        params.stapm_limit_mw = Some(stapm_max);
    }
    let clamped_tctl = params
        .tctl_temp_c
        .filter(|value| *value > info.family.max_safe_tctl_temp_c());
    if clamped_tctl.is_some() {
        params.tctl_temp_c = Some(info.family.max_safe_tctl_temp_c());
    }
    // Restore cannot authorize an undervolt or force a sampled iGPU frequency.
    params.co_all_core = caps.curve_optimizer_all_core.then_some(0);
    params.igpu_clock_mhz = None;
    params.min_gfxclk_mhz = None;
    params.max_gfxclk_mhz = None;
    params.min_fclk_mhz = None;
    params.max_fclk_mhz = None;
    let reset = UserConsent {
        curve_optimizer_accepted: true,
        igpu_clock_accepted: false,
    };
    let mut report = apply_safe_tuning(backend, "oem_default", &params, info, caps, &reset)?;
    if let Some(requested) = clamped_stapm {
        report.warnings.push(format!(
            "OEM STAPM snapshot value {requested} mW exceeded this family's safety ceiling; restoring at {stapm_max} mW"
        ));
    }
    if let Some(requested) = clamped_tctl {
        report.warnings.push(format!(
            "OEM Tctl snapshot value {requested} C exceeded this family's safety ceiling; restoring at {} C",
            info.family.max_safe_tctl_temp_c()
        ));
    }
    if !oem.verified || oem.source == OemSnapshotSource::FamilyRatedFallback {
        report
            .warnings
            .push("Using conservative family baseline. OEM limits could not be verified.".into());
    }
    Ok(report)
}

#[cfg(test)]
mod tests;
