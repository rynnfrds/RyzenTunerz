use ryzentunerz_common::{
    Capabilities, GpuAdapterInfo, GpuVendor, HardwareInfo, RyzenFamily, SecurityStatus,
};
use std::path::{Path, PathBuf};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::{discrete_luids, integrated_luids};

pub fn classify_cpuid_family(vendor: &str, family: u32, model: u32) -> RyzenFamily {
    use RyzenFamily::*;
    if vendor != "AuthenticAMD" {
        return NonAmd;
    }
    match (family, model) {
        (0x17, 17) => Raven,
        (0x17, 24) => Picasso,
        (0x17, 32) => Dali,
        (0x17, 96) => Renoir,
        (0x17, 104) => Lucienne,
        (0x17, 144 | 145) => VanGogh,
        (0x17, 160) => Mendocino,
        (0x19, 80) => Cezanne,
        (0x19, 64 | 68) => Rembrandt,
        (0x19, 97) => DragonRange,
        (0x19, 116 | 120) => Phoenix,
        (0x19, 117) => HawkPoint,
        (0x1a, 32 | 36) => StrixPoint,
        (0x1a, 68) => FireRange,
        (0x1a, 96) => KrackanPoint,
        (0x1a, 112) => StrixHalo,
        _ => Unsupported,
    }
}

fn signature(eax: u32) -> (u32, u32, u32) {
    (
        ((eax >> 8) & 15) + ((eax >> 20) & 255),
        ((eax >> 4) & 15) | ((eax >> 12) & 0xf0),
        eax & 15,
    )
}

#[cfg(target_arch = "x86_64")]
fn cpu_info() -> HardwareInfo {
    use std::arch::x86_64::__cpuid;
    let id = __cpuid(0);
    let decode = |words: &[u32]| {
        let bytes: Vec<_> = words.iter().flat_map(|v| v.to_le_bytes()).collect();
        String::from_utf8_lossy(&bytes)
            .trim_matches('\0')
            .trim()
            .to_owned()
    };
    let vendor = decode(&[id.ebx, id.edx, id.ecx]);
    let mut brand = Vec::new();
    if __cpuid(0x80000000).eax >= 0x80000004 {
        for leaf in 0x80000002..=0x80000004 {
            let b = __cpuid(leaf);
            brand.extend([b.eax, b.ebx, b.ecx, b.edx]);
        }
    }
    let (raw_family, raw_model, stepping) = signature(__cpuid(1).eax);
    HardwareInfo {
        brand_name: decode(&brand),
        family: classify_cpuid_family(&vendor, raw_family, raw_model),
        is_amd: vendor == "AuthenticAMD",
        vendor,
        raw_family,
        raw_model,
        stepping,
        ..Default::default()
    }
}

pub fn detect_hardware() -> HardwareInfo {
    #[cfg(target_arch = "x86_64")]
    let mut info = cpu_info();
    #[cfg(not(target_arch = "x86_64"))]
    let mut info = HardwareInfo::default();
    #[cfg(windows)]
    {
        info.topology = windows::detect_topology();
        (info.gpus, info.gpu_pci_device_ids) = windows::gpu_inventory();
    }
    (info.logical_cores, info.physical_cores) = info.topology.as_ref().map_or_else(
        || {
            let count = std::thread::available_parallelism().map_or(1, |n| n.get() as u32);
            (count, count)
        },
        |topology| (topology.logical_cores, topology.physical_cores),
    );
    info.has_dgpu = info.gpus.iter().any(|gpu| gpu.is_discrete);
    info
}

