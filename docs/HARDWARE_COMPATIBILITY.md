# Hardware Compatibility and Verification

## Testbed observation

The release smoke test on 2026-12-17 performed read-only host detection and then mock tuning checks. The host was reported as an ADVAN 1701 with an AMD Ryzen 5 6600H (Rembrandt, Family 0x19, Model 68, Step 1), 6 physical / 12 logical cores, and two enumerated display adapters with has_dgpu=false.

The smoke output reported:

- Windows power plan GameTurbo, Power Mode Balanced, AC connected, battery at 98%.
- PawnIO installed and running; libryzenadj was not found. The process was not elevated and HVCI was false.
- 16,384 MiB installed RAM, 14,075 MiB usable, LPDDR5 at 6,400 MT/s, and a firmware-reported aggregate data width of 128 bits.
- Chassis ADVAN 1701, BIOS 6.03. Cooling is managed by OEM firmware, with no verified fan RPM or control interface in RyzenTunerz.

These are host observations from a safe smoke run. They do not verify physical tuning writes.

## AMD APU and GPU classification

Windows adapter enumeration records the display name, vendor, discrete/integrated classification, and PCI matching ID. The classifier test covers the integrated AMD APU pairing:

- PCI ID: PCI\VEN_1002&DEV_1681
- Display name: AMD Radeon RX 680 Graphics
- Classification: AMD integrated adapter, not a discrete GPU

The release smoke output identified the live ADLX adapter as AMD Radeon RX 680 Graphics. The smoke transcript does not print its PCI ID; the exact ID/name pairing above is covered by the source classifier test.

## Optional AMD ADLX probe

The read-only host probe loaded amdadlx64.dll from the Windows system directory. It identified AMD Radeon RX 680 Graphics, driver 32.0.13031.3015, as an APU. One sampled telemetry reading was 100% usage, 1,900 MHz, 73 C, 36 W, and 1,718 MiB VRAM use. These values are a point-in-time sample, not a performance claim.

The driver reported support for five Radeon 3D controls: Anti-Lag, Radeon Boost, Radeon Chill, Frame Rate Target Control (FRTC), and Image Sharpening. GPU usage, clock, temperature, power, and VRAM metrics were also available. The probe reported no hotspot temperature, fan RPM, manual GPU clock tuning, VRAM tuning, or fan control. Those controls are unavailable on this testbed with its current OEM firmware and driver.

ADLX is optional. When the AMD driver DLL or a required interface is absent, the core keeps running and reports the feature unavailable. Settings are checked against ADLX readback when the driver advertises support; physical setting changes were not attempted by the smoke test.

## Windows PPM and autonomous CPPC

Windows processor power settings are separate from RyzenAdj SMU controls. The core reads and writes the active power plan through powrprof.dll and capability-gates individual settings for AC and DC. Depending on the active plan, this can include boost mode, minimum/maximum processor state, maximum frequency, EPP, performance scaling policy and thresholds, scaling intervals, and core-parking policy.

Windows can also expose whether autonomous CPPC is enabled for the active power source. When enabled, hardware chooses instantaneous performance within the Windows policy. An EPP or boost-policy request is therefore a policy input, not a fixed clock command or guaranteed benchmark improvement. Firmware and plan support can clamp, reject, or omit individual settings; the UI reports the resulting readback.

## Memory topology and shared bandwidth

SMBIOS reports LPDDR5-6400 and 128 aggregate data bits on this host. The tool sums firmware-reported device data widths when available. It does not infer channel count from the number of SMBIOS devices: DDR5 DIMMs can expose two 32-bit subchannels, and LPDDR5 device records can represent subchannels independently. Device count alone does not establish memory-controller channel count or board wiring.

Integrated Radeon graphics share system memory bandwidth with the CPU. The displayed theoretical bandwidth is an estimate based on reported width and transfer speed; it is not a measured application throughput result. Installed-to-usable capacity differences also include hardware reservations.

## Cooling and firmware policy

The host's cooling report identifies chassis and BIOS strings from SMBIOS. No verified fan sensor or fan control endpoint was available during the probe. RyzenTunerz does not issue speculative embedded-controller writes; the OEM firmware remains responsible for cooling policy.

Fan telemetry may be enriched by ADLX when that driver reports a GPU fan sensor. That capability is independent from fan-control support.

## Ryzen tuning coverage and limits

The hardware layer classifies supported AMD Ryzen Mobile families and obtains setter capabilities from the RyzenAdj v0.19.0 family mapping. A capability flag means a control is exposed by the software/backend combination; laptop BIOS and firmware may still clamp or reject a write.

Tuning behavior depends on the active backend:

- A compatible runtime libryzenadj library is required for native SMU operations; a RyzenAdj CLI can serve as fallback.
- If the SMU backend is absent, rejected by Windows security, or unavailable for the processor, PowerOnly mode retains Windows power settings, tray functions, and telemetry that Windows exposes.
- Curve Optimizer and iGPU clock changes require explicit user consent. Family capability checks, safety bounds, and current PM-table readback still apply.
- Clock ranges without PM-table readback are shown as unverified. They are not described as measured hardware outcomes.

## Driver security

RyzenTunerz does not bundle an unsigned kernel driver and does not require disabling Windows security protections. It reports elevation, VBS/HVCI status, PawnIO service state, and RyzenAdj backend discovery.

If a third-party tuning driver is blocked, keep HVCI, VBS, Memory Integrity, and Microsoft Defender protections enabled. Use PowerOnly mode or a trusted, signed, platform-compatible backend when available. See [TROUBLESHOOTING.md](TROUBLESHOOTING.md).
