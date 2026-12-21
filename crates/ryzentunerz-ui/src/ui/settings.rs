use super::*;
use std::{io::Read, path::Path};

fn update(c: &RyzenTunerzConfig) -> IpcRequest {
    IpcRequest::UpdateSettings {
        theme: c.theme,
        start_with_windows: c.start_with_windows,
        apply_profile_on_startup: c.apply_profile_on_startup,
        reapply_on_resume: c.reapply_on_resume,
        ryzenadj_dll_path: c.ryzenadj_dll_path.clone(),
        ryzenadj_cli_path: c.ryzenadj_cli_path.clone(),
        presentmon_path: Some(c.presentmon_path.clone().unwrap_or_default()),
    }
}

fn path_value(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn read_full_backup(path: &Path) -> Result<IpcRequest, String> {
    let file =
        std::fs::File::open(path).map_err(|e| format!("Could not open the backup ({e})."))?;
    let mut bytes = Vec::new();
    file.take(MAX_IPC_FRAME_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Could not read the backup ({e})."))?;
    let too_large = "The backup is too large to restore.";
    if bytes.len() > MAX_IPC_FRAME_BYTES {
        return Err(too_large.into());
    }
    let toml_content =
        String::from_utf8(bytes).map_err(|_| "The backup must be a UTF-8 TOML file.")?;
    let request = IpcRequest::ImportFullConfigToml { toml_content };
    let frame = encode_json_line(&request).map_err(|e| e.to_string())?;
    if frame.len() > MAX_IPC_FRAME_BYTES {
        return Err(too_large.into());
    }
    Ok(request)
}

fn power_profile_picker(
    ui: &mut Ui,
    s: &CoreStatusSnapshot,
    label: &str,
    selected: &mut Option<String>,
) {
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        let name = selected
            .as_deref()
            .map(|id| profile_name(s, id))
            .unwrap_or("Keep current profile");
        egui::ComboBox::from_id_salt(label)
            .width(200.0)
            .truncate()
            .selected_text(name)
            .show_ui(ui, |ui| {
                ui.selectable_value(selected, None, "Keep current profile");
                for p in &s.config.profiles {
                    ui.selectable_value(selected, Some(p.id.clone()), &p.name);
                }
            });
    });
}

