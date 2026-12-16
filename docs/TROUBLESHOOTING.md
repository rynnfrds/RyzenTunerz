# Troubleshooting Guide

## 1. Backend Shows `PowerOnly` / "libryzenadj.dll not found"
**Cause:** `libryzenadj.dll` is licensed under `LGPL-3.0` and is not bundled directly inside the source repository.

**Resolution:**
1. Download the official Windows x64 `libryzenadj` release from [FlyGoat/RyzenAdj](https://github.com/FlyGoat/RyzenAdj/releases).
2. Place `libryzenadj.dll` alongside `ryzentunerz.exe` or inside the `libs\` subfolder.
3. Alternatively, open **Settings -> Backend Paths** in RyzenTunerz UI and select the DLL file.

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
**Cause:** Laptop OEM BIOS/EC firmware may restrict certain SMU mailbox commands (commonly **Curve Optimizer** `set_coall`, **iGPU Clock** `set_gfx_clk`, or high PPT limits above platform thermal caps).

**What happens:** RyzenTunerz does not hide these errors:
- The **Requested vs Actual** table marks the entry `Rejected by Firmware` or `Clamped by Firmware` alongside the readback value from the hardware PM table.
- Adaptive Performance automatically logs firmware rejections and honors cooldowns instead of spamming failed SMU writes.

---

## 5. Windows Power Mode Dropdown Disabled / "Power Mode requires the Balanced Windows Power Plan"
**Cause:** Microsoft's Power Mode overlay API (`PowerSetActiveOverlayScheme`) is only active on Windows when the current **Windows Power Plan** is `Balanced` (`381b4222-f694-41f0-9685-ff5bb260df2e`). Custom OEM plans (e.g. `Laptop`, `High Performance`, `Ultimate Performance`) ignore overlay sliders.

**Resolution:** Switch your Windows Power Plan to **Balanced** in **Power Tuning -> Windows power management**, or tune **AC/DC Boost Mode** and **Min/Max Processor State** directly on your preferred power plan.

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
