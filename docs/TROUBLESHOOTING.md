# Troubleshooting Guide

## Core reports PowerOnly or cannot find libryzenadj

PowerOnly means RyzenTunerz did not initialize an SMU backend. Windows power-plan controls, telemetry exposed by Windows, tray commands, and the mock path can remain available.

For live Ryzen SMU tuning, provide a compatible libryzenadj.dll beside the core executable or in libs/, or configure its path in Settings. A RyzenAdj CLI can be configured as fallback. Only load binaries from sources you trust. Elevated mode restricts configured backend paths.

## Driver blocked by HVCI, VBS, Memory Integrity, or Defender

Keep Windows HVCI, VBS, Memory Integrity, and Defender protections enabled. RyzenTunerz does not bypass these protections and does not require disabling them. If a third-party driver is blocked, continue in PowerOnly mode or use a trusted, signed, platform-compatible backend when available.

The core reports elevation, VBS/HVCI state, PawnIO service status, and backend discovery to help identify why a driver did not load.

## AMD ADLX is unavailable or some GPU fields are blank

ADLX is optional and requires a compatible amdadlx64.dll supplied by the AMD Adrenalin graphics driver. If the library or an interface is missing, RyzenTunerz reports ADLX unavailable while the rest of the core continues to operate.

ADLX capabilities vary by GPU, driver, and OEM firmware. Missing hotspot temperature or fan RPM means the driver did not expose that metric. Manual GPU clock, VRAM, and fan settings are disabled when ADLX reports them unsupported. RyzenTunerz does not guess fan RPM or write to an EC.

## PresentMon is missing or benchmark capture fails

Set presentmon_path in config.example.toml-derived configuration or choose PresentMon.exe in Settings. The benchmark can also discover supported install and app-local locations. When PresentMon is unavailable or cannot start, RyzenTunerz attempts Native ETW.

Live Native ETW capture may require Administrator elevation. The benchmark script and --mock mode do not validate live ETW access; they exercise the mock frame source and process/UI overhead.

## Windows power setting is unavailable or does not match

Windows exposes processor settings per active plan and power source. EPP, boost, frequency caps, scaling policy, thresholds, intervals, and core-parking settings can be missing from an OEM plan or unavailable on either AC or DC. RyzenTunerz checks capability and readback and reports unsupported or clamped values.

Windows power settings express policy. When autonomous CPPC is enabled, the processor selects instantaneous performance within that policy. A requested EPP or boost mode is not a fixed clock or a guaranteed score.

Windows Power Mode overlays require a compatible Balanced-personality plan. If the selected OEM plan does not expose overlay support, use processor settings or choose a supported Balanced-based plan.

## Firmware rejects or clamps an SMU request

Laptop firmware can limit supported ranges or refuse commands. Review the Requested vs Actual report and event log for the request, readback, and firmware response. RyzenTunerz enforces family and safety bounds and does not retry a rejected command continuously.

Settings without PM-table getters, including some clock-range requests, remain marked unverified. A successful API return alone is not presented as measured clock behavior.

## Memory topology or cooling data looks incomplete

Memory and chassis information is read from SMBIOS and Windows memory status. OEM firmware may omit or aggregate fields. Device count does not establish channel count; LPDDR and DDR5 records can represent subchannels separately. The theoretical bandwidth value is derived from reported width and transfer speed, not a game measurement.

Fan RPM and manual fan control appear only when a supported driver interface reports them. Cooling remains under OEM firmware when no verified interface is available.

## Per-app process options did not apply

Windows may deny process access or reject a requested QoS, priority, CPU Sets, or affinity change. RyzenTunerz only targets the matched foreground application for Game Boost, excludes protected processes, constrains affinity to allowed processors, and reports failures. CPU Sets are used only when their Windows APIs are available; otherwise the safe supported affinity path is used.

Changes are restored when the foreground rule is released, configuration changes, or the daemon shuts down normally. Forced termination can prevent restoration. If that happens, check the process priority and active plan's core-parking settings.

## High-precision timer does not give a game a 1 ms timer

The option calls timeBeginPeriod(1) in the RyzenTunerz core. On Windows 11, the requesting process receives the timer-resolution request; visibility and occlusion also affect behavior. The UI explains this limitation. The option does not guarantee a 1 ms timer for the target game, and RyzenTunerz does not claim a system-wide timer audit.

## Settings reset after sleep

Enable Reapply on resume in Settings. On resume, the core compares readable PM-table limits with the expected values and can reapply the active profile when a reset is detected. Firmware behavior varies by model.

## Configuration was invalid or reset to defaults

When TOML cannot be decoded, the loader preserves the invalid file as a timestamped .corrupt backup where possible and starts with default v1 settings. Check the core event log for the parse error, then edit or restore the file.

New optional fields such as presentmon_path and background_efficiency have serde defaults so older v1 config files remain readable.

## Check status without opening the UI

Query the running core:

~~~powershell
.\ryzentunerz.exe --status
~~~

Run the safe hardware-read and mock-verification command:

~~~powershell
.\ryzentunerz.exe --smoke-test
~~~

The smoke test reads the host but routes tuning writes through mock providers.
