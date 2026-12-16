use super::*;
use crate::{
    backend::MockHardwareBackend,
    hardware::{effective_capabilities, hardware_capabilities},
};
use ApplyParamStatus::*;
use TuningParamCommand::*;

fn info() -> HardwareInfo {
    MockHardwareBackend::hardware_info()
}
fn caps() -> Capabilities {
    hardware_capabilities(info().family)
}
fn accepted() -> UserConsent {
    UserConsent {
        curve_optimizer_accepted: true,
        igpu_clock_accepted: true,
    }
}
fn apply(b: &mut MockHardwareBackend, p: &TuningParams) -> RequestedVsActual {
    apply_safe_tuning(b, "test", p, &info(), &caps(), &accepted()).unwrap()
}

#[test]
fn co_encoding_including_integer_extremes() {
    for v in [i32::MIN, -31, 1, i32::MAX] {
        assert!(encode_coall(v).is_err());
    }
    assert_eq!(encode_coall(-30).unwrap(), 0xfffe2);
    assert_eq!(encode_coall(-1).unwrap(), 0xfffff);
    assert_eq!(encode_coall(0).unwrap(), 0);
}

#[test]
fn bounds_checked_before_any_write() {
    macro_rules! check {
        ($field:ident,$lo:expr,$hi:expr) => {
            for value in [$lo - 1, $lo, $hi, $hi + 1] {
                let p = TuningParams {
                    $field: Some(value),
                    ..Default::default()
                };
                assert_eq!(
                    validate_tuning_params(&p, &info(), &caps(), &accepted()).is_ok(),
                    ($lo..=$hi).contains(&value),
                    "{}={value}",
                    stringify!($field)
                );
            }
        };
    }
    check!(stapm_limit_mw, 8000, info().family.max_safe_stapm_mw());
    check!(fast_limit_mw, 8000, info().family.max_safe_ppt_mw());
    check!(slow_limit_mw, 8000, info().family.max_safe_ppt_mw());
    check!(tctl_temp_c, 50, info().family.max_safe_tctl_temp_c());
    check!(slow_time_s, 1, 900);
    check!(stapm_time_s, 1, 900);
    check!(igpu_clock_mhz, 200, 3000);
    check!(vrm_current_ma, MIN_VRM_CURRENT_MA, MAX_VRM_CURRENT_MA);
    check!(vrmmax_current_ma, MIN_VRM_CURRENT_MA, MAX_VRM_CURRENT_MA);
    check!(vrmsoc_current_ma, MIN_VRM_CURRENT_MA, MAX_VRM_CURRENT_MA);
    check!(vrmsocmax_current_ma, MIN_VRM_CURRENT_MA, MAX_VRM_CURRENT_MA);
    check!(apu_skin_temp_c, MIN_SKIN_TEMP_C, MAX_SKIN_TEMP_C);
    check!(dgpu_skin_temp_c, MIN_SKIN_TEMP_C, MAX_SKIN_TEMP_C);
    check!(min_gfxclk_mhz, MIN_GFXCLK_MHZ, MAX_GFXCLK_MHZ);
    check!(max_gfxclk_mhz, MIN_GFXCLK_MHZ, MAX_GFXCLK_MHZ);
    check!(min_fclk_mhz, MIN_FCLK_MHZ, MAX_FCLK_MHZ);
    check!(max_fclk_mhz, MIN_FCLK_MHZ, MAX_FCLK_MHZ);
    check!(co_all_core, -30, 0);
    let mut b = MockHardwareBackend::new();
    let p = TuningParams {
        stapm_limit_mw: Some(35000),
        co_all_core: Some(-31),
        ..Default::default()
    };
    assert!(apply_safe_tuning(&mut b, "x", &p, &info(), &caps(), &accepted()).is_err());
    assert!(b.applied_commands().is_empty());
}

