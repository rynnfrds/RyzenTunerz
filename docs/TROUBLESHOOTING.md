# Troubleshooting Guide

## 1. Backend Shows `PowerOnly` / "libryzenadj.dll not found"
**Cause:** `libryzenadj.dll` is licensed under `LGPL-3.0` and is not bundled directly inside the source repository.

**Resolution:**
1. Download the official Windows x64 `libryzenadj` release from [FlyGoat/RyzenAdj](https://github.com/FlyGoat/RyzenAdj/releases).
2. Place `libryzenadj.dll` alongside `ryzentunerz.exe`, directly inside `libs\`, or in an immediate subfolder such as `libs\ryzenadj\` (auto-discovered on startup). Keep sibling dependencies (`WinRing0x64.dll`, `WinRing0x64.sys`, `inpoutx64.dll`) in the same folder.
3. Alternatively, open **Settings -> RyzenAdj paths** in RyzenTunerz UI and select the DLL file.

---

## 2. `restricted_backend_path` Error When Setting `libryzenadj.dll` / `ryzenadj.exe`
**Cause:** For privilege-escalation safety:
- UNC/network paths (`\\server\share\...`) are always rejected.
- Filenames other than exact `libryzenadj.dll` or `ryzenadj.exe` are rejected.
- When `ryzentunerz.exe` runs **elevated (Administrator)**, configuring paths outside the application directory or its `libs\` subfolder over IPC is blocked.

**Resolution:** Copy `libryzenadj.dll` (and optionally `ryzenadj.exe`) directly into the same directory as `ryzentunerz.exe` or `<app_dir>\libs\`.

---

## 3. `WinRing0 Err` / Memory Integrity (HVCI) Blocks `libryzenadj.dll`
**Cause:** Legacy Windows builds of `libryzenadj.dll` depend on `WinRing0x64.sys`, which Windows 11 Memory Integrity (HVCI) and Microsoft Defender Vulnerable Driver Blocklist block due to kernel security risks.

**Policy:** RyzenTunerz **will never bypass Windows security controls or ask you to disable Memory Integrity**.

**Options:**
- Continue using RyzenTunerz in **PowerOnly** mode (tray, Windows Power Plans, Windows Power Mode overlays, AC/DC Boost Mode, and Min/Max CPU state all work without a kernel driver).
- Use a signed/HVCI-compatible RyzenAdj/PawnIO backend build when available for your platform.

---

## 4. `RejectedByFirmware` or `ClampedByFirmware` on Tuning Parameters
**Cause:** Laptop OEM BIOS/EC firmware may restrict certain SMU mailbox commands (commonly **Curve Optimizer** `set_coall`, **iGPU Clock** `set_gfx_clk`, **VRM current limits**, **skin temperature limits**, or high PPT limits above platform thermal caps).

**What happens:** RyzenTunerz does not hide these errors:
- The **Requested vs Actual** table marks the entry `Rejected by Firmware` or `Clamped by Firmware` alongside the readback value from the hardware PM table.
- Adaptive Performance automatically logs firmware rejections and honors cooldowns instead of spamming failed SMU writes.
- **iGPU/FCLK clock range** entries (`min_gfxclk_mhz`, `max_gfxclk_mhz`, `min_fclk_mhz`, `max_fclk_mhz`) intentionally show `NotVerified` when applied successfully because RyzenAdj exposes no PM table getter for them. They are hidden on families where RyzenAdj does not dispatch those setters (for example Rembrandt and newer).

---

## 5. Windows Power Mode Dropdown Disabled / "Power Mode requires a Balanced-based power plan"
**Cause:** Microsoft's Power Mode overlay API (`PowerSetActiveOverlayScheme`) works on the built-in `Balanced` plan (`381b4222-f694-41f0-9685-ff5bb260df2e`) and any custom/OEM plan whose **Power Scheme Personality** (`245d8541-3943-4422-b025-13a784f679b7`) is `Balanced` (`2`) for the current AC/DC power source (such as `Laptop`). Plans using `High Performance` (`1`) or `Power Saver` (`0`) personality disable overlays on Windows.

**Resolution:** Switch your Windows Power Plan to **Balanced** (or a Balanced-personality OEM plan) in **Power Tuning -> Windows power management**, or tune **Boost mode** and **Min/Max speed** directly on your preferred power plan.

---

## 6. Settings Reset After Sleep / Hibernate
**Cause:** Many laptop BIOS/EC implementations reset SMU power/thermal limits back to OEM defaults during S0ix Modern Standby or S3 sleep resume.

**Resolution:** Enable **Reapply on wake from sleep** in **Settings**. RyzenTunerz listens for `WM_POWERBROADCAST` resume events, checks PM table readback against your last verified limits (`detect_sleep_reset`), and re-applies the active profile or ad-hoc tuning automatically.

---

## 7. Corrupt Configuration Recovery
**Cause:** Unexpected power loss or manual edits producing invalid TOML syntax.

**What happens:** RyzenTunerz automatically preserves your broken file as `<config>.corrupt.<unix_timestamp>.bak` and starts cleanly with safe defaults so your system is never left locked in an invalid state.

---

## 8. Diagnosing Over CLI Without Opening GUI
Query a running daemon over Named Pipe IPC:
```powershell
.\ryzentunerz.exe --status
```
Or query an isolated `--mock` instance:
```powershell
.\ryzentunerz.exe --mock --status
```

---

## 9. RyzenAdj `0xc0000005` Exit Crash or `LoadLibraryExW failed`
**Causes:**
1. **`0xc0000005` on CLI apply (`FlyGoat/RyzenAdj` #370 / #386):** Upstream `ryzenadj.exe` v0.17-v0.19 dereferences uninitialized PM table pointers in `free_os_access_obj()` if run with tuning flags without `-i`.
2. **`LoadLibraryExW failed` for `libryzenadj.dll`:** When `libryzenadj.dll` lives in a subfolder (e.g. `libs\ryzenadj\`), plain `LoadLibraryExW(..., 0)` does not search the DLL's own folder for sibling `WinRing0x64.dll` / `inpoutx64.dll`.

**How RyzenTunerz prevents both:**
- The native DLL loader strips local `\\?\` prefixes, loads `libryzenadj.dll` with `LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS` plus a scoped `SetDllDirectoryW` guard during `init_table()`, and skips `cleanup_ryzenadj()` if `init_table()` failed.
- The CLI fallback passes `-i` alongside every tuning setter flag and sets `.current_dir` to the `ryzenadj.exe` folder so sibling DLLs resolve and PM table pointers are initialized before cleanup.

---

## 10. Per-App Game Boost Limitations

- **High-precision timer:** On Windows 11, timer resolution requests generally apply per-process, so `timeBeginPeriod(1)` from the daemon may not globally change the game process timer resolution. The toggle still succeeds/fails honestly and is reversed with `timeEndPeriod(1)` when the boost is released.
- **Core parking toggle:** Applied through the active Windows power plan's `CPMINCORES` AC and DC indices and restored to the previously read values on release. If another tool changes the active plan while a boost is active, the boost still restores values on the plan it captured.
- **Restoration scope:** Boost priority, timer, and core parking are restored when focus leaves the matched app, the rule is disabled or deleted, OEM settings are restored, or the daemon exits normally. If the daemon is forcibly terminated, Windows closes handles but cannot restore target priority or power-plan values; reset the game's priority in Task Manager or re-select the power plan if needed.
- **Foreground only:** A rule's boost is only applied when its matched application is the foreground window. Switching to RyzenTunerz's own window releases the boost as the game loses focus.

---

## 11. RyzenAdj Scheduled Task Reapplies Different Limits

The optional RyzenAdj package can install the scheduled task `\AMD\RyzenAdj` with `installServiceTask.bat`. Its `readjustService.ps1` script monitors `fast_limit` and reacts to AC-line changes. One 6600H configuration uses Fast/Slow/STAPM values of 55/45/40 W on AC and 30/20/15 W on battery, plus its own time and Tctl values. Check the script on your machine for the actual values. Its writes can race with RyzenTunerz and make PM-table readback change between profile writes.

Check whether that task exists, whether it is enabled, and which script it launches:

```powershell
$task = Get-ScheduledTask -TaskPath '\AMD\' -TaskName 'RyzenAdj' -ErrorAction SilentlyContinue
$task | Select-Object TaskPath, TaskName, State
$task.Actions | Format-List Execute, Arguments, WorkingDirectory
Get-ScheduledTaskInfo -TaskPath '\AMD\' -TaskName 'RyzenAdj' -ErrorAction SilentlyContinue
```

You can also query it with `schtasks /Query /TN "\AMD\RyzenAdj" /V /FO LIST`. To check for a running RyzenAdj process or script, inspect matching process command lines from an elevated PowerShell window:

```powershell
Get-CimInstance Win32_Process |
    Where-Object { $_.CommandLine -match 'readjustService\.ps1|ryzenadj' } |
    Select-Object ProcessId, Name, CommandLine
```

If you choose to stop the competing task, disable future starts and stop any running instance.

```powershell
Disable-ScheduledTask -TaskPath '\AMD\' -TaskName 'RyzenAdj'
Stop-ScheduledTask -TaskPath '\AMD\' -TaskName 'RyzenAdj'
```

To remove the task instead, after reviewing its action:

```powershell
Unregister-ScheduledTask -TaskPath '\AMD\' -TaskName 'RyzenAdj' -Confirm
```

These commands require permission to manage scheduled tasks. RyzenTunerz does not disable or remove another application's task. After disabling it, apply the profile again and compare requested values with the PM-table readback.