pub fn detect_gpus() -> Vec<GpuAdapterInfo> {
    #[cfg(windows)]
    {
        windows::gpu_inventory().0
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

fn classify_gpu(name: &str, provider: &str, device: &str) -> (GpuVendor, bool) {
    use GpuVendor::*;
    let name = name.to_ascii_lowercase();
    let desc = format!("{name} {provider} {device}").to_ascii_lowercase();
    if [
        "mumu",
        "virtual",
        "basic display",
        "basic render",
        "remote display",
        "vmware",
        "parallels",
        "indirect display",
        "hyper-v",
        "citrix",
        "mirage",
        "spacedesk",
    ]
    .iter()
    .any(|v| desc.contains(v))
    {
        return (Virtual, false);
    }
    if desc.contains("ven_10de") || desc.contains("nvidia") {
        return (Nvidia, !name.contains("tegra"));
    }
    if desc.contains("ven_1002")
        || desc.contains("amd")
        || desc.contains("radeon")
        || desc.contains("advanced micro devices")
    {
        let integrated_pci = device.to_ascii_lowercase().split(['&', '\\']).any(|part| {
            matches!(
                part,
                "dev_1681"
                    | "dev_15bf"
                    | "dev_15c8"
                    | "dev_1900"
                    | "dev_150e"
                    | "dev_1586"
                    | "dev_1638"
                    | "dev_1636"
                    | "dev_164c"
                    | "dev_164e"
                    | "dev_15d8"
                    | "dev_15dd"
                    | "dev_15e7"
                    | "dev_1506"
                    | "dev_163f"
                    | "dev_1507"
            )
        });
        let integrated_name = [
            "radeon(tm) graphics",
            "radeon 660m",
            "radeon 680m",
            "radeon rx 680 graphics",
            "radeon 740m",
            "radeon 760m",
            "radeon 780m",
            "radeon 880m",
            "radeon 890m",
        ]
        .iter()
        .any(|model| name.contains(model));
        if integrated_pci || integrated_name {
            return (Amd, false);
        }
        let discrete = [
            "radeon rx",
            "radeon(tm) rx",
            "radeon pro",
            "firepro",
            "radeon vii",
            "radeon 5",
            "radeon r9",
        ]
        .iter()
        .any(|v| name.contains(v))
            && (!name.contains("vega") || name.contains("vega 56") || name.contains("vega 64"));
        return (Amd, discrete);
    }
    if desc.contains("ven_8086") || desc.contains("intel") {
        // Core Ultra also brands its integrated graphics as Arc.
        let discrete = name
            .split_whitespace()
            .any(|word| matches!(word.as_bytes(), [b'a' | b'b', b'0'..=b'9', b'0'..=b'9', ..]))
            && name.contains("arc");
        return (Intel, discrete || name.contains("iris xe max"));
    }
    (Other, false)
}

/// RyzenAdj v0.19.0 lib/api.c setter dispatch. Firmware can still refuse a command.
pub fn hardware_capabilities(family: RyzenFamily) -> Capabilities {
    use RyzenFamily::*;
    let supported = family.is_ryzen_mobile_supported();
    let early = matches!(family, Raven | Picasso | Dali);
    let hints = supported && !matches!(family, DragonRange | FireRange);
    let co = supported && !early && family != Mendocino;
    let mut caps = Capabilities {
        stapm_limit: supported,
        fast_limit: supported,
        slow_limit: supported,
        tctl_temp: supported,
        stapm_time: supported,
        slow_time: supported,
        pm_table_telemetry: supported,
        igpu_clock: hints && !early,
        curve_optimizer_all_core: co,
        curve_optimizer_per_core: co,
        power_saving_hint: hints,
        max_performance_hint: hints,
        vrm_current_limits: supported,
        skin_temp_limits: matches!(
            family,
            Renoir
                | Lucienne
                | Cezanne
                | VanGogh
                | Rembrandt
                | Mendocino
                | Phoenix
                | HawkPoint
                | StrixPoint
        ),
        igpu_clock_range: early || family == Lucienne,
        fclk_clock_range: early,
        cpu_boost_mode: true,
        windows_power_plan: true,
        windows_power_mode: true,
        ..Default::default()
    };
    if !supported {
        caps.notes
            .push("CPU unsupported by RyzenAdj. Only Windows power settings are available.".into());
    }
    caps
}

pub fn effective_capabilities(family: RyzenFamily, backend_available: bool) -> Capabilities {
    if backend_available || !family.is_ryzen_mobile_supported() {
        return hardware_capabilities(family);
    }
    Capabilities {
        cpu_boost_mode: true,
        windows_power_plan: true,
        windows_power_mode: true,
        notes: vec!["SMU backend unavailable. Only Windows power settings are available.".into()],
        ..Default::default()
    }
}

/// Validates a user-configured backend binary path (`libryzenadj.dll` or `ryzenadj.exe`).
/// Rejects UNC/network paths, mismatched filenames, and non-trusted locations when elevated.
pub fn validate_backend_binary_path(
    raw: &str,
    expected_filename: &str,
    elevated: bool,
    exe_dir: Option<&Path>,
) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("{expected_filename} path cannot be empty."));
    }
    if trimmed.starts_with(r"\\") || trimmed.starts_with("//") {
        return Err(format!(
            "Network/UNC paths are not allowed for {expected_filename}."
        ));
    }
    let path = PathBuf::from(trimmed);
    let candidate = if path.is_dir() {
        path.join(expected_filename)
    } else {
        path
    };
    let file_name = candidate
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("Invalid path for {expected_filename}."))?;
    if !file_name.eq_ignore_ascii_case(expected_filename) {
        return Err(format!(
            "Configured file must be named '{expected_filename}', got '{file_name}'."
        ));
    }
    let canonical = candidate.canonicalize().map_err(|_| {
        format!(
            "{expected_filename} was not found at '{}'.",
            candidate.display()
        )
    })?;
    let canonical_str = canonical.to_string_lossy();
    if canonical_str.starts_with(r"\\?\UNC\") {
        return Err(format!(
            "Network/UNC paths are not allowed for {expected_filename}."
        ));
    }
    if !canonical.is_file() {
        return Err(format!("{} is not a regular file.", canonical.display()));
    }
    if elevated {
        let Some(base) = exe_dir.and_then(|d| d.canonicalize().ok()) else {
            return Err("Cannot verify trusted application directory while elevated.".into());
        };
        let libs = base.join("libs");
        let trusted = canonical.starts_with(&base) || canonical.starts_with(&libs);
        if !trusted {
            return Err(format!(
                "While running elevated, {expected_filename} must reside in '{}' or its 'libs' subfolder.",
                base.display()
            ));
        }
    }
    Ok(canonical)
}