#[test]
fn invalid_hierarchy_including_partial_profiles() {
    let mut b = MockHardwareBackend::new();
    for (stapm, slow, fast) in [
        (Some(35000), Some(30000), Some(50000)),
        (Some(30000), Some(50000), Some(40000)),
        (Some(35000), None, Some(30000)),
        (None, Some(44_000), None),
        (None, None, Some(50000)),
    ] {
        let p = TuningParams {
            stapm_limit_mw: stapm,
            slow_limit_mw: slow,
            fast_limit_mw: fast,
            ..Default::default()
        };
        assert!(matches!(
            apply_safe_tuning(&mut b, "invalid", &p, &info(), &caps(), &accepted()),
            Err(SafetyError::InvalidHierarchy)
        ));
    }
    assert!(b.applied_commands().is_empty());
}

#[test]
fn non_hierarchical_readback_can_transition_to_valid_profile() {
    let mut b = MockHardwareBackend::with_oem_limits(TuningParams {
        stapm_limit_mw: Some(44_000),
        slow_limit_mw: Some(25_000),
        fast_limit_mw: Some(46_000),
        tctl_temp_c: Some(95),
        ..Default::default()
    });
    let request = TuningParams {
        stapm_limit_mw: Some(44_000),
        slow_limit_mw: Some(47_000),
        fast_limit_mw: Some(55_000),
        tctl_temp_c: Some(86),
        stapm_time_s: Some(50),
        slow_time_s: Some(45),
        cpu_boost_hint: Some(CpuPowerHint::MaxPerformance),
        ..Default::default()
    };

    let report = apply(&mut b, &request);

    assert!(report.entries.iter().all(|entry| entry.status == Applied));
    assert_eq!(
        b.applied_commands(),
        &[
            FastLimitMw(55_000),
            SlowLimitMw(47_000),
            StapmLimitMw(44_000),
            TctlTempC(86),
            StapmTimeS(50),
            SlowTimeS(45),
            MaxPerformance,
        ]
    );
    let actual = b.read_current_limits().unwrap();
    assert_eq!(actual.stapm_limit_mw, Some(44_000));
    assert_eq!(actual.slow_limit_mw, Some(47_000));
    assert_eq!(actual.fast_limit_mw, Some(55_000));
    assert_eq!(actual.tctl_temp_c, Some(86));
}

#[test]
fn consent_is_independent_and_cannot_override_capabilities() {
    let mut b = MockHardwareBackend::new();
    let p = TuningParams {
        co_all_core: Some(-10),
        igpu_clock_mhz: Some(1500),
        ..Default::default()
    };
    let r = apply_safe_tuning(
        &mut b,
        "test",
        &p,
        &info(),
        &caps(),
        &UserConsent::default(),
    )
    .unwrap();
    assert!(r.entries.iter().all(|e| e.status == SkippedNoConsent));
    assert_eq!(r.warnings.len(), 2);
    let unavailable = effective_capabilities(info().family, false);
    let r = apply_safe_tuning(&mut b, "test", &p, &info(), &unavailable, &accepted()).unwrap();
    assert!(r.entries.iter().all(|e| e.status == Unsupported));
    assert!(b.applied_commands().is_empty());
    let consent = UserConsent {
        igpu_clock_accepted: true,
        ..Default::default()
    };
    let r = apply_safe_tuning(&mut b, "test", &p, &info(), &caps(), &consent).unwrap();
    assert_eq!(b.applied_commands(), &[GfxClkMhz(1500)]);
    assert_eq!(r.entries[0].status, Applied);
    assert_eq!(r.entries[1].status, SkippedNoConsent);
}

#[test]
fn readback_distinguishes_rejection_clamp_and_tolerance() {
    let mut b = MockHardwareBackend::new();
    b.reject_coall = true;
    b.simulate_firmware_clamp_mw = Some(30000);
    let mut p = TuningParams {
        stapm_limit_mw: Some(35000),
        co_all_core: Some(-10),
        ..Default::default()
    };
    let r = apply(&mut b, &p);
    assert_eq!(r.entries[0].status, ClampedByFirmware);
    assert_eq!(r.entries[0].actual, Some(30000.));
    assert_eq!(r.entries[1].status, RejectedByFirmware);
    assert_eq!(r.firmware_rejections.len(), 1);
    assert!(r.firmware_rejections[0].contains("co_all_core"));
    p.stapm_limit_mw = Some(30100);
    p.co_all_core = None;
    assert_eq!(apply(&mut b, &p).entries[0].status, Applied);
    assert_eq!(rejection_status(&BackendError::SmuTimeout), Failed);
    assert_eq!(rejection_status(&BackendError::SmuUnsupported), Unsupported);
}

