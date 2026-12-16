use ryzentunerz_common::{
    Capabilities, GpuAdapterInfo, GpuVendor, HardwareInfo, RyzenFamily, SecurityStatus,
};
use std::path::{Path, PathBuf};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::discrete_luids;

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
    let topology = windows::topology();
    #[cfg(not(windows))]
    let topology = None;
    (info.logical_cores, info.physical_cores) = topology.unwrap_or_else(|| {
        let count = std::thread::available_parallelism().map_or(1, |n| n.get() as u32);
        (count, count)
    });
    info.gpus = detect_gpus();
    info.has_dgpu = info.gpus.iter().any(|gpu| gpu.is_discrete);
    info
}

pub fn detect_gpus() -> Vec<GpuAdapterInfo> {
    #[cfg(windows)]
    {
        windows::gpus()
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
        cpu_boost_mode: true,
        windows_power_plan: true,
        windows_power_mode: true,
        notes: Vec::new(),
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

fn locate(configured: Option<&str>, dir: Option<&Path>, name: &str) -> Option<String> {
    configured
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .map(|p| if p.is_dir() { p.join(name) } else { p })
        .into_iter()
        .chain(
            dir.into_iter()
                .flat_map(|d| [d.join(name), d.join("libs").join(name)]),
        )
        .find(|p| p.is_file())
        .and_then(|p| p.canonicalize().ok())
        .map(|p| p.to_string_lossy().into_owned())
}

pub fn detect_security_status(
    configured_dll: Option<&str>,
    configured_cli: Option<&str>,
) -> SecurityStatus {
    let exe = std::env::current_exe().ok();
    let dir = exe.as_deref().and_then(Path::parent);
    let mut status = SecurityStatus {
        vbs_status: u32::MAX,
        ryzenadj_dll_found: locate(configured_dll, dir, "libryzenadj.dll"),
        ryzenadj_cli_found: locate(configured_cli, dir, "ryzenadj.exe"),
        ..Default::default()
    };
    #[cfg(windows)]
    windows::security(&mut status);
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
}
