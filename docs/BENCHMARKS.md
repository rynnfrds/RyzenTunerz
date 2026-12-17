# Benchmark and Resource Usage Report

## Measurement scope

The resource benchmark script runs the release Core and UI binaries with mock hardware. Both runs below used the same 10-second idle duration and the same benchmark script. The pre-edit JSON is the supplied baseline from commit 3037917; the after run used HEAD 2519ebf.

This measures process startup, named-pipe readiness, idle CPU and memory, UI open/close behavior, and binary sizes. The mock backend does not perform live hardware tuning. These numbers are not game FPS, tuning efficacy, or live hardware performance measurements.

## Before and after

| Metric | Before, 3037917 | After, 2519ebf | Change |
|---|---:|---:|---:|
| Mode | mock | mock | — |
| Idle duration | 10 s | 10 s | — |
| Startup to IPC ready | 498 ms | 242 ms | -256 ms |
| Idle CPU | 0% | 0% | 0 pp |
| Core idle private working set | 4.09 MB | 1.56 MB | -2.53 MB |
| Core idle working set | 10.85 MB | 10.25 MB | -0.60 MB |
| Core idle private commit | 2.19 MB | 2.27 MB | +0.08 MB |
| UI open working set | 98.65 MB | 93.43 MB | -5.22 MB |
| UI open private working set | 71.80 MB | 63.88 MB | -7.92 MB |
| Core working set while UI is open | 10.90 MB | 10.46 MB | -0.44 MB |
| Core working set after UI closes | 10.94 MB | 10.46 MB | -0.48 MB |
| Core private working set after UI closes | 4.10 MB | 1.62 MB | -2.48 MB |
| Core release binary | 1.35 MB | 1.91 MB | +0.56 MB |
| UI release binary | 4.77 MB | 5.17 MB | +0.40 MB |
| Combined release binaries | 6.12 MB | 7.08 MB | +0.96 MB |
| UXTU folder contents found by the script | 0.14 MB | 0.14 MB | 0.00 MB |

The after-run idle CPU value did not exceed the 0.2% flag threshold. Core idle private working set decreased by 2.53 MB, so it did not trigger the 5 MB increase threshold.

## Safe host smoke test

The command reads host hardware and Windows status, then runs the tuning, consent, IPC, and OEM-restore checks through mock providers. No hardware mutations were performed. The following is the release executable's stdout from this run:

~~~text
=== RyzenTunerz Smoke Test (Safe Mock Mode) ===
CPU Brand      : AMD Ryzen 5 6600H with Radeon Graphics
CPU Family     : Rembrandt (Zen 3+ / Ryzen 6000 Mobile) (0x19 Model 68 Step 1)
Cores          : 6 physical / 12 logical
GPUs           : 2 (has_dgpu=false)
Elevated       : false
VBS / HVCI     : vbs=0 hvci=false
PawnIO         : installed=true running=true
libryzenadj    : None
Win Power      : plan='GameTurbo' mode='Balanced' ac=true battery=Some(98)%
Memory         : 16384 MiB installed, 14075 MiB usable, LPDDR5, Some(6400) MT/s, Some(128) reported data bits
Chassis        : ADVAN 1701 (BIOS 6.03)
Cooling        : Cooling is managed by OEM firmware. This system has no verified fan RPM monitoring or fan control interface in RyzenTunerz.
ADLX status    : available=true initialized=true DLL=Some("C:\\WINDOWS\\system32\\amdadlx64.dll") error=None
ADLX GPU       : Some(AdlxGpuState { gpu_name: "AMD Radeon RX 680 Graphics", driver_version: Some("32.0.13031.3015"), is_apu: true, usage_percent: Some(100.0), clock_mhz: Some(1900.0), temp_c: Some(73.0), hotspot_temp_c: None, power_w: Some(36.0), vram_used_mb: Some(1718.0), fan_rpm: None, settings_3d: Adlx3DSettings { anti_lag: Some(false), radeon_boost: Some(false), radeon_boost_min_res_pct: Some(50), radeon_chill: Some(false), chill_min_fps: Some(75), chill_max_fps: Some(140), frtc_enabled: Some(false), frtc_fps: Some(60), image_sharpening: Some(false), sharpening_pct: Some(80) } })
ADLX caps      : AdlxCapabilities { gpu_metrics: true, gpu_usage: true, gpu_clock: true, gpu_temp: true, gpu_hotspot_temp: false, gpu_power: true, gpu_vram: true, fan_speed: false, anti_lag: true, radeon_boost: true, radeon_chill: true, frtc: true, image_sharpening: true, gpu_tuning: false, vram_tuning: false, fan_control: false }
ADLX limit     : Manual GPU clock tuning is unavailable on this GPU with its current firmware and driver.
ADLX limit     : Manual VRAM tuning is unavailable on this GPU with its current firmware and driver.
ADLX limit     : Manual GPU fan control is unavailable on this GPU with its current firmware and driver.
Mock Apply     : profile='gaming' entries=5 rejections=0
Consent Gate   : CO status=Some(SkippedNoConsent)
IPC Round-Trip : OK
OEM Restore    : entries=31 status_ok=true
Smoke test completed cleanly (zero hardware mutations performed).
~~~