#[test]
fn failed_fast_limit_does_not_allow_unsafe_slow_limit() {
    for (error, status) in [
        (BackendError::SmuTimeout, Failed),
        (BackendError::SmuUnsupported, Unsupported),
        (BackendError::SmuRejected, RejectedByFirmware),
    ] {
        let mut b = MockHardwareBackend::new();
        b.next_write_error = Some(error);
        let r = apply(
            &mut b,
            &TuningParams {
                slow_limit_mw: Some(70_000),
                fast_limit_mw: Some(80_000),
                tctl_temp_c: Some(85),
                ..Default::default()
            },
        );
        assert_eq!(r.firmware_rejections.len(), 1);
        assert_eq!(r.entries[0].status, status);
        assert_eq!(r.entries[0].actual, Some(65_000.));
        assert_eq!(r.entries[1].status, Failed);
        assert_eq!(r.entries[1].actual, Some(54_000.));
        assert_eq!(b.applied_commands(), &[TctlTempC(85)]);
    }
}

#[test]
fn raising_and_lowering_limits_keeps_valid_order() {
    let mut b = MockHardwareBackend::new();
    let high = TuningParams {
        stapm_limit_mw: Some(54_000),
        slow_limit_mw: Some(75_000),
        fast_limit_mw: Some(80_000),
        ..Default::default()
    };
    let low = TuningParams {
        stapm_limit_mw: Some(25_000),
        slow_limit_mw: Some(30_000),
        fast_limit_mw: Some(35_000),
        ..Default::default()
    };
    apply(&mut b, &high);
    apply(&mut b, &low);
    assert_eq!(
        b.applied_commands(),
        &[
            FastLimitMw(80_000),
            SlowLimitMw(75_000),
            StapmLimitMw(54_000),
            StapmLimitMw(25_000),
            SlowLimitMw(30_000),
            FastLimitMw(35_000),
        ]
    );
}

#[test]
fn sleep_reset_detected_and_oem_restored() {
    let mut b = MockHardwareBackend::new();
    let win = WindowsPowerConfig {
        max_processor_state: Some(90),
        ..Default::default()
    };
    let oem = capture_oem_snapshot(&mut b, &info(), win.clone());
    assert!(oem.verified);
    assert_eq!(oem.windows_power, win);
    assert_eq!(oem.source, OemSnapshotSource::HardwarePmTable);
    assert_eq!(oem.tuning.stapm_limit_mw, Some(45000));
    let p = TuningParams {
        stapm_limit_mw: Some(30000),
        slow_limit_mw: Some(35000),
        fast_limit_mw: Some(40000),
        tctl_temp_c: Some(82),
        slow_time_s: Some(9),
        stapm_time_s: Some(120),
        co_all_core: Some(-12),
        ..Default::default()
    };
    assert!(
        apply(&mut b, &p)
            .entries
            .iter()
            .all(|e| e.status == Applied)
    );
    assert!(!detect_sleep_reset(&mut b, &p).unwrap());
    b.simulate_sleep_reset();
    assert!(detect_sleep_reset(&mut b, &p).unwrap());
    apply(&mut b, &p);
    let r = restore_oem_settings(&mut b, &oem, &info(), &caps()).unwrap();
    assert!(r.entries.iter().all(|e| e.status == Applied));
    let mut expected = oem.tuning;
    expected.co_all_core = Some(0);
    assert_eq!(b.read_current_limits().unwrap(), expected);
    assert_eq!(b.applied_commands().last(), Some(&CoAllCoreEncoded(0)));
}