fn discover_in_dir(dir: &Path, name: &str) -> Option<String> {
    let base = dir.canonicalize().ok()?;
    let libs_dir = dir.join("libs");
    let mut candidates = vec![dir.join(name), libs_dir.join(name)];
    if let Ok(entries) = std::fs::read_dir(&libs_dir) {
        let mut subdirs: Vec<PathBuf> = entries
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
            .map(|entry| entry.path())
            .collect();
        subdirs.sort();
        for sub in subdirs {
            candidates.push(sub.join(name));
        }
    }
    candidates.into_iter().find_map(|p| {
        if !p.is_file() {
            return None;
        }
        let canonical = p.canonicalize().ok()?;
        let valid = canonical.starts_with(&base)
            && !canonical.to_string_lossy().starts_with(r"\\?\UNC\")
            && canonical.is_file();
        valid.then(|| canonical.to_string_lossy().into_owned())
    })
}

fn locate(
    configured: Option<&str>,
    dir: Option<&Path>,
    name: &str,
    elevated: bool,
    warnings: &mut Vec<String>,
) -> Option<String> {
    if let Some(raw) = configured.filter(|s| !s.trim().is_empty()) {
        match validate_backend_binary_path(raw, name, elevated, dir) {
            Ok(p) => return Some(p.to_string_lossy().into_owned()),
            Err(err) => warnings.push(err),
        }
    }
    dir.and_then(|d| discover_in_dir(d, name))
}

pub fn detect_security_status(
    configured_dll: Option<&str>,
    configured_cli: Option<&str>,
) -> SecurityStatus {
    let exe = std::env::current_exe().ok();
    let dir = exe.as_deref().and_then(Path::parent);
    let mut status = SecurityStatus {
        vbs_status: u32::MAX,
        ..Default::default()
    };
    #[cfg(windows)]
    windows::security(&mut status);
    let mut path_warnings = Vec::new();
    status.ryzenadj_dll_found = locate(
        configured_dll,
        dir,
        "libryzenadj.dll",
        status.is_elevated,
        &mut path_warnings,
    );
    status.ryzenadj_cli_found = locate(
        configured_cli,
        dir,
        "ryzenadj.exe",
        status.is_elevated,
        &mut path_warnings,
    );
    status.warnings.extend(path_warnings);
    if !status.is_elevated {
        status
            .warnings
            .push("Process is not elevated. SMU access may be unavailable.".into());
    }
    if status.hvci_enabled {
        status.warnings.push(
            "Memory Integrity (HVCI) is enabled. Incompatible drivers may be blocked.".into(),
        );
    }
    if status.ryzenadj_dll_found.is_none() {
        status
            .warnings
            .push("libryzenadj.dll not found. Native SMU access unavailable.".into());
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;
    use RyzenFamily::*;
    #[test]
    fn amd_integrated_ids_take_precedence_over_rx_branding() {
        use GpuVendor::Amd;
        for (name, id) in [
            ("AMD Radeon RX 680 Graphics", r"PCI\VEN_1002&DEV_1681"),
            (
                "AMD Radeon RX Graphics",
                r"PCI\VEN_1002&DEV_15BF&SUBSYS_00000000",
            ),
            ("AMD Radeon RX 680 Graphics", ""),
            ("AMD Radeon 890M", ""),
        ] {
            assert_eq!(classify_gpu(name, "", id), (Amd, false));
        }
        for name in ["AMD Radeon RX 6600M", "AMD Radeon RX 7600S"] {
            assert_eq!(classify_gpu(name, "", ""), (Amd, true));
        }
    }

    #[test]
    fn cpuid_matrix() {
        assert_eq!(signature(0x00a40f41), (0x19, 68, 1)); // Ryzen 5 6600H
        for (f, m, expected) in [
            (23, 17, Raven),
            (23, 24, Picasso),
            (23, 32, Dali),
            (23, 96, Renoir),
            (23, 104, Lucienne),
            (23, 144, VanGogh),
            (23, 145, VanGogh),
            (23, 160, Mendocino),
            (25, 80, Cezanne),
            (25, 64, Rembrandt),
            (25, 68, Rembrandt),
            (25, 97, DragonRange),
            (25, 116, Phoenix),
            (25, 120, Phoenix),
            (25, 117, HawkPoint),
            (26, 32, StrixPoint),
            (26, 36, StrixPoint),
            (26, 68, FireRange),
            (26, 96, KrackanPoint),
            (26, 112, StrixHalo),
            (25, 69, Unsupported),
            (27, 68, Unsupported),
        ] {
            assert_eq!(classify_cpuid_family("AuthenticAMD", f, m), expected);
            assert_eq!(classify_cpuid_family("GenuineIntel", f, m), NonAmd);
        }
    }
    #[test]
    fn gates_smu_by_family_and_availability() {
        for family in [Raven, Picasso, Dali, Mendocino, NonAmd, Unsupported] {
            assert!(!hardware_capabilities(family).curve_optimizer_all_core);
        }
        let c = hardware_capabilities(Rembrandt);
        assert!(
            c.igpu_clock
                && c.curve_optimizer_all_core
                && c.curve_optimizer_per_core
                && c.power_saving_hint
                && c.max_performance_hint
                && c.pm_table_telemetry
        );
        for family in [DragonRange, FireRange] {
            let c = hardware_capabilities(family);
            assert!(c.curve_optimizer_all_core && !c.igpu_clock && !c.max_performance_hint);
        }
        for c in [
            effective_capabilities(Rembrandt, false),
            hardware_capabilities(NonAmd),
        ] {
            assert!(
                c.windows_power_plan
                    && c.windows_power_mode
                    && !c.stapm_limit
                    && !c.pm_table_telemetry
                    && !c.notes.is_empty()
            );
        }
    }
    #[test]
    fn gates_vrm_skin_and_clock_ranges_by_ryzenadj_dispatch() {
        for (family, vrm, skin, gfx, fclk) in [
            (Raven, true, false, true, true),
            (Picasso, true, false, true, true),
            (Dali, true, false, true, true),
            (Renoir, true, true, false, false),
            (Lucienne, true, true, true, false),
            (Cezanne, true, true, false, false),
            (VanGogh, true, true, false, false),
            (Rembrandt, true, true, false, false),
            (Mendocino, true, true, false, false),
            (Phoenix, true, true, false, false),
            (HawkPoint, true, true, false, false),
            (DragonRange, true, false, false, false),
            (KrackanPoint, true, false, false, false),
            (StrixPoint, true, true, false, false),
            (StrixHalo, true, false, false, false),
            (FireRange, true, false, false, false),
            (Unsupported, false, false, false, false),
            (NonAmd, false, false, false, false),
        ] {
            let c = effective_capabilities(family, true);
            assert_eq!(
                (
                    c.vrm_current_limits,
                    c.skin_temp_limits,
                    c.igpu_clock_range,
                    c.fclk_clock_range
                ),
                (vrm, skin, gfx, fclk),
                "{family:?}"
            );
            let c = effective_capabilities(family, false);
            assert!(
                !c.vrm_current_limits
                    && !c.skin_temp_limits
                    && !c.igpu_clock_range
                    && !c.fclk_clock_range
            );
        }
    }

    #[test]
    fn distinguishes_hybrid_graphics() {
        use GpuVendor::*;
        for (name, v, d) in [
            ("MuMuPlayer", Virtual, false),
            ("Microsoft Basic Display Adapter", Virtual, false),
            ("AMD Radeon(TM) Graphics", Amd, false),
            ("AMD Radeon 660M", Amd, false),
            ("AMD Radeon 680M", Amd, false),
            ("Radeon RX Vega 10 Graphics", Amd, false),
            ("AMD Radeon RX 6600M", Amd, true),
            ("NVIDIA GeForce RTX 3050 Laptop GPU", Nvidia, true),
            ("Intel(R) Arc(TM) A370M Graphics", Intel, true),
            ("Intel(R) Arc(TM) 140V GPU", Intel, false),
        ] {
            assert_eq!(classify_gpu(name, "", ""), (v, d), "{name}");
        }
    }

    #[test]
    fn locates_binaries_across_root_libs_and_subfolders() {
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ryzentunerz-hw-locate-{}-{nanos}",
            std::process::id()
        ));
        let libs = root.join("libs");
        let sub = libs.join("ryzenadj");
        std::fs::create_dir_all(&sub).unwrap();
        let _guard = Cleanup(root.clone());

        let sub_dll = sub.join("libryzenadj.dll");
        std::fs::write(&sub_dll, b"sub").unwrap();
        let mut warnings = Vec::new();
        let found_sub = locate(None, Some(&root), "libryzenadj.dll", true, &mut warnings);
        assert_eq!(
            found_sub,
            Some(
                sub_dll
                    .canonicalize()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            )
        );
        assert!(warnings.is_empty());

        let libs_dll = libs.join("libryzenadj.dll");
        std::fs::write(&libs_dll, b"libs").unwrap();
        let found_libs = locate(None, Some(&root), "libryzenadj.dll", true, &mut warnings);
        assert_eq!(
            found_libs,
            Some(
                libs_dll
                    .canonicalize()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            )
        );

        let root_dll = root.join("libryzenadj.dll");
        std::fs::write(&root_dll, b"root").unwrap();
        let found_root = locate(None, Some(&root), "libryzenadj.dll", true, &mut warnings);
        assert_eq!(
            found_root,
            Some(
                root_dll
                    .canonicalize()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            )
        );
    }
}
pub(crate) mod smbios;
