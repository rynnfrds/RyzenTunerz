# Hardware Compatibility & Security Behavior

## Primary Target Platform

RyzenTunerz is developed and tested against:
- **Processor:** AMD Ryzen 5 6600H with Radeon Graphics (`Rembrandt`, Zen 3+, CPUID Family `0x19` Model `68` Stepping `1`, Socket FP7, 6 Cores / 12 Threads)
- **OS:** Windows 11 Pro (`Build 22621`, `x86_64`)

### Ryzen 5 6600H reference specifications

| Item | Reference |
|---|---|
| Process and release | 6 nm, monolithic, Q1 2022 |
| Integrated graphics | Radeon 660M, 6 compute units / 384 shaders, 1.40-1.90 GHz |
| Power rating | 45 W TDP, 54 W configurable TDP up, 35 W configurable TDP down |
| Maximum junction temperature | 95 C |
| Memory support | Up to 64 GB; LPDDR5-6400 or DDR5-4800 |

OEM firmware and cooling determine the limits available on each laptop. [CPU-Monkey Ryzen 5 6600H specifications](https://www.cpu-monkey.com/en/cpu-amd_ryzen_5_6600h)

RyzenTunerz uses 45 W as the 6600H fallback baseline. Rembrandt requests are capped at 54 W for STAPM and 95 °C for Tctl. Fast and Slow PPT share a 90 W software ceiling for package power requests. Firmware PM-table readback supplies the installed system's current limits. Restore OEM Settings caps values from older snapshots at the current software ceilings and reports the adjustment.

## Supported AMD Ryzen Mobile Families

CPUID family/model mapping and SMU parameter capabilities are derived directly from `FlyGoat/RyzenAdj` (`v0.19.0`, `lib/cpuid.c` and `lib/api.c`):

| Family | Architecture | Representative Series | Power Limits (STAPM / Fast / Slow / Tctl) | iGPU Clock (`set_gfx_clk`) | Curve Optimizer (`set_coall`) |
|---|---|---|---|---|---|
| `Rembrandt` | Zen 3+ / RDNA 2 | Ryzen 6000H / HS / U (e.g., 6600H) | Supported | Consent-Gated | Consent-Gated (Firmware Dependent) |
| `Phoenix` / `HawkPoint` | Zen 4 / RDNA 3 | Ryzen 7040 / 8040 | Supported | Consent-Gated | Consent-Gated (Firmware Dependent) |
| `StrixPoint` / `StrixHalo` / `KrackanPoint` | Zen 5 / RDNA 3.5 | Ryzen AI 300 / Max | Supported | Consent-Gated | Consent-Gated (Firmware Dependent) |
| `DragonRange` / `FireRange` | Zen 4 / Zen 5 HX | Ryzen 7045HX / 9000HX | Supported | Not Supported | Consent-Gated (Firmware Dependent) |
| `Cezanne` / `Renoir` / `Lucienne` / `VanGogh` | Zen 2 / Zen 3 | Ryzen 4000 / 5000 Mobile | Supported | Consent-Gated | Consent-Gated (Firmware Dependent) |
| `Mendocino` | Zen 2 | Ryzen 7020 | Supported | Consent-Gated | Not Supported |
| `Raven` / `Picasso` / `Dali` | Zen / Zen+ | Ryzen 2000 / 3000 Mobile | Supported | Not Supported | Not Supported |
| Non-AMD / Desktop / Unsupported | Any | Intel / Unknown AMD | Windows Power Only | Not Supported | Not Supported |

> **Firmware Note:** Even when a Ryzen family exposes an SMU command opcode in RyzenAdj, individual laptop OEM BIOS/EC firmware may clamp values (reported as `ClampedByFirmware`) or reject commands (reported as `RejectedByFirmware`). RyzenTunerz surfaces every firmware clamp or rejection transparently in the **Requested vs Actual** table and event log.

## Tuning Pack Capabilities by Family

Derived from `libryzenadj` `v0.19.0` dispatch (`lib/api.c`) and verified against the bundled header (`ryzenadj.h`):

| Capability | Families enabled | Notes |
|---|---|---|
| VRM current limits (`vrm_current`, `vrmmax`, `vrmsoc`, `vrmsocmax`) | All supported Ryzen Mobile families | PM readback available; mA tolerance 1000 mA. |
| Skin temperature limits (`apu_skin_temp`, `dgpu_skin_temp`) | Renoir, Lucienne, Cezanne, VanGogh, Rembrandt, Mendocino, Phoenix, HawkPoint, StrixPoint | On StrixPoint only the dGPU skin temperature limit is exposed (APU STT is not dispatched). Firmware may reject values. |
| Min/max iGPU clock (`min_gfxclk`, `max_gfxclk`) | Raven, Picasso, Dali, Lucienne | Requires consent. No PM readback, so results show `NotVerified`. Not supported on Rembrandt and newer (Zen 2+ dispatching differs from older families). |
| Min/max FCLK (`min_fclk`, `max_fclk`) | Raven, Picasso, Dali | Requires consent. No PM readback, so results show `NotVerified`. |
| CPU power hint (`PowerSaving`, `MaxPerformance`) | Families with `power_saving_hint` / `max_performance_hint` capability flags | Exposed in tuning profiles; verified through mock/PM-backed state. |
| CPU max frequency (`PROCFREQMAX`) and min unparked cores (`CPMINCORES`) | Any Windows plan via `PowerWriteAC/DCValueIndex` | `0 MHz` means unlimited; `100%` unparked disables core parking. Values are read on the active plan and included in OEM snapshot restore. |
| Per-app Game Boost | Any matching foreground app rule on Windows | Uses `SetPriorityClass`/`GetPriorityClass`, temporary `CPMINCORES=100` on AC and DC with captured restore, and `timeBeginPeriod(1)` in the daemon. No DLL injection. On Windows 11, timer resolution is generally per-process, so the 1 ms request mainly affects the daemon. Restoration occurs on focus loss, rule removal, OEM restore, and normal shutdown; forced termination of the daemon can skip restoration, so re-check priority and Windows power plan defaults if the daemon is killed. |

---

## Backend Drivers, Windows 11 HVCI/VBS, and Safety

RyzenTunerz **never** bundles unsigned kernel drivers, **never** embeds `WinRing0x64.sys`, and **never** asks users to disable Windows Security / Memory Integrity (HVCI).

### `libryzenadj.dll` and `WinRing0` vs `PawnIO`
- Upstream `FlyGoat/RyzenAdj` releases (`v0.19.0`, `LGPL-3.0`) historically rely on `WinRing0x64.sys` for ring-0 PCI/SMU access on Windows.
- On modern Windows 11 systems with **Memory Integrity (HVCI)** enabled or Microsoft Vulnerable Driver Blocklist enforcement active, `WinRing0x64.sys` is blocked by the OS or Windows Defender (`VulnerableDriver:WinNT/Winring0`).
- **PawnIO** (`PawnIOLib.dll` / `PawnIO.sys`) is a Microsoft-signed kernel driver increasingly adopted across Windows hardware tools as a HVCI-compatible replacement, while official upstream `libryzenadj.dll` builds without PawnIO support may still fail to initialize when HVCI is active.
- **How RyzenTunerz handles this safely:**
  1. On startup, `hardware::detect_security_status` checks process elevation, DeviceGuard VBS/HVCI registry status, PawnIO service status, and whether `libryzenadj.dll` / `ryzenadj.exe` is present.
  2. If `libryzenadj.dll` is missing, non-elevated, or rejected by Windows security (`init_ryzenadj()` returns null or `MemoryAccess`), RyzenTunerz logs the exact reason and falls back cleanly to **`PowerOnly` mode**:
     - System tray, Windows Power Plans, Windows Power Mode overlays, AC/DC processor boost/state controls, and Windows CPU/battery telemetry remain fully functional.
     - Unsupported SMU sliders are disabled in the UI instead of crashing or hiding hardware errors.
  3. Because `libryzenadj.dll` is licensed under `LGPL-3.0`, it is loaded dynamically at runtime via `libloading` and is not statically compiled into `ryzentunerz.exe`.

---

## Hybrid Graphics & Sensor Availability

- Display adapters are enumerated from `HKLM\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}` without heavy WMI queries.
- Virtual display adapters (e.g., `MuMuPlayer`, `Microsoft Basic Display Adapter`) are classified as `Virtual` (`is_discrete = false`).
- Integrated Radeon APUs (`Radeon 660M`, `680M`, `Vega`, generic `AMD Radeon(TM) Graphics`) are classified as iGPUs (`is_discrete = false`).
- On systems with a discrete GPU (`NVIDIA`, `Intel Arc`, discrete `Radeon RX`), Adaptive Performance's **dGPU headroom** option can reduce sustained CPU STAPM to preserve shared thermal/power budget.
- Note: Live **dGPU temperature** is currently `None` unless supplied by an active hardware/mock readout; in live Win32-only monitoring, PDH `\GPU Engine(*)\Utilization Percentage` drives dGPU utilization if available.
