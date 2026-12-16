# RyzenTunerz Architecture

RyzenTunerz follows a strict process and module separation designed around **event-driven execution**, **zero idle GUI rendering**, and **explicit hardware safety invariants**.

## Workspace Structure

```text
crates/
├── ryzentunerz-common/   # Shared DTOs, unified tuning bounds, and JSON-line IPC codec
├── ryzentunerz-core/     # Background daemon, system tray, Win32 events, hardware & safety engine (`ryzentunerz.exe`)
└── ryzentunerz-ui/       # On-demand Swiss-editorial egui settings window (`ryzentunerz-ui.exe`)
```

### Why Two Binaries?
Keeping `egui` / `eframe` / `glow` / `winit` completely out of `ryzentunerz.exe` achieves two concrete benefits:
1. **Minimal Background Memory:** `ryzentunerz.exe` links only `std`, `serde`, `serde_json`, `toml`, `libloading`, `thiserror`, and `windows-sys`, keeping idle Private Working Set around **1.68 MB**.
2. **Zero GUI/GPU Overhead When Closed:** Closing the configuration window terminates `ryzentunerz-ui.exe` cleanly (`SetTelemetrySubscription { active: false }`), releasing all OpenGL contexts, font atlases, and window buffers immediately.

---

## Core Modules (`crates/ryzentunerz-core/src/`)

| Module | Responsibility |
|---|---|
| `core` | Single-instance Win32 mutex, `CoreApp` state orchestration, hardened Named Pipe IPC server (`ipc_server.rs`), independent adaptive deadline loop, CLI flags (`--mock`, `--smoke-test`, `--status`). |
| `hardware` | x86_64 `CPUID` family/model classification, GPU adapter classification from Windows display registry class keys, RyzenAdj capability gating, VBS/HVCI/PawnIO/elevation diagnostics, and elevated binary path validation. |
| `backend` | `HardwareBackend` trait with 4 implementations: `LibRyzenAdjBackend` (`libloading` FFI against `ryzenadj.h` v0.19.0), `RyzenAdjCliBackend`, `PowerOnlyBackend` (safe degradation), and `MockHardwareBackend`. |
| `safety` | Hard parameter bound checks, `STAPM <= Slow PPT <= Fast PPT` hierarchy verification (rejecting unverified partial writes via `UnverifiedHierarchy`), `co_all_core` encoding, explicit consent enforcement, post-apply PM readback (`RequestedVsActual`), sleep-reset detection, and OEM restoration. |
| `monitoring` | On-demand telemetry sampling (`GetSystemTimes` CPU delta, `GetSystemPowerStatus`, optional PDH GPU counter, backend PM table readback). Performs zero work when unsubscribed and adaptive is disabled. |
| `profiles` | Dynamic OEM-relative preset generation (`OEM Default`, `Eco`, `Balanced`, `Performance`, `Gaming`), custom CRUD, duplication, and TOML import/export. |
| `power` | `PowerProvider` trait separating Windows Power Plans (`PowerGetActiveScheme`, `PowerSetActiveScheme`, AC/DC processor boost/min/max, `PROCFREQMAX`, `CPMINCORES`) from Windows Power Mode overlays (`PowerGetEffectiveOverlayScheme` / `PowerSetActiveOverlayScheme`), plus `MockPowerProvider`. |
| `events` | Win32 power notifications (`WM_POWERBROADCAST`, `PowerSettingRegisterNotification`), zero-polling foreground process watcher (`SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` + `QueryFullProcessImageNameW`), priority rule matcher, and Windows Task Scheduler (`schtasks.exe`) startup integration. `core/app_boost.rs` manages temporary per-app priority, timer, and core-parking boosts with restore logic. |
| `adaptive` | Optional adaptive engine proposing bounded `stapm_limit_mw` adjustments using thermal hysteresis, CPU load hysteresis, cooldowns, AC/DC policy, and dGPU headroom caps. Separates `propose` from `record_outcome` so failed/clamped writes are tracked accurately. |
| `tray` | Native Win32 hidden window + `Shell_NotifyIconW` with dynamic 16x16 per-profile GDI icons (`CreateIconIndirect`, deterministic `DestroyIcon` cleanup) and full context menu. |
| `config` | Portable vs `%APPDATA%\RyzenTunerz\config.toml` resolution, atomic temp-file + `MoveFileExW` replacement, normalization, and corrupt TOML `.corrupt.<ts>.bak` recovery. |

---

## Event-Driven Execution Model

```text
  Win32 Tray / HWND Thread ──(TrayCommand)──┐
  SetWinEventHook + WM_POWERBROADCAST ──────┼──(mpsc channels)──► CoreApp Loop
  Named Pipe IPC Server ────────────────────┘                      │
                                                                   ├─ Adaptive OFF: blocking recv() -> 0% CPU
                                                                   └─ Adaptive ON : Independent Instant deadline
```

- **When Adaptive is OFF:** `CoreApp` blocks indefinitely on `core_rx.recv()`. Incoming tray clicks, system power broadcasts, foreground window changes, or IPC requests wake the thread immediately.
- **When Adaptive is ON:** `CoreApp` maintains an independent `next_adaptive_deadline: Option<Instant>` so periodic UI `GetStatus` queries cannot reset or starve adaptive intervals.

---

## IPC & Security Hardening

- **Isolated Endpoints:** Live daemon binds `\\.\pipe\RyzenTunerzIpc`; `--mock` binds `\\.\pipe\RyzenTunerzIpcMock` and keeps configuration in memory unless `--config` is explicitly provided.
- **Pipe ACLs & Remote Rejection:** `CreateNamedPipeW` enforces `PIPE_REJECT_REMOTE_CLIENTS` and an explicit SDDL security descriptor (`D:P(A;;GA;;;<USER_SID>)(A;;GA;;;SY)(A;;GA;;;BA)`), restricting access to the local owner, SYSTEM, and local Administrators.
- **Bounded Framing & Cancellable I/O:** Both server and UI enforce `MAX_IPC_FRAME_BYTES` (2 MiB) before scanning newlines, cap active pipe workers (`16`), poll via `PeekNamedPipe` for fast clean shutdown, and bound transactions with a 10-second deadline.
- **Elevated Binary Path Restriction:** When running elevated, IPC updates to `ryzenadj_dll_path` / `ryzenadj_cli_path` reject UNC/network paths, reject mismatched filenames, and restrict binaries to the application directory or its `libs\` subdirectory.
