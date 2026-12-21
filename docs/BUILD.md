# Build and Packaging

## Prerequisites

- Windows x64
- Rust and Cargo; the current verification environment used rustc 1.100.1 and cargo 1.100.1
- Visual Studio Build Tools with the MSVC x64 linker and Windows SDK
- PowerShell 5.1 or newer for the packaging and benchmark scripts

## Workspace verification

Run from the repository root:

~~~powershell
cargo fmt --all -- --check
cargo check --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --release
~~~

The tests exercise mock providers and safety logic. They do not perform physical SMU writes or change the host Windows power plan.

## Release build

~~~powershell
cargo build --workspace --release
~~~

The two binaries are written to target/release:

- ryzentunerz.exe: background core, tray, event processing, and IPC.
- ryzentunerz-ui.exe: on-demand desktop UI.

The workspace release profile optimizes for binary size, enables LTO and stripping, uses one codegen unit, and aborts on panic.

## Portable package

Build and package the distribution:

~~~powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\package-portable.ps1
~~~

If release binaries already exist:

~~~powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\package-portable.ps1 -SkipBuild
~~~

The output defaults to dist/RyzenTunerz-portable. It includes the two internal executables, a `Start RyzenTunerz.cmd` launcher, README, LICENSE, config.example.toml, documentation, and a libs directory. Run the launcher to open the UI and start the background core automatically. Keep the whole folder together when moving the app. The repository ignores dist/. The script does not fetch optional runtime components. It preserves files already in the output's libs directory unless -CleanLibs is specified; the measured workspace package contains pre-existing RyzenAdj support files. See [BENCHMARKS.md](BENCHMARKS.md) for that package's inventory.

A compatible libryzenadj.dll can be supplied beside ryzentunerz.exe or in libs/. It is loaded dynamically. A RyzenAdj CLI can also be selected in Settings. Use only trusted binaries; elevated mode restricts configured backend paths to trusted application locations.

## Optional GPU and frame-capture components

- **AMD ADLX:** amdadlx64.dll is optional and is normally installed with the AMD Adrenalin graphics driver. RyzenTunerz loads it dynamically from the Windows system directory. Without a compatible DLL or supported interface, ADLX features remain unavailable.
- **PresentMon:** PresentMon.exe is optional. Configure presentmon_path in config or select its path in Settings. The executable may also be auto-discovered in supported locations. If it is unavailable or fails to start, benchmark capture falls back to Native ETW.
- **Native ETW:** live frame capture may require running the core as Administrator. Use the in-app elevation action when needed. The --mock benchmark path does not test physical ETW capture.

## Safe smoke and resource benchmark

The release smoke command reads host hardware and Windows state, then runs writes only through mock providers:

~~~powershell
.\target\release\ryzentunerz.exe --smoke-test
~~~

Measure process and UI overhead in mock mode:

~~~powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\benchmark.ps1 -IdleSeconds 10
~~~

This script does not benchmark live game performance or hardware tuning effectiveness.

## Windows security

RyzenTunerz does not ask users to disable HVCI, VBS, Memory Integrity, or Defender protections. If a third-party driver is blocked, use PowerOnly mode or a trusted, signed, platform-compatible backend. See [TROUBLESHOOTING.md](TROUBLESHOOTING.md).
