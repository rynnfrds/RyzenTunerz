use ryzentunerz_common::{
    HardwareInfo, OemSnapshot, ProcessorBoostMode as Boost, Profile, ProfileKind as Kind,
    TuningParams, WindowsPowerConfig, WindowsPowerMode as Mode,
};
use thiserror::Error;

pub(crate) const PRESETS: [(&str, Kind); 4] = [
    ("eco", Kind::Eco),
    ("balanced", Kind::Balanced),
    ("performance", Kind::Performance),
    ("gaming", Kind::Gaming),
];

fn reserved(id: &str) -> bool {
    id == "oem_default" || PRESETS.iter().any(|&(key, _)| key == id)
}

pub fn build_builtin_profiles(oem: &OemSnapshot, info: &HardwareInfo) -> Vec<Profile> {
    let family = info.family;
    let base = oem
        .tuning
        .stapm_limit_mw
        .filter(|&mw| mw > 0)
        .unwrap_or_else(|| family.conservative_baseline_mw(&info.brand_name));
    let slow = oem.tuning.slow_limit_mw.unwrap_or(base);
    let fast = oem.tuning.fast_limit_mw.unwrap_or(slow);
    let tctl_max = family.max_safe_tctl_temp_c();
    let temp = oem.tuning.tctl_temp_c.unwrap_or(90).min(tctl_max);
    let mut oem_tuning = oem.tuning.clone();
    oem_tuning.stapm_limit_mw = oem_tuning
        .stapm_limit_mw
        .map(|value| value.min(family.max_safe_stapm_mw()));
    oem_tuning.tctl_temp_c = oem_tuning.tctl_temp_c.map(|value| value.min(tctl_max));
    let pct = |mw: u32, percent: u64| (u64::from(mw) * percent / 100).min(u32::MAX as u64) as u32;
    let mut profiles = vec![Profile {
        id: "oem_default".into(),
        kind: Kind::OemDefault,
        name: Kind::OemDefault.display_name().into(),
        description: "Original OEM limits.".into(),
        tuning: oem_tuning,
        windows_power: WindowsPowerConfig {
            power_mode: Some(Mode::Balanced),
            ..oem.windows_power.clone()
        },
        is_builtin: true,
    }];
    let perf = base.saturating_add(pct(base, 15).min(10_000));
    let gaming = if info.has_dgpu {
        pct(base, 82).max(20_000)
    } else {
        base
    };
    for (id, kind) in PRESETS {
        let (sustained, slow, fast, tctl, boost, mode, description) = match kind {
            Kind::Eco => (
                pct(base, 55).max(12_000),
                pct(slow, 60),
                pct(fast, 65),
                temp.saturating_sub(10).clamp(70, 85),
                Boost::Disabled,
                Mode::BestPowerEfficiency,
                "Reduced sustained power and temperature for battery life.",
            ),
            Kind::Balanced => (
                pct(base, 90),
                pct(slow, 95),
                fast,
                temp.saturating_sub(5).clamp(75, 90),
                Boost::EfficientAggressive,
                Mode::Balanced,
                "Moderate sustained power with OEM burst limits.",
            ),
            Kind::Performance => (
                perf,
                pct(slow, 115),
                pct(fast, 115),
                temp.clamp(88, 95),
                Boost::Aggressive,
                Mode::BestPerformance,
                "Higher sustained and burst limits within processor specifications.",
            ),
            Kind::Gaming => (
                gaming,
                slow,
                fast,
                88,
                Boost::EfficientAggressive,
                Mode::BestPerformance,
                "Reserves shared power for a discrete GPU when present.",
            ),
            _ => unreachable!(),
        };
        let sustained = sustained.min(family.max_safe_stapm_mw());
        let slow = slow.clamp(sustained, family.max_safe_ppt_mw());
        let fast = fast.clamp(slow, family.max_safe_ppt_mw());
        profiles.push(Profile {
            id: id.into(),
            kind,
            name: kind.display_name().into(),
            is_builtin: true,
            description: description.into(),
            tuning: TuningParams {
                stapm_limit_mw: Some(sustained),
                slow_limit_mw: Some(slow),
                fast_limit_mw: Some(fast),
                tctl_temp_c: Some(tctl),
                ..Default::default()
            },
            windows_power: WindowsPowerConfig {
                power_mode: Some(mode),
                boost_mode: Some(boost),
                ..Default::default()
            },
        });
    }
    profiles
}