The smoke test confirms read-only host detection and mock-mode behavior only. Its OEM restore result is not a physical restore test.

## Portable distribution sizes

The distribution was built with `powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\package-portable.ps1 -SkipBuild`. The measured folder contains 33 files. It includes pre-existing files under `libs` and a `RyzenTunerz.lnk` shortcut; the packaging script does not fetch these files and preserves existing output files unless `-CleanLibs` is specified. Optional AMD ADLX and PresentMon binaries were not included. Sizes below are exact bytes; total is **8,079,687 bytes (8.080 MB / 7.705 MiB)**.

| Package file | Bytes |
|---|---:|
| `config.example.toml` | 3,452 |
| `docs/ARCHITECTURE.md` | 8,416 |
| `docs/BENCHMARKS.md` | 7,783 |
| `docs/BUILD.md` | 3,565 |
| `docs/FEATURE_SUPPORT_MATRIX.md` | 9,924 |
| `docs/HARDWARE_COMPATIBILITY.md` | 6,035 |
| `docs/TROUBLESHOOTING.md` | 5,978 |
| `LICENSE` | 1,925 |
| `README.md` | 5,810 |
| `RyzenTunerz.lnk` | 1,175 |
| `ryzentunerz.exe` | 1,998,336 |
| `ryzentunerz-ui.exe` | 5,422,592 |
| `libs/libryzen/inpoutx64.dll` | 98,304 |
| `libs/libryzen/libryzenadj.dll` | 58,368 |
| `libs/libryzen/libryzenadj.lib` | 21,652 |
| `libs/libryzen/ryzenadj.h` | 6,865 |
| `libs/libryzen/WinRing0x64.dll` | 62,976 |
| `libs/libryzen/WinRing0x64.sys` | 14,544 |
| `libs/ryzenadj/debug.txt` | 0 |
| `libs/ryzenadj/demo.bat` | 100 |
| `libs/ryzenadj/inpoutx64.dll` | 98,304 |
| `libs/ryzenadj/installServiceTask.bat` | 1,201 |
| `libs/ryzenadj/libryzenadj.dll` | 58,368 |
| `libs/ryzenadj/pmtable-example.py` | 2,069 |
| `libs/ryzenadj/readjust.py` | 2,345 |
| `libs/ryzenadj/readjustService.ps1` | 10,930 |
| `libs/ryzenadj/result.txt` | 0 |
| `libs/ryzenadj/ryzenadj.exe` | 87,552 |
| `libs/ryzenadj/RyzenAdjServiceTask.xml` | 1,577 |
| `libs/ryzenadj/RyzenAdjServiceTask.xml.template` | 1,504 |
| `libs/ryzenadj/uninstallServiceTask.bat` | 517 |
| `libs/ryzenadj/WinRing0x64.dll` | 62,976 |
| `libs/ryzenadj/WinRing0x64.sys` | 14,544 |
| **Total (33 files)** | **8,079,687** |

## Direct dependencies from the workspace manifests

The version values below are the semver requirements declared in Cargo.toml, not resolved Cargo.lock versions.

| Crate | Direct dependencies |
|---|---|
| ryzentunerz-common | serde 1.0 with derive; serde_json 1.0; thiserror 2.0 |
| ryzentunerz-core | ryzentunerz-common (workspace path); serde 1.0; serde_json 1.0; toml 1.0; libloading 0.9; thiserror 2.0; windows-sys 0.61 |
| ryzentunerz-ui | ryzentunerz-common (workspace path); egui 0.38; eframe 0.38; serde 1.0; serde_json 1.0; toml 1.0; windows-sys 0.61 |

The workspace eframe dependency disables default features and enables glow, default_fonts, accesskit, and clipboard. The Core windows-sys dependency enables Win32 Foundation, GDI, Media, Security, Storage/FileSystem, ETW, ToolHelp, IO, LibraryLoader, Performance, Pipes, Power, ProcessStatus, Registry, RemoteDesktop, SystemInformation, Threading, Accessibility, KeyboardAndMouse, Shell, and WindowsAndMessaging APIs. The UI windows-sys dependency enables Win32 Foundation, Storage/FileSystem, Pipes, Threading, Controls/Dialogs, Shell, and WindowsAndMessaging APIs.

The release profile sets opt-level = "z", LTO, strip, one codegen unit, and panic = "abort". No UXTU runtime comparison was made by this benchmark script.
