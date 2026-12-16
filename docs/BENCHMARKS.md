# Benchmark & Resource Usage Report

All figures below were measured directly on compiled release binaries (`opt-level = "z"`, `lto = true`, `strip = true`, `codegen-units = 1`, `panic = "abort"`). No synthetic, extrapolated, or unverified metrics are included.

## Testbed Hardware & OS

- **Device:** ADVAN 1701 Laptop
- **CPU:** AMD Ryzen 5 6600H with Radeon Graphics (`Rembrandt`, Family `0x19`, Model `68`, Stepping `1`, 6C / 12T)
- **RAM:** 16 GB (13.75 GB usable)
- **OS:** Windows 11 Pro `10.0.22621` Build `22621` (`x86_64`)

## Methodology

Run via `scripts\benchmark.ps1 -IdleSeconds 15` against post-hardening commit `487571c`:
1. Launches `target\release\ryzentunerz.exe --mock --config <temp.toml>` (adaptive OFF, `MockHardwareBackend` + `MockPowerProvider`, zero host hardware writes).
2. Measures wall-clock time until `\\.\pipe\RyzenTunerzIpcMock` becomes ready.
3. Waits 1.5 s to settle, then samples `Working Set - Private`, `WorkingSet64`, `PrivateMemorySize64`, and `TotalProcessorTime` every 1 s across a 15 s idle window.
4. Launches `target\release\ryzentunerz-ui.exe --pipe \\.\pipe\RyzenTunerzIpcMock`, waits 2.5 s for live IPC + OpenGL render, measures GUI + Core memory, closes the GUI window via `CloseMainWindow()`, waits 1 s, and re-measures Core memory.

---

## Measured Results (`2026-12-16 16:36:02 +07:00`)

| Metric | Target | Measured (`--mock`) | Notes |
|---|---|---|---|
| **Binary Size (`ryzentunerz.exe`)** | Minimal | **1.07 MB** | Core daemon + Win32 tray + IPC |
| **Binary Size (`ryzentunerz-ui.exe`)** | Minimal | **4.37 MB** | On-demand `egui` + `eframe` + `glow` GUI |
| **Combined Portable Binary Size** | Minimal | **5.44 MB** | Excludes optional user-supplied `libryzenadj.dll` |
| **Startup Time to IPC Ready** | Fast | **183 ms** | Includes hidden Win32 tray HWND & Named Pipe creation |
| **Idle CPU Usage (15 s, Adaptive OFF)** | ~0% | **0%** | Event-driven `mpsc::recv()` parks thread with zero polling |
| **Core Private Working Set (Idle)** | < 10 MB | **1.68 MB** | Dedicated process memory excluding shared Win32 DLL pages |
| **Core Total Working Set (Idle)** | Low | **10.82 MB** | Includes shared OS system DLLs (`user32`, `gdi32`, `powrprof`, etc.) |
| **Core Private Commit (Idle)** | Low | **3.06 MB** | Virtual private commit |
| **GUI Open Private Working Set (`ryzentunerz-ui.exe`)** | On-demand | **64.04 MB** | OpenGL/eframe surface + live IPC polling |
| **GUI Open Total Working Set (`ryzentunerz-ui.exe`)** | On-demand | **96.79 MB** | Only resident while configuration window is open |
| **Core Working Set During GUI Open** | Stable | **11.00 MB** | Core unaffected by GUI rendering |
| **Core Private Working Set After GUI Closed** | < 10 MB | **1.76 MB** | GUI process terminated (`0 MB` GUI RAM) |

---

## Read-Only Host Smoke Test (`ryzentunerz.exe --smoke-test`)

Verified on the physical host immediately prior to benchmarking:
- `CPU Brand`: `AMD Ryzen 5 6600H with Radeon Graphics`
- `CPU Family`: `Rembrandt (Zen 3+ / Ryzen 6000 Mobile) (0x19 Model 68 Step 1)`
- `Cores`: `6 physical / 12 logical`
- `Elevated`: `false`, `hvci=false`, `PawnIO`: `installed=true running=true`, `libryzenadj=None`
- `Win Power`: `plan='Laptop'`, `mode='Best Performance'`
- `Mock Apply (gaming)` -> `Consent Gate (SkippedNoConsent)` -> `IPC Round-Trip (OK)` -> `OEM Restore (entries=7, status_ok=true)`.

---

## Comparison Note Regarding UXTU

On the test machine, `C:\Program Files\JamesCJ60\Universal x86 Tuning Utility` contained only **0.14 MB** of JSON preset files (`adaptivePresets.json`, `apuPresets.json`, `gameData.json`, `ScaleModels.json`) without the main executable present in that folder. Because the UXTU application binary was not available to run in a side-by-side test, no UXTU runtime RAM/CPU comparison numbers are claimed or estimated here.

---

## Direct Dependency Footprint

**`ryzentunerz-core` direct dependencies:**
- `ryzentunerz-common` (`serde`, `serde_json`, `thiserror`)
- `libloading` (`0.9.1`)
- `serde` (`1.0.230`)
- `serde_json` (`1.0.157`)
- `thiserror` (`2.0.21`)
- `toml` (`1.2.3+spec-1.1.0`)
- `windows-sys` (`0.61.2`)

**`ryzentunerz-ui` direct dependencies:**
- `ryzentunerz-common`
- `eframe` (`0.38.1`, `default-features = false`, features: `glow`, `default_fonts`, `accesskit`, `clipboard`)
- `egui` (`0.38.1`)
- `serde`, `serde_json`, `toml`, `windows-sys`

Zero async runtimes (`tokio`), HTTP clients, WebView2/Electron hosts, WMI crates, or `.NET` runtimes are used.