#[test]
fn restore_oem_settings_repairs_non_hierarchical_readback() {
    let mut oem_backend = MockHardwareBackend::new();
    let oem = capture_oem_snapshot(&mut oem_backend, &info(), WindowsPowerConfig::default());
    assert!(oem.verified);

    let mut b = MockHardwareBackend::with_oem_limits(TuningParams {
        stapm_limit_mw: Some(44_000),
        slow_limit_mw: Some(25_000),
        fast_limit_mw: Some(46_000),
        ..Default::default()
    });
    let report = restore_oem_settings(&mut b, &oem, &info(), &caps()).unwrap();

    assert!(report.entries.iter().all(|entry| entry.status == Applied));
    let actual = b.read_current_limits().unwrap();
    assert_eq!(actual.stapm_limit_mw, oem.tuning.stapm_limit_mw);
    assert_eq!(actual.slow_limit_mw, oem.tuning.slow_limit_mw);
    assert_eq!(actual.fast_limit_mw, oem.tuning.fast_limit_mw);
}

#[test]
fn unverified_baseline_and_snapshot_identity() {
    let mut b = MockHardwareBackend::with_oem_limits(TuningParams::default());
    let mut oem = capture_oem_snapshot(&mut b, &info(), WindowsPowerConfig::default());
    assert_eq!(oem.source, OemSnapshotSource::FamilyRatedFallback);
    assert!(!oem.verified);
    assert_eq!(oem.tuning.stapm_limit_mw, Some(45000));
    oem.cpu_brand = "another CPU".into();
    assert!(matches!(
        restore_oem_settings(&mut b, &oem, &info(), &caps()),
        Err(SafetyError::SnapshotMismatch)
    ));
    assert!(b.applied_commands().is_empty());
}

#[test]
fn rejects_partial_power_write_when_peer_readback_missing() {
    let mut b = MockHardwareBackend::with_oem_limits(TuningParams {
        stapm_limit_mw: Some(44_000),
        fast_limit_mw: Some(46_000),
        ..Default::default()
    });
    let partial = TuningParams {
        stapm_limit_mw: Some(25_000),
        ..Default::default()
    };
    assert!(matches!(
        apply_safe_tuning(&mut b, "partial", &partial, &info(), &caps(), &accepted()),
        Err(SafetyError::UnverifiedHierarchy)
    ));
    assert!(b.applied_commands().is_empty());
}

#[test]
fn clock_ranges_require_capability_and_consent_and_have_no_pm_readback() {
    let p = TuningParams {
        min_gfxclk_mhz: Some(400),
        max_gfxclk_mhz: Some(1200),
        min_fclk_mhz: Some(500),
        max_fclk_mhz: Some(1000),
        ..Default::default()
    };
    let mut b = MockHardwareBackend::new();
    assert!(
        apply(&mut b, &p)
            .entries
            .iter()
            .all(|e| e.status == Unsupported)
    );

    let c = Capabilities {
        igpu_clock_range: true,
        fclk_clock_range: true,
        ..caps()
    };
    let report =
        apply_safe_tuning(&mut b, "test", &p, &info(), &c, &UserConsent::default()).unwrap();
    assert!(report.entries.iter().all(|e| e.status == SkippedNoConsent));
    assert!(b.applied_commands().is_empty());

    let report = apply_safe_tuning(&mut b, "test", &p, &info(), &c, &accepted()).unwrap();
    assert_eq!(
        b.applied_commands(),
        &[
            MinGfxClkMhz(400),
            MaxGfxClkMhz(1200),
            MinFclkMhz(500),
            MaxFclkMhz(1000)
        ]
    );
    assert_eq!(report.entries.len(), 4);
    for entry in report.entries {
        assert_eq!(entry.status, NotVerified);
        assert_eq!(entry.actual, None);
        assert_eq!(
            entry.detail.as_deref(),
            Some("No PM readback for this setting")
        );
    }
}

