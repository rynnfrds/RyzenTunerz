# RyzenTunerz

RyzenTunerz is a native Windows tuning and telemetry utility for AMD Ryzen Mobile systems. It is written in Rust and separates a small background core from an on-demand egui desktop UI.

- **Core** runs the tray, hardware services, policy checks, and local IPC. It blocks on events while optional periodic features are disabled.
- **UI** opens only when needed. Its 12 pages use a Swiss-editorial layout, Dark and Light themes, and a collapsible sidebar grouped into Workspace, Performance, Analysis, and System.
- **Common** contains the shared v1 configuration types and frozen JSON-line IPC contract.

## Features

- **Capability-aware Ryzen tuning:** optional runtime loading of libryzenadj, a RyzenAdj CLI fallback, and PowerOnly mode when the SMU backend is missing or blocked. Requests are checked against family limits and current firmware readback. Curve Optimizer and iGPU clock requests require explicit consent.
- **Profiles and recovery:** OEM-relative built-in profiles, custom profile import/export, an OEM snapshot, sleep-resume recovery, and requested-versus-actual reporting for applied, clamped, rejected, unsupported, and unverified settings.
- **Windows processor power controls:** Windows Power Plan and Power Mode controls, plus AC/DC boost, EPP, scaling, frequency, and core-parking policies through powrprof.dll. Capabilities are checked against the active plan; autonomous CPPC status is reported when Windows exposes it.
- **Adaptive Performance and Intelligent APU Balancer:** optional, bounded power adjustments use thermal/load history, cooldowns, power source, and GPU signals. The APU balancing heuristic can preserve shared CPU/iGPU headroom when telemetry indicates a saturated integrated GPU. Its classification is a hypothesis to validate with a workload benchmark, not a promise of higher FPS.
- **Benchmarks and AutoTune:** PresentMon can be selected through presentmon_path or discovered as an optional executable. Native ETW is the fallback. AutoTune compares captured candidates, applies thermal and safety bounds, restores the original settings between trials, and leaves the winning candidate for explicit review.
- **Diagnostics:** bottleneck findings include the supporting measurements, observation period, and confidence. Findings are advisory and are not automatically applied.
- **AMD ADLX:** optional integration with amdadlx64.dll from the AMD driver provides GPU telemetry and capability-gated Radeon 3D controls. Manual GPU clock, VRAM, and fan control remain unavailable when the driver or firmware does not expose them.
- **Memory, cooling, and processes:** SMBIOS memory topology and chassis diagnostics; a local memory bandwidth microbenchmark; per-app High QoS/EcoQoS, CPU Sets, and constrained affinity options; and a background-process efficiency mode.
- **Honest capability reporting:** unavailable sensors and writes are shown as unavailable or unverified. SMBIOS device count is not treated as proof of memory channel topology. The Win11 timer note explains that a 1 ms request from the daemon does not guarantee a 1 ms timer for a game process.

## Measured --mock footprint

Release benchmark script, 10-second idle window, before commit 3037917 and after commit 2519ebf. The script measures process startup, IPC, UI lifetime, and memory with mock hardware. It does not measure live tuning or game performance.

| Metric | Before | After |
|---|---:|---:|
| Startup to IPC ready | 498 ms | 242 ms |
| Core idle CPU | 0% | 0% |
| Core idle private working set | 4.09 MB | 1.56 MB |
| Core idle working set | 10.85 MB | 10.25 MB |
| Core idle private commit | 2.19 MB | 2.27 MB |
| UI open working set | 98.65 MB | 93.43 MB |
| UI open private working set | 71.80 MB | 63.88 MB |
| Combined release binaries | 6.12 MB | 7.08 MB |

See [BENCHMARKS.md](docs/BENCHMARKS.md) for the full metric table, smoke-test transcript, package sizes, dependencies, and limitations.

## Quick start

### Safe evaluation

The smoke test reads host hardware and Windows state, then exercises tuning, consent, IPC, and OEM restore through the mock backend. It performs no hardware mutations.

~~~powershell
.\ryzentunerz.exe --smoke-test
.\ryzentunerz.exe --mock
~~~

The mock daemon uses a separate pipe. It can be paired with the UI started from the tray or with ryzentunerz-ui.exe --mock.

### Live system

Build or unpack the portable distribution, then run `Start RyzenTunerz.cmd` from its folder. It opens the UI and starts the background core automatically. Keep the entire folder together when moving the app. A compatible libryzenadj build is optional and required only for SMU tuning; Windows power controls can remain available in PowerOnly mode. Some hardware operations require Administrator elevation. Native ETW capture may also require elevation.

AMD ADLX and PresentMon are optional. ADLX is loaded from the AMD driver installation when available. PresentMon can be configured in Settings or with presentmon_path; native ETW is used when PresentMon is not available.

Never disable Windows HVCI, VBS, Memory Integrity, or Defender protections to make a tuning driver load. See [HARDWARE_COMPATIBILITY.md](docs/HARDWARE_COMPATIBILITY.md) and [TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md).

## Documentation

- [Architecture](docs/ARCHITECTURE.md)
- [Hardware compatibility](docs/HARDWARE_COMPATIBILITY.md)
- [Benchmarks and resource usage](docs/BENCHMARKS.md)
- [Build and packaging](docs/BUILD.md)
- [Troubleshooting](docs/TROUBLESHOOTING.md)
- [Feature support matrix](docs/FEATURE_SUPPORT_MATRIX.md)
- [Example v1 configuration](config.example.toml)

## Licensing

RyzenTunerz is dual-licensed under MIT OR Apache-2.0. The packaging script does not fetch optional runtime components such as libryzenadj or PresentMon. It preserves files already placed in the portable output's `libs` directory unless `-CleanLibs` is used. Consult upstream licenses before redistribution.
