# RyzenTunerz Architecture

## Workspace

| Crate | Responsibility |
|---|---|
| ryzentunerz-common | Shared v1 configuration and telemetry types, safety bounds, and JSON-line IPC codec. |
| ryzentunerz-core | Background daemon, Win32 tray and events, hardware services, policy enforcement, and named-pipe server. Builds ryzentunerz.exe. |
| ryzentunerz-ui | On-demand native egui/eframe application. Builds ryzentunerz-ui.exe. |

The UI uses a 12-page Swiss-editorial layout with Dark and Light themes. Its collapsible sidebar groups pages into Workspace, Performance, Analysis, and System. The core does not link the UI renderer.

## Core modules

| Module | Role |
|---|---|
| core | Owns CoreApp state, daemon lifecycle, event dispatch, and independent deadlines for adaptive tuning, watchdog checks, OSD, benchmark, and AutoTune work. |
| core/ipc_server | Local named-pipe server, bounded JSON-line framing, per-request routing, shutdown signaling, and client helper used by smoke verification. |
| core/performance | Coordinates benchmark and AutoTune sessions, target process handles, telemetry sampling, candidate application, and restoration. |
| core/app_boost | Applies and releases temporary foreground-app priority, timer, and core-parking requests. |
| hardware | CPUID family identification, RyzenAdj capability matrix, adapter classification, security status, and trusted backend path checks. |
| hardware/windows | Windows CPU topology and display-adapter inventory. |
| hardware/smbios | Read-only SMBIOS table retrieval and record parsing shared by memory and chassis diagnostics. |
| backend | HardwareBackend abstraction with dynamically loaded libryzenadj, RyzenAdj CLI, PowerOnly, and mock implementations. |
| safety | Validates family and value bounds, consent, power-limit hierarchy, current PM-table state, and requested-versus-actual readback. Captures and restores OEM snapshots. |
| profiles | Builds OEM-relative defaults and handles profile CRUD, TOML import/export, and duplication. |
| config | Resolves portable or per-user TOML, normalizes v1 values, writes atomically, and preserves invalid files before default recovery. |
| monitoring | Collects CPU, power, battery, GPU, and backend telemetry on demand. |
| adaptive | Classifies workload from smoothed observations and proposes bounded STAPM or optional PPM changes. Proposals are recorded only after their result is known. |
| adlx | Optionally loads amdadlx64.dll from the system directory, probes AMD GPU telemetry and Radeon 3D capabilities, applies supported settings, and checks readback. |
| benchmark | Calculates frame-time and FPS statistics and manages PresentMon, Native ETW, and mock capture implementations. |
| benchmark/presentmon | Discovers a trusted PresentMon.exe, reads its CSV stream, and collects per-process frame and optional GPU-busy data. |
| benchmark/etw_capture | Bridges Native ETW frame events from the shared ETW session into benchmark records. |
| diagnostics | Maintains an observation window and reports evidence-backed CPU, GPU, thermal, power, current, memory, background-activity, and frame-pacing findings. It does not apply tuning automatically. |
| diagnostics/foreground | Samples foreground-process CPU usage for diagnostics. |
| memory | Parses SMBIOS memory devices, reports physical-memory pressure and estimated bandwidth, and runs a 64 MiB local read/copy microbenchmark. |
| cooling | Reads SMBIOS chassis and BIOS strings and optionally enriches fan telemetry from ADLX. It does not write to an embedded controller. |
| power | Abstracts Windows power plans, overlays, AC/DC processor settings, and readback; also contains a mock provider. |
| power/win32 | Uses powrprof.dll APIs for power plans and processor settings, dynamically resolves overlay APIs, and reports active-source autonomous CPPC when available. |
| process_opt | Protects critical/system processes, validates affinity masks against topology, and tracks temporary process changes for restoration. |
| process_opt/win32 | Applies Windows process QoS, priority, CPU Sets, or a constrained process affinity mask. |
| events | Matches foreground executable rules and maps system events into core messages. |
| events/win32 | Receives foreground-window and power broadcasts, reads running processes, and manages startup task integration. |
| osd | Owns on-screen display state and telemetry summaries. |
| osd/etw | Captures frame statistics for the OSD and benchmark ETW paths. |
| tray | Owns tray view state, profile and power menus, and hotkey parsing. |
| tray/win32 | Implements the native Win32 notification area icon and window thread. |

## UI modules and pages

The UI entry point and IPC client live in main.rs and ipc_client.rs. The shared UI shell is in ui/mod.rs. It renders these 12 pages:

1. Overview
2. Live Monitoring
3. Power Tuning
4. Adaptive
5. Game Profiles
6. Windows Power
7. GPU Tuning
8. Diagnostics
9. Benchmarks
10. AutoTune
11. Hardware Info
12. Settings

The `design/*` modules are `tokens.rs`, `theme.rs`, `components.rs`, `charts.rs`, and `icons.rs`. They contain reusable color tokens, Dark/Light theme and font setup, controls and status elements, telemetry charts, and navigation icons. The sidebar can collapse while preserving page access.

The IPC worker polls status at 1-second intervals while idle and 500-millisecond intervals during a benchmark or AutoTune capture. It subscribes to telemetry while the window is open and stops the subscription when the UI exits.

## Event-driven execution

Tray commands, power notifications, foreground changes, and IPC requests are relayed to the core event loop over channels. When no feature has a pending deadline, the loop blocks on a channel receive. Adaptive tuning is disabled by default; when enabled, it uses its own deadline and configured idle/active interval instead of relying on UI polling. The benchmark and AutoTune deadlines are also processed by the core loop.

## Frozen IPC contract

Core and UI use the same public types from ryzentunerz-common. The contract is newline-delimited JSON over local Windows named pipes:

- Live endpoint: `\\.\pipe\RyzenTunerzIpc`
- Isolated mock endpoint: `\\.\pipe\RyzenTunerzIpcMock`
- Requests use a JSON cmd tag with snake_case variant names.
- Responses use a JSON type tag with snake_case variant names.
- A frame is limited to 2 MiB on both client and server.
- Request/response payloads include status, telemetry, profile and settings operations, power controls, diagnostics, benchmark and AutoTune actions, and shutdown.

There is no separate IPC protocol-version field. Configuration schema_version remains 1. Preserve existing tags, field meanings, and enum encodings; add optional fields with serde defaults so existing v1 files and clients continue to deserialize.

## Safety and rollback invariants

- Hardware settings are offered only when the detected family and backend report support. The core validates bounds and current values before a write.
- Power-limit writes are checked against the current PM table, including unchanged peer limits. The STAPM ≤ Slow PPT ≤ Fast PPT hierarchy is enforced; a missing required readback blocks an unsafe partial update.
- Curve Optimizer and iGPU clock writes require explicit consent. Settings without hardware readback remain marked unverified.
- Every attempted SMU setting is reported with requested value, actual readback when available, and firmware clamp/rejection status.
- OEM restore checks that the snapshot belongs to the current CPU family and brand, clamps values to current safety ceilings, and does not restore an undervolt or an unverified clock request.
- Windows PPM writes validate the request, reactivate the active plan, read values back, and attempt to restore prior indices if plan activation fails. Unsupported active-plan indices are reported as unsupported.
- AutoTune saves a backup, restores settings between trials, rejects unsafe or insufficiently measured candidates, and restores the original state on cancellation or failure. Other tuning commands stop AutoTune first.
- Per-app and background-process changes save original state and restore it on focus/configuration changes and normal shutdown. A forced daemon termination can prevent process or power-policy restoration.
- ADLX settings are capability-gated and checked against readback. No direct EC fan writes are issued.