#[test]
fn checks_vrm_and_skin_capabilities_and_reports_firmware_readback() {
    let mut b = MockHardwareBackend::new();
    let p = TuningParams {
        vrm_current_ma: Some(31_000),
        vrmmax_current_ma: Some(40_000),
        apu_skin_temp_c: Some(46),
        dgpu_skin_temp_c: Some(50),
        ..Default::default()
    };
    let report = apply_safe_tuning(
        &mut b,
        "test",
        &p,
        &info(),
        &Capabilities::default(),
        &accepted(),
    )
    .unwrap();
    assert!(report.entries.iter().all(|e| e.status == Unsupported));
    assert!(b.applied_commands().is_empty());

    b.simulate_firmware_clamp_ma = Some(30_000);
    let report = apply(&mut b, &p);
    let check = |name, status, actual| {
        let entry = report.entries.iter().find(|e| e.name == name).unwrap();
        assert_eq!(entry.status, status);
        assert_eq!(entry.actual, Some(actual));
    };
    check("vrm_current_ma", Applied, 30_000.);
    check("vrmmax_current_ma", ClampedByFirmware, 30_000.);
    check("apu_skin_temp_c", Applied, 46.);
    check("dgpu_skin_temp_c", Applied, 50.);

    b.next_write_error = Some(BackendError::SmuRejected);
    let temperature = TuningParams {
        apu_skin_temp_c: Some(60),
        ..Default::default()
    };
    let report = apply(&mut b, &temperature);
    assert_eq!(report.entries[0].status, RejectedByFirmware);
    assert_eq!(report.entries[0].actual, Some(46.));
    assert_eq!(report.firmware_rejections.len(), 1);
}

#[test]
fn restore_skips_clock_ranges_and_uses_only_an_oem_power_hint() {
    let mut b = MockHardwareBackend::new();
    let mut oem = capture_oem_snapshot(&mut b, &info(), WindowsPowerConfig::default());
    oem.tuning.min_gfxclk_mhz = Some(400);
    oem.tuning.max_gfxclk_mhz = Some(1200);
    oem.tuning.min_fclk_mhz = Some(500);
    oem.tuning.max_fclk_mhz = Some(1000);
    let c = Capabilities {
        igpu_clock_range: true,
        fclk_clock_range: true,
        ..caps()
    };
    let report = restore_oem_settings(&mut b, &oem, &info(), &c).unwrap();
    assert!(
        report
            .entries
            .iter()
            .all(|e| !e.name.ends_with("_mhz") && e.name != "cpu_boost_hint")
    );
    oem.tuning.cpu_boost_hint = Some(CpuPowerHint::PowerSaving);
    restore_oem_settings(&mut b, &oem, &info(), &c).unwrap();
    assert_eq!(b.applied_commands().last(), Some(&PowerSaving));
}

#[test]
fn unusable_vrm_or_skin_values_do_not_invalidate_oem_snapshot() {
    let mut b = MockHardwareBackend::new();
    b.apply_param(VrmCurrentMa(33_000)).unwrap();
    b.apply_param(VrmSocCurrentMa(0)).unwrap();
    b.apply_param(ApuSkinTempC(44)).unwrap();
    b.apply_param(DgpuSkinTempC(0)).unwrap();
    let oem = capture_oem_snapshot(&mut b, &info(), WindowsPowerConfig::default());
    assert!(oem.verified);
    assert_eq!(oem.tuning.vrm_current_ma, Some(33_000));
    assert_eq!(oem.tuning.vrmsoc_current_ma, None);
    assert_eq!(oem.tuning.apu_skin_temp_c, Some(44));
    assert_eq!(oem.tuning.dgpu_skin_temp_c, None);
}

#[test]
fn out_of_family_tctl_readback_is_omitted_without_losing_oem_power_limits() {
    let mut b = MockHardwareBackend::new();
    b.apply_param(TctlTempC(100)).unwrap();

    let oem = capture_oem_snapshot(&mut b, &info(), WindowsPowerConfig::default());

    assert!(oem.verified);
    assert_eq!(oem.tuning.tctl_temp_c, None);
    assert_eq!(oem.tuning.stapm_limit_mw, Some(45_000));
    assert_eq!(oem.tuning.fast_limit_mw, Some(65_000));
}
