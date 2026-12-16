# RyzenTunerz

**Maximum control, minimum overhead.**

RyzenTunerz is a lightweight, native Windows desktop tuning utility written in Rust for AMD Ryzen Mobile processors, built with **AMD Ryzen 5 6600H (Rembrandt)** as the primary target while supporting additional Ryzen Mobile families via capability detection.

It replaces heavy managed/browser-hosted runtimes (Electron, WebView2, `.NET`) with a strict two-process split:

- **`ryzentunerz.exe` (~1.07 MB):** Event-driven background core, native Win32 system tray (`Shell_NotifyIconW`), safety validator, OEM snapshot manager, and hardened Named Pipe IPC server. Uses **~1.68 MB Private Working Set** and **0% idle CPU** with zero GUI dependencies.
- **`ryzentunerz-ui.exe` (~4.37 MB):** On-demand Swiss-editorial `egui` settings application (`eframe` + `glow`). Launches only when opened from the tray and exits completely when closed, returning 100% of GUI and OpenGL memory back to the OS.

---

## Core Features

- **Hardware Capability Detection (`hardware`):** Native x86_64 `CPUID` detection matching RyzenAdj `v0.19.0` family tables (`Raven` through `FireRange`, with primary verification on `Rembrandt`), hybrid GPU detection (iGPU vs dGPU), and pre-flight Windows security diagnostics (token elevation, VBS/HVCI registry status, PawnIO service status, and `libryzenadj.dll` discovery).
- **Safety-First Hardware Tuning (`safety` & `backend`):**
  - Dynamically loads `libryzenadj.dll` (`LGPL-3.0`) at runtime (with `ryzenadj.exe` CLI fallback or safe `PowerOnly` degradation when absent/blocked).
  - Enforces family-specific bounds and `STAPM <= Slow PPT <= Fast PPT` hierarchy checks, refreshing PM-table readback before each power-limit write.
  - Distinguishes **Requested vs Actual Applied** limits via post-apply PM table readback (`Applied`, `ClampedByFirmware`, `RejectedByFirmware`, `Unsupported`, `SkippedNoConsent`).
  - Captures an initial **OEM Baseline Snapshot** with separate AC and DC Windows processor settings. At startup, verified PM-table limits can replace a matching fallback baseline. **Restore OEM Settings** uses the saved baseline.
  - Gates voltage/frequency overrides (**Curve Optimizer all-core**, **iGPU clock**, and **iGPU/FCLK min-max clock ranges**) behind explicit user consent.
  - Exposes capability-gated **VRM current limits (TDC/EDC VDD and SoC)**, **APU/dGPU skin temperature limits**, **SMU CPU power hints**, and **min/max iGPU and FCLK clock ranges** where RyzenAdj supports the detected family. Clock ranges report `NotVerified` because no PM readback exists.
  - Detects BIOS/EC resets after sleep/suspend (`WM_POWERBROADCAST`) and automatically re-applies verified limits when enabled.
- **OEM-Relative Performance Profiles (`profiles`):** Built-in presets (`OEM Default`, `Eco`, `Balanced`, `Performance`, `Gaming`) scale dynamically relative to your hardware's OEM baseline rather than hardcoding one universal TDP. Supports full Custom profile CRUD, duplication, and TOML import/export.
- **Ryzen 5 6600H reference bounds.** Rembrandt STAPM is capped at 54 W and Tctl at 95 °C. Fast and Slow PPT share a separate 90 W software ceiling. [Hardware Compatibility](docs/HARDWARE_COMPATIBILITY.md)
- **Separate Windows Power Plan & Power Mode (`power`):** Explicitly separates traditional Windows Power Plans (`PowerGetActiveScheme` / `PowerSetActiveScheme`, AC/DC `PROCBSTMODE`, `PROCTHROTTLEMIN`, `PROCTHROTTLEMAX`, `PROCFREQMAX`, `CPMINCORES`) from the Windows 10/11 Power Mode overlay slider (`PowerGetEffectiveOverlayScheme` / `PowerSetActiveOverlayScheme`). Optional per-profile **CPU max frequency** and **minimum unparked cores** are read back and included in OEM restore.
- **Event-Driven Per-App Profiles (`events`):** Uses `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` and `QueryFullProcessImageNameW` (zero polling, zero process injection) with priority-ordered rules and automatic previous-profile restoration when switching away. Rules can optionally apply a temporary **Game Boost** (process priority, temporary core parking disable through `CPMINCORES`, and a 1 ms timer request) while the matched app is focused and restore it on focus loss or normal daemon exit.
- **Optional Adaptive Performance (`adaptive`):** Disabled by default (stopping background telemetry completely when off). When enabled, applies bounded STAPM adjustments using thermal hysteresis, CPU load hysteresis, cooldowns, AC/DC policy, discrete GPU headroom yielding, and an independent timer deadline.
- **Native System Tray (`tray`):** Dynamic GDI icons reflecting the active profile, complete profile & Windows Power Mode menus, Adaptive toggle, and OEM Restore without spawning a GUI renderer.