pub fn ensure_builtin_profiles(
    profiles: &mut Vec<Profile>,
    oem: &OemSnapshot,
    info: &HardwareInfo,
) {
    profiles.retain(|p| !p.is_builtin && !reserved(&p.id));
    profiles.splice(..0, build_builtin_profiles(oem, info));
}

#[derive(Debug, Error)]
pub enum ProfileError {
    #[error("Profile not found: {0}")]
    NotFound(String),
    #[error("Profile name cannot be blank")]
    EmptyName,
    #[error("Profile ID cannot be blank")]
    EmptyId,
    #[error("Protected built-in profile: {0}")]
    Protected(String),
    #[error("Cannot encode profile: {0}")]
    Encode(#[from] toml::ser::Error),
    #[error("Cannot decode profile: {0}")]
    Decode(#[from] toml::de::Error),
}

pub fn find_profile<'a>(profiles: &'a [Profile], id: &str) -> Option<&'a Profile> {
    profiles.iter().find(|p| p.id == id)
}

pub fn upsert_profile(
    profiles: &mut Vec<Profile>,
    mut profile: Profile,
) -> Result<(), ProfileError> {
    profile.name = profile.name.trim().to_owned();
    if profile.name.is_empty() {
        return Err(ProfileError::EmptyName);
    }
    if profile.id.trim().is_empty() {
        return Err(ProfileError::EmptyId);
    }
    if profile.id == "oem_default" {
        return Err(ProfileError::Protected(profile.id));
    }
    if let Some(old) = profiles.iter_mut().find(|p| p.id == profile.id) {
        profile.is_builtin = old.is_builtin;
        profile.kind = old.kind;
        *old = profile;
    } else {
        if reserved(&profile.id) {
            return Err(ProfileError::Protected(profile.id));
        }
        profile.kind = Kind::Custom;
        profile.is_builtin = false;
        profiles.push(profile);
    }
    Ok(())
}

pub fn delete_profile(profiles: &mut Vec<Profile>, id: &str) -> Result<(), ProfileError> {
    let index = profiles
        .iter()
        .position(|p| p.id == id)
        .ok_or_else(|| ProfileError::NotFound(id.into()))?;
    if reserved(id) || profiles[index].is_builtin {
        return Err(ProfileError::Protected(id.into()));
    }
    profiles.remove(index);
    Ok(())
}

pub(crate) fn insert_custom(
    profiles: &mut Vec<Profile>,
    mut profile: Profile,
) -> Result<Profile, ProfileError> {
    profile.name = profile.name.trim().to_owned();
    if profile.name.is_empty() {
        return Err(ProfileError::EmptyName);
    }
    let slug = profile
        .name
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("_");
    let slug = if slug.is_empty() { "custom" } else { &slug };
    profile.id = slug.into();
    let mut suffix = 2;
    while reserved(&profile.id) || find_profile(profiles, &profile.id).is_some() {
        profile.id = format!("{slug}_{suffix}");
        suffix += 1;
    }
    profile.kind = Kind::Custom;
    profile.is_builtin = false;
    profiles.push(profile.clone());
    Ok(profile)
}

pub fn duplicate_profile(
    profiles: &mut Vec<Profile>,
    source_id: &str,
    new_name: &str,
) -> Result<Profile, ProfileError> {
    let mut profile = find_profile(profiles, source_id)
        .ok_or_else(|| ProfileError::NotFound(source_id.into()))?
        .clone();
    profile.name = new_name.into();
    insert_custom(profiles, profile)
}

pub fn export_profile_toml(profile: &Profile) -> Result<String, ProfileError> {
    Ok(toml::to_string_pretty(profile)?)
}