impl Workspace {
    pub(super) fn settings(&mut self, ui: &mut Ui, s: &CoreStatusSnapshot) {
        let mut config = s.config.clone();
        section_header(ui, "General");
        panel(ui, "Appearance & startup", |ui| {
            ui.horizontal(|ui| {
                label_with_tip(
                    ui,
                    "Theme",
                    "Appearance Theme: Switches the UI between Dark and Light grayscale color schemes.",
                );
                ui.selectable_value(&mut config.theme, ThemeMode::Dark, "Dark");
                ui.selectable_value(&mut config.theme, ThemeMode::Light, "Light");
            });
            checkbox_with_tip(
                ui,
                &mut config.start_with_windows,
                "Start with Windows",
                "Windows Task Scheduler Logon Task: Automatically starts the lightweight background core when you sign in.",
                true,
            );
            checkbox_with_tip(
                ui,
                &mut config.apply_profile_on_startup,
                "Apply profile at startup",
                "Apply Active Profile on Startup: Re-enforces your selected power profile when the background core starts.",
                true,
            );
            checkbox_with_tip(
                ui,
                &mut config.reapply_on_resume,
                "Restore limits after sleep",
                "Reapply on Resume (WM_POWERBROADCAST): Detects sleep/hibernate firmware resets and restores your effective tuning limits.",
                true,
            );
            if config != s.config {
                self.queue(update(&config));
            }
        });
        self.backup_restore(ui);
        section_header(ui, "Tuning");
        panel(ui, "Tuning engine files", |ui| {
            ui.weak("Leave blank to auto-detect in the app folder or libs\\ subfolders. Choose only trusted files.");
            let current = [
                config.ryzenadj_dll_path.clone().unwrap_or_default(),
                config.ryzenadj_cli_path.clone().unwrap_or_default(),
                config.presentmon_path.clone().unwrap_or_default(),
            ];
            let mut paths = self.paths.take().unwrap_or_else(|| current.clone());
            let path_width = (ui.available_width() - 250.0).clamp(220.0, 420.0);
            egui::Grid::new("binary paths").show(ui, |ui| {
                for (i, (label, help, hint, kind)) in [
                    (
                        "Native library",
                        "libryzenadj.dll (Native FFI Backend): Preferred low-overhead AMD SMU tuning library. Leave blank to auto-detect; elevated mode restricts paths to the app directory.",
                        "libryzenadj.dll (Auto-detect)",
                        Dialog::Library,
                    ),
                    (
                        "Fallback tool",
                        "ryzenadj.exe (CLI Backend Fallback): Command-line fallback executable used when native DLL initialization is unavailable.",
                        "ryzenadj.exe (Auto-detect)",
                        Dialog::Executable,
                    ),
                    (
                        "Frame capture",
                        "PresentMon executable for benchmark capture.",
                        "PresentMon.exe (Auto-detect)",
                        Dialog::Executable,
                    ),
                ]
                .into_iter()
                .enumerate()
                {
                    label_with_tip(ui, label, help);
                    ui.add(
                        egui::TextEdit::singleline(&mut paths[i])
                            .desired_width(path_width)
                            .min_size(egui::vec2(path_width, 0.0))
                            .hint_text(hint),
                    );
                    if ui.button("Browse...").clicked()
                        && let Some(path) = self.file(kind)
                    {
                        paths[i] = path.to_string_lossy().into_owned();
                    }
                    ui.end_row();
                }
            });
            if ui
                .add_enabled(paths != current, egui::Button::new("Save paths"))
                .clicked()
            {
                config.ryzenadj_dll_path = path_value(&paths[0]);
                config.ryzenadj_cli_path = path_value(&paths[1]);
                config.presentmon_path = path_value(&paths[2]);
                self.queue(update(&config));
            }
            self.paths = (paths != current).then_some(paths);
        });
        section_header(ui, "Automation");
        self.power_switching(ui, s);
        self.shortcuts(ui, &s.config.hotkeys);
        self.limit_guard(ui, &s.config.watchdog);
        section_header(ui, "System support and factory recovery");
        panel(ui, "System & hardware support", |ui| {
            let sec = &s.security;
            if s.is_mock {
                ui.weak("System checks unavailable in Mock Mode.");
            } else {
                egui::Grid::new("security")
                    .spacing([20.0, 8.0])
                    .show(ui, |ui| {
                        field_with_tip(
                            ui,
                            "Admin access",
                            "Core Elevated: Whether the background core runs as Administrator (needed for SMU hardware access).",
                            yes(sec.is_elevated),
                        );
                        field_with_tip(
                            ui,
                            "Virtual security",
                            "VBS (Virtualization-Based Security): Windows virtualization security status reported by DeviceGuard.",
                            match sec.vbs_status {
                                0 => "Off",
                                1 => "Enabled, not running",
                                2 => "Running",
                                _ => "Unavailable",
                            },
                        );
                        field_with_tip(
                            ui,
                            "Memory integrity",
                            "HVCI (Hypervisor-Protected Code Integrity): Windows security feature that blocks legacy unsigned drivers such as WinRing0.",
                            yes(sec.hvci_enabled),
                        );
                        field_with_tip(
                            ui,
                            "Driver library",
                            "PawnIO Installed: Whether PawnIOLib.dll was found under Program Files\\PawnIO.",
                            yes(sec.pawnio_installed),
                        );
                        field_with_tip(
                            ui,
                            "Driver service",
                            "PawnIO Service Running: Whether the PawnIO kernel service is currently active in Windows.",
                            yes(sec.pawnio_service_running),
                        );
                        for (name, help, path) in [
                            (
                                "Driver path",
                                "PawnIO Library Path: Detected location of PawnIOLib.dll.",
                                &sec.pawnio_lib_path,
                            ),
                            (
                                "Native library path",
                                "RyzenAdj DLL Path: Resolved location of libryzenadj.dll.",
                                &sec.ryzenadj_dll_found,
                            ),
                            (
                                "Fallback tool path",
                                "RyzenAdj CLI Path: Resolved location of ryzenadj.exe.",
                                &sec.ryzenadj_cli_found,
                            ),
                        ] {
                            field_with_tip(ui, name, help, path.as_deref().unwrap_or("Unavailable"));
                        }
                    });
                for warning in &sec.warnings {
                    ui.colored_label(colors(ui).warning, warning);
                }
                ui.separator();
            }
            let c = &s.capabilities;
            let rows = [
                (
                    "Sustained power",
                    "STAPM Limit (set_stapm_limit): Sustained thermal/power limit support.",
                    c.stapm_limit,
                ),
                (
                    "Short burst power",
                    "Fast PPT Limit (set_fast_limit): Short-duration burst power limit support.",
                    c.fast_limit,
                ),
                (
                    "Medium burst power",
                    "Slow PPT Limit (set_slow_limit): Medium-duration burst power limit support.",
                    c.slow_limit,
                ),
                (
                    "Max CPU temp",
                    "Tctl Temperature Limit (set_tctl_temp): Thermal ceiling tuning support.",
                    c.tctl_temp,
                ),
                (
                    "Sustained window",
                    "STAPM Time Constant (set_stapm_time): Sustained power averaging window support.",
                    c.stapm_time,
                ),
                (
                    "Burst duration",
                    "Slow PPT Time Constant (set_slow_time): Medium burst window support.",
                    c.slow_time,
                ),
                (
                    "CPU boost mode",
                    "Processor Performance Boost Mode: Windows boost aggressiveness control.",
                    c.cpu_boost_mode,
                ),
                (
                    "Graphics clock",
                    "iGPU Clock (set_gfx_clk): Integrated Radeon frequency target support.",
                    c.igpu_clock,
                ),
                (
                    "CPU undervolt (all)",
                    "Curve Optimizer All-Core (set_coall): Global voltage offset support (OEM BIOS may still lock SMU commands).",
                    c.curve_optimizer_all_core,
                ),
                (
                    "CPU undervolt (core)",
                    "Curve Optimizer Per-Core (set_coper): Per-core voltage offset capability.",
                    c.curve_optimizer_per_core,
                ),
                (
                    "Live sensors",
                    "PM Table Telemetry: Hardware Power Metrics table monitoring capability.",
                    c.pm_table_telemetry,
                ),
                (
                    "Power saving hint",
                    "SMU Power Saving Hint (set_power_saving): Firmware efficiency hint capability.",
                    c.power_saving_hint,
                ),
                (
                    "Performance hint",
                    "SMU Max Performance Hint (set_max_performance): Firmware performance hint capability.",
                    c.max_performance_hint,
                ),
                (
                    "Windows Power Plan",
                    "Windows Power Scheme Switching (PowerSetActiveScheme): Classic Windows plan control.",
                    c.windows_power_plan,
                ),
                (
                    "Windows Power Mode",
                    "Windows Power Mode Overlay (PowerSetActiveOverlayScheme): Efficiency vs performance slider.",
                    c.windows_power_mode,
                ),
            ];
            ui.columns(2, |cols| {
                for (col, chunk) in cols.iter_mut().zip(rows.chunks(8)) {
                    egui::Grid::new(chunk[0].0)
                        .spacing([12.0, 8.0])
                        .show(col, |ui| {
                            for &(name, help, supported) in chunk {
                                label_with_tip(ui, name, help);
                                let c = colors(ui);
                                if supported {
                                    ui.colored_label(c.ok, "Supported");
                                } else {
                                    ui.colored_label(c.muted, "Unsupported");
                                }
                                ui.end_row();
                            }
                        });
                }
            });
            for note in &c.notes {
                ui.weak(note);
            }
        });
        section_header(ui, "Saved OEM baseline");
        panel(ui, "Factory baseline", |ui| {
            if let Some(snapshot) = &s.config.oem_snapshot {
                let w = &snapshot.windows_power;
                egui::Grid::new("snapshot")
                    .spacing([20.0, 8.0])
                    .show(ui, |ui| {
                        field(ui, "Processor", &snapshot.cpu_brand);
                        field_with_tip(
                            ui,
                            "Data source",
                            "OEM Snapshot Source: Indicates whether saved baseline limits came from live Hardware PM Table readout or safe Processor Family defaults.",
                            if s.is_mock {
                                "Mock Mode"
                            } else {
                                match snapshot.source {
                                    OemSnapshotSource::HardwarePmTable => "Hardware sensors",
                                    OemSnapshotSource::FamilyRatedFallback => {
                                        "Processor defaults"
                                    }
                                }
                            },
                        );
                        field_with_tip(
                            ui,
                            "Confirmed",
                            "Verified Baseline: True when saved baseline limits were confirmed from hardware readback.",
                            yes(snapshot.verified),
                        );
                        field(
                            ui,
                            "Captured (Unix seconds)",
                            snapshot.captured_at_unix_s.to_string(),
                        );
                        field(
                            ui,
                            "Windows plan",
                            w.power_plan_guid.as_deref().unwrap_or("Unavailable"),
                        );
                        field(
                            ui,
                            "Power mode",
                            w.power_mode
                                .map(|m| m.display_name())
                                .unwrap_or("Unavailable"),
                        );
                        field(
                            ui,
                            "Boost mode",
                            w.boost_mode
                                .map(|m| m.display_name())
                                .unwrap_or("Unavailable"),
                        );
                        for (label, help, value) in [
                            (
                                "Min CPU speed",
                                "Minimum Processor State (%): Saved baseline minimum OS CPU performance percentage.",
                                w.min_processor_state,
                            ),
                            (
                                "Max CPU speed",
                                "Maximum Processor State (%): Saved baseline maximum OS CPU performance percentage.",
                                w.max_processor_state,
                            ),
                        ] {
                            weak_with_tip(ui, label, help);
                            ui.monospace(numeric(value.map(f64::from), "%"));
                            ui.end_row();
                        }
                        for (label, n, unit) in crate::values::tuning_values(&snapshot.tuning) {
                            let (friendly, tip) = crate::values::param_display(label);
                            weak_with_tip(ui, friendly, tip);
                            ui.monospace(numeric(n, unit));
                            ui.end_row();
                        }
                    });
            } else {
                ui.weak("No baseline captured.");
            }
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        s.config.oem_snapshot.is_some(),
                        egui::Button::new("Restore OEM Settings"),
                    )
                    .clicked()
                {
                    self.confirmation = Some((
                        "Restore OEM settings?",
                        "Replace tuning and power settings with the saved baseline?",
                        IpcRequest::RestoreOemSettings,
                    ));
                }
                if ui.button("Recapture OEM Baseline").clicked() {
                    self.confirmation = Some((
                        "Recapture OEM baseline?",
                        concat!(
                            "This replaces the saved baseline. Restore factory ",
                            "settings first if any manual tuning is active."
                        ),
                        IpcRequest::RecaptureOemSnapshot,
                    ));
                }
            });
        });
    }

    fn power_switching(&mut self, ui: &mut Ui, s: &CoreStatusSnapshot) {
        let current = &s.config.power_automation;
        let mut config = self
            .power_automation
            .take()
            .unwrap_or_else(|| current.clone());
        panel_with_tip(
            ui,
            "Power switching",
            "Windows power notifications (WM_POWERBROADCAST): Choose profiles for plugged-in power, battery power, and low battery.",
            |ui| {
                ui.checkbox(
                    &mut config.auto_switch_enabled,
                    "Switch profile on plug/unplug",
                );
                power_profile_picker(ui, s, "Plugged-in profile", &mut config.ac_profile_id);
                power_profile_picker(ui, s, "Battery profile", &mut config.dc_profile_id);
                ui.checkbox(
                    &mut config.low_battery_enabled,
                    "Switch profile on low battery",
                );
                ui.horizontal_wrapped(|ui| {
                    ui.label("Low battery threshold");
                    ui.add(
                        egui::Slider::new(&mut config.low_battery_threshold_percent, 5..=50)
                            .clamping(egui::SliderClamping::Edits)
                            .suffix(" %"),
                    );
                });
                power_profile_picker(
                    ui,
                    s,
                    "Low battery profile",
                    &mut config.low_battery_profile_id,
                );
                if ui
                    .add_enabled_ui(config != *current, |ui| primary(ui, "Save power switching"))
                    .inner
                {
                    self.queue(IpcRequest::SetPowerAutomation {
                        config: config.clone(),
                    });
                }
            },
        );
        self.power_automation = (config != *current).then_some(config);
    }

    fn shortcuts(&mut self, ui: &mut Ui, current: &HotkeyConfig) {
        let mut config = self.hotkeys.take().unwrap_or_else(|| current.clone());
        panel_with_tip(
            ui,
            "Shortcuts & notifications",
            "Global shortcuts use Windows RegisterHotKey. Leave a shortcut blank to turn it off.",
            |ui| {
                ui.checkbox(&mut config.enabled, "Enable global shortcuts");
                ui.checkbox(
                    &mut config.tray_notifications_enabled,
                    "Show tray notifications",
                );
                egui::Grid::new("shortcuts")
                    .spacing([16.0, 4.0])
                    .show(ui, |ui| {
                        for (label, value, hint) in [
                            ("Eco", &mut config.profile_eco, "Ctrl+Alt+1"),
                            ("Balanced", &mut config.profile_balanced, "Ctrl+Alt+2"),
                            ("Performance", &mut config.profile_performance, "Ctrl+Alt+3"),
                            ("Gaming", &mut config.profile_gaming, "Ctrl+Alt+4"),
                            ("Adaptive mode", &mut config.toggle_adaptive, "Ctrl+Alt+A"),
                            ("Screen overlay", &mut config.toggle_osd, "Ctrl+Alt+O"),
                        ] {
                            ui.label(label);
                            let mut text = value.clone().unwrap_or_default();
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut text)
                                        .desired_width(140.0)
                                        .hint_text(hint),
                                )
                                .changed()
                            {
                                *value = (!text.is_empty()).then_some(text);
                            }
                            ui.end_row();
                        }
                    });
                if ui
                    .add_enabled_ui(config != *current, |ui| primary(ui, "Save shortcuts"))
                    .inner
                {
                    self.queue(IpcRequest::SetHotkeyConfig {
                        config: config.clone(),
                    });
                }
            },
        );
        self.hotkeys = (config != *current).then_some(config);
    }

    fn limit_guard(&mut self, ui: &mut Ui, current: &WatchdogConfig) {
        let mut config = self.watchdog.take().unwrap_or_else(|| current.clone());
        panel_with_tip(
            ui,
            "Limit guard",
            "Anti-EC Reset Watchdog: Periodically checks whether laptop firmware has reset the active limits and reapplies them if needed.",
            |ui| {
                ui.checkbox(&mut config.enabled, "Reapply limits if laptop resets them");
                interval_picker(
                    ui,
                    "Check interval",
                    &mut config.interval_s,
                    &[10, 30, 60, 120, 300],
                    "s",
                );
                if ui
                    .add_enabled_ui(config != *current, |ui| primary(ui, "Save limit guard"))
                    .inner
                {
                    self.queue(IpcRequest::SetWatchdogConfig {
                        config: config.clone(),
                    });
                }
            },
        );
        self.watchdog = (config != *current).then_some(config);
    }

    fn backup_restore(&mut self, ui: &mut Ui) {
        panel_with_tip(
            ui,
            "Backup & restore",
            "Save your profiles, application rules, and settings as a TOML backup.",
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Export full backup...").clicked() {
                        self.queue(IpcRequest::ExportFullConfigToml);
                    }
                    if ui.button("Import full backup...").clicked()
                        && let Some(path) = self.file(Dialog::ImportConfig)
                    {
                        match read_full_backup(&path) {
                            Ok(request) => self.confirmation = Some((
                                "Restore full backup?",
                                "Replace your profiles, application rules, and settings with this backup?",
                                request,
                            )),
                            Err(e) => self.notice = Some((true, e)),
                        }
                    }
                });
            },
        );
    }
}