---

## Measured Footprint (AMD Ryzen 5 6600H, Windows 11 Pro)

Measured on compiled release binaries (`opt-level = "z"`, `lto = true`, `strip = true`, `codegen-units = 1`, `panic = "abort"`) in `--mock` mode with adaptive disabled:

| Metric | Measured Result |
|---|---|
| `ryzentunerz.exe` Binary Size | **1.07 MB** |
| `ryzentunerz-ui.exe` Binary Size | **4.37 MB** (Total **5.44 MB**) |
| Startup Time to Named Pipe IPC Ready | **183 ms** |
| Background Idle CPU (15 s window, Adaptive OFF) | **0%** |
| Background Private Working Set (Idle) | **1.68 MB** (`10.82 MB` total WS, `3.06 MB` private commit) |
| GUI Open Private Working Set (`ryzentunerz-ui.exe`) | **64.04 MB** (`96.79 MB` total WS) |
| Background Private Working Set After Closing GUI | **1.76 MB** (`0 MB` GUI footprint) |

See [BENCHMARKS.md](docs/BENCHMARKS.md) for full methodology and caveats.

---

## Quick Start

### 1. Safe Evaluation (`--smoke-test` / `--mock`)
You can inspect real read-only hardware/security detection and test the full tray, IPC, and GUI without touching hardware registers or Windows power plans:

```powershell
# Read-only hardware & security probe + mock end-to-end verification
.\ryzentunerz.exe --smoke-test

# Launch background tray daemon in isolated --mock mode (uses \\.\pipe\RyzenTunerzIpcMock)
.\ryzentunerz.exe --mock
```

Click **Open Settings** in the system tray to open `ryzentunerz-ui.exe` connected to the mock daemon, or run `.\ryzentunerz-ui.exe --mock` standalone.

### 2. Live Hardware Mode
1. Obtain a compatible `libryzenadj.dll` (`v0.19.0`, `LGPL-3.0` from [FlyGoat/RyzenAdj](https://github.com/FlyGoat/RyzenAdj/releases)) and place it either next to `ryzentunerz.exe` or inside a `libs\` subfolder.
2. Run `ryzentunerz.exe` (elevated Administrator privileges are typically required by the underlying hardware driver for SMU mailbox writes).
3. If Windows Memory Integrity (HVCI) blocks `WinRing0x64.sys`, **do not disable Windows security protections**; see [HARDWARE_COMPATIBILITY.md](docs/HARDWARE_COMPATIBILITY.md) and [TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md).

---

## Documentation

- [Architecture Overview](docs/ARCHITECTURE.md)
- [Hardware Compatibility & Driver Security](docs/HARDWARE_COMPATIBILITY.md)
- [Benchmarks & Resource Footprint](docs/BENCHMARKS.md)
- [Build Instructions](docs/BUILD.md)
- [Troubleshooting Guide](docs/TROUBLESHOOTING.md)
- [Example Configuration](config.example.toml)

---

## References & Licensing

RyzenTunerz itself is dual-licensed under **MIT OR Apache-2.0** (see [LICENSE](LICENSE)).

Architectural inspiration and upstream references studied during development:
- [FlyGoat/RyzenAdj](https://github.com/FlyGoat/RyzenAdj) (`LGPL-3.0`) — CPUID family table, `ryzenadj.h` v0.19.0 ABI, SMU capability matrix; loaded dynamically at runtime when supplied by the user.
- [CPU-Monkey Ryzen 5 6600H](https://www.cpu-monkey.com/en/cpu-amd_ryzen_5_6600h) — primary-target reference specifications documented in [HARDWARE_COMPATIBILITY.md](docs/HARDWARE_COMPATIBILITY.md).
- [simosako/powermode-tray](https://github.com/simosako/powermode-tray) (`Apache-2.0`) — dynamic `powrprof.dll` Power Mode overlay resolution.
- [JamesCJ60/Universal-x86-Tuning-Utility](https://github.com/JamesCJ60/Universal-x86-Tuning-Utility) (`GPL-3.0`) — conceptual comparison for presets and adaptive workflows.
- [microsoft/windows-rs](https://github.com/microsoft/windows-rs) (`MIT OR Apache-2.0`) — `windows-sys` bindings.
- [emilk/egui](https://github.com/emilk/egui) (`MIT OR Apache-2.0`) — `egui` / `eframe` immediate-mode UI framework.