pub fn import_profile_toml(
    profiles: &mut Vec<Profile>,
    toml_str: &str,
) -> Result<Profile, ProfileError> {
    // Profile's serde default supplies a name, which must not mask a missing field.
    let value: toml::Table = toml::from_str(toml_str)?;
    if !value.contains_key("name") {
        return Err(ProfileError::EmptyName);
    }
    insert_custom(profiles, value.try_into()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ryzentunerz_common::RyzenFamily;
    fn fixture(base: u32, dgpu: bool) -> (OemSnapshot, HardwareInfo) {
        let info = HardwareInfo {
            family: RyzenFamily::Phoenix,
            has_dgpu: dgpu,
            ..Default::default()
        };
        let oem = OemSnapshot {
            cpu_brand: String::new(),
            captured_at_unix_s: 0,
            source: Default::default(),
            family: info.family,
            verified: false,
            windows_power: Default::default(),
            tuning: TuningParams {
                stapm_limit_mw: Some(base),
                slow_limit_mw: Some(50_000),
                fast_limit_mw: Some(65_000),
                tctl_temp_c: Some(92),
                stapm_time_s: Some(20),
                ..Default::default()
            },
        };
        (oem, info)
    }
    #[test]
    fn relative_limits_and_modes() {
        let (oem, info) = fixture(45_000, true);
        let p = build_builtin_profiles(&oem, &info);
        assert_eq!(p[0].tuning, oem.tuning);
        assert!(p.iter().all(|p| p.is_builtin));
        assert_eq!(
            p.iter()
                .map(|p| p.tuning.stapm_limit_mw.unwrap())
                .collect::<Vec<_>>(),
            [45_000, 24_750, 40_500, 51_750, 36_900]
        );
        assert_eq!(p[1].tuning.slow_limit_mw, Some(30_000));
        assert_eq!(p[1].tuning.fast_limit_mw, Some(42_250));
        assert_eq!(p[1].windows_power.boost_mode, Some(Boost::Disabled));
        assert_eq!(p[2].tuning.tctl_temp_c, Some(87));
        assert_eq!(p[3].windows_power.power_mode, Some(Mode::BestPerformance));
        let (oem, info) = fixture(15_000, false);
        let p = build_builtin_profiles(&oem, &info);
        assert_eq!(p[1].tuning.stapm_limit_mw, Some(12_000));
        assert_eq!(p[4].tuning.stapm_limit_mw, Some(15_000));
    }

    #[test]
    fn inconsistent_readings_cannot_overflow_presets() {
        let (mut oem, info) = fixture(u32::MAX, true);
        oem.tuning.slow_limit_mw = Some(u32::MAX);
        oem.tuning.fast_limit_mw = Some(1);
        for p in build_builtin_profiles(&oem, &info).iter().skip(1) {
            let t = &p.tuning;
            assert!(t.stapm_limit_mw <= t.slow_limit_mw && t.slow_limit_mw <= t.fast_limit_mw);
            assert!(t.stapm_limit_mw.unwrap() <= info.family.max_safe_stapm_mw());
            assert!(t.fast_limit_mw.unwrap() <= info.family.max_safe_ppt_mw());
        }
    }

    #[test]
    fn rembrandt_presets_clamp_legacy_limits_to_family_ceiling() {
        let (mut oem, mut info) = fixture(45_000, false);
        info.family = RyzenFamily::Rembrandt;
        oem.family = info.family;
        oem.tuning.stapm_limit_mw = Some(60_000);
        oem.tuning.slow_limit_mw = Some(62_000);
        oem.tuning.fast_limit_mw = Some(65_000);
        oem.tuning.tctl_temp_c = Some(100);

        let builtins = build_builtin_profiles(&oem, &info);

        assert_eq!(builtins[0].tuning.tctl_temp_c, Some(95));
        assert_eq!(builtins[0].tuning.stapm_limit_mw, Some(54_000));
        assert!(builtins.iter().skip(1).all(|profile| {
            profile
                .tuning
                .tctl_temp_c
                .is_some_and(|value| value <= info.family.max_safe_tctl_temp_c())
        }));
    }

    #[test]
    fn custom_round_trip_collision_and_protection() {
        let (oem, info) = fixture(35_000, false);
        let mut p = build_builtin_profiles(&oem, &info);
        let original = p[0].clone();
        assert!(upsert_profile(&mut p, original.clone()).is_err());
        assert!(delete_profile(&mut p, "eco").is_err());
        let a = duplicate_profile(&mut p, "eco", "OEM Default").unwrap();
        let b = import_profile_toml(&mut p, &export_profile_toml(&original).unwrap()).unwrap();
        assert_ne!(a.id, b.id);
        assert_eq!(b.kind, Kind::Custom);
        assert!(!b.is_builtin);
        assert_eq!(b.tuning, original.tuning);
        assert!(import_profile_toml(&mut p, "name=' '").is_err());
        assert!(import_profile_toml(&mut p, "id='fake'").is_err());
        assert!(duplicate_profile(&mut p, "missing", "copy").is_err());
        delete_profile(&mut p, &a.id).unwrap();
        p.remove(1);
        let mut edited = b.clone();
        edited.name = "Edited".into();
        upsert_profile(&mut p, edited.clone()).unwrap();
        ensure_builtin_profiles(&mut p, &oem, &info);
        assert_eq!(p.len(), 6);
        assert_eq!(find_profile(&p, &b.id), Some(&edited));
        assert_eq!(p[0], original);
    }
}
