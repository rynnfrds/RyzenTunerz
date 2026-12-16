use super::*;

fn update(c: &RyzenTunerzConfig) -> IpcRequest {
    IpcRequest::UpdateSettings {
        theme: c.theme,
        start_with_windows: c.start_with_windows,
        apply_profile_on_startup: c.apply_profile_on_startup,
        reapply_on_resume: c.reapply_on_resume,
        ryzenadj_dll_path: c.ryzenadj_dll_path.clone(),
        ryzenadj_cli_path: c.ryzenadj_cli_path.clone(),
    }
}

fn path_value(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

impl Workspace {
    pub(super) fn settings(&mut self, ui: &mut Ui, s: &CoreStatusSnapshot) {
        let mut config = s.config.clone();
        panel(ui, "Appearance & startup", |ui| {
            ui.horizontal(|ui| {
                label_with_tip(
                    ui,
                    "Theme",
                    "Switches the UI between Dark and Light high-contrast editorial grayscale themes.",
                );
                ui.selectable_value(&mut config.theme, ThemeMode::Dark, "Dark");
                ui.selectable_value(&mut config.theme, ThemeMode::Light, "Light");
            });
            checkbox_with_tip(
                ui,
                &mut config.start_with_windows,
                "Start with Windows (Task Scheduler)",
                "Registers or removes a Windows Task Scheduler logon entry so the background core launches automatically.",
                true,
            );
            checkbox_with_tip(
                ui,
                &mut config.apply_profile_on_startup,
                "Apply active profile on startup",
                "Automatically applies your selected active profile right after the background core starts.",
                true,
            );
            checkbox_with_tip(
                ui,
                &mut config.reapply_on_resume,
                "Reapply profile after sleep / resume",
                "Detects when Windows sleep or hibernate resets firmware limits and restores your effective tuning settings.",
                true,
            );
            if config != s.config {
                self.queue(update(&config));
            }
        });
        panel(ui, "RyzenAdj paths", |ui| {
            ui.weak("Leave a path empty to use automatic discovery. Select only trusted binaries.");
            let current = [
                config.ryzenadj_dll_path.clone().unwrap_or_default(),
                config.ryzenadj_cli_path.clone().unwrap_or_default(),
            ];
            let mut paths = self.paths.take().unwrap_or_else(|| current.clone());
            egui::Grid::new("binary paths").show(ui, |ui| {
                for (i, (label, help, kind)) in [
                    (
                        "libryzenadj.dll",
                        "Preferred low-overhead native DLL backend. Leave empty to auto-detect in app folder or libs\\ subfolders. While elevated, paths must stay inside the app directory.",
                        Dialog::Library,
                    ),
                    (
                        "ryzenadj.exe",
                        "Fallback CLI executable used if native DLL loading fails. Must reside inside the app directory or libs\\ while elevated.",
                        Dialog::Executable,
                    ),
                ]
                .into_iter()
                .enumerate()
                {
                    label_with_tip(ui, label, help);
                    ui.add(
                        egui::TextEdit::singleline(&mut paths[i])
                            .desired_width(380.0)
                            .hint_text("Auto-detect"),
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
                self.queue(update(&config));
            }
            self.paths = (paths != current).then_some(paths);
        });
        panel(ui, "Security & hardware capabilities", |ui| {
            let sec = &s.security;
            if s.is_mock {
                ui.weak("Security checks unavailable in Mock Mode.");
            } else {
                egui::Grid::new("security")
                    .spacing([20.0, 8.0])
                    .show(ui, |ui| {
                        field_with_tip(
                            ui,
                            "Core elevated",
                            "Whether the core service runs as Administrator (required for SMU hardware access).",
                            yes(sec.is_elevated),
                        );
                        field_with_tip(
                            ui,
                            "VBS",
                            "Virtualization-Based Security status reported by Windows WMI/DeviceGuard.",
                            match sec.vbs_status {
                                0 => "Off",
                                1 => "Enabled, not running",
                                2 => "Running",
                                _ => "Unavailable",
                            },
                        );
                        field_with_tip(
                            ui,
                            "HVCI enabled",
                            "Windows Memory Integrity (HVCI). Blocks legacy unsigned drivers such as WinRing0.",
                            yes(sec.hvci_enabled),
                        );
                        field_with_tip(
                            ui,
                            "PawnIO installed",
                            "Whether PawnIOLib.dll is installed under Program Files\\PawnIO.",
                            yes(sec.pawnio_installed),
                        );
                        field_with_tip(
                            ui,
                            "PawnIO running",
                            "Whether the PawnIO kernel service is currently active in Windows.",
                            yes(sec.pawnio_service_running),
                        );
                        for (name, path) in [
                            ("PawnIO library", &sec.pawnio_lib_path),
                            ("RyzenAdj DLL", &sec.ryzenadj_dll_found),
                            ("RyzenAdj CLI", &sec.ryzenadj_cli_found),
                        ] {
                            field(ui, name, path.as_deref().unwrap_or("Unavailable"));
                        }
                    });
                for warning in &sec.warnings {
                    ui.colored_label(colors(ui).warning, warning);
                }
                ui.separator();
            }
            let c = &s.capabilities;
            let rows = [
                ("STAPM limit", c.stapm_limit),
                ("Fast PPT", c.fast_limit),
                ("Slow PPT", c.slow_limit),
                ("Tctl temperature", c.tctl_temp),
                ("STAPM time", c.stapm_time),
                ("Slow time", c.slow_time),
                ("Processor boost", c.cpu_boost_mode),
                ("iGPU clock", c.igpu_clock),
                ("Curve Optimizer, all cores", c.curve_optimizer_all_core),
                ("Curve Optimizer, per core", c.curve_optimizer_per_core),
                ("PM table telemetry", c.pm_table_telemetry),
                ("Power saving hint", c.power_saving_hint),
                ("Performance hint", c.max_performance_hint),
                ("Windows Power Plan", c.windows_power_plan),
                ("Windows Power Mode", c.windows_power_mode),
            ];
            ui.columns(2, |cols| {
                for (col, chunk) in cols.iter_mut().zip(rows.chunks(8)) {
                    egui::Grid::new(chunk[0].0)
                        .spacing([12.0, 8.0])
                        .show(col, |ui| {
                            for &(name, supported) in chunk {
                                ui.label(name);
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
        panel(ui, "OEM baseline snapshot", |ui| {
            if let Some(snapshot) = &s.config.oem_snapshot {
                let w = &snapshot.windows_power;
                egui::Grid::new("snapshot")
                    .spacing([20.0, 8.0])
                    .show(ui, |ui| {
                        field(ui, "Processor", &snapshot.cpu_brand);
                        field_with_tip(
                            ui,
                            "Source",
                            "Indicates whether baseline limits came directly from live hardware PM table readout or safe processor family defaults.",
                            if s.is_mock {
                                "Mock Mode"
                            } else {
                                match snapshot.source {
                                    OemSnapshotSource::HardwarePmTable => "Hardware PM table",
                                    OemSnapshotSource::FamilyRatedFallback => {
                                        "Family rated fallback"
                                    }
                                }
                            },
                        );
                        field_with_tip(
                            ui,
                            "Verified",
                            "True when the saved OEM baseline limits were confirmed from hardware readback.",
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
                            "Processor boost",
                            w.boost_mode
                                .map(|m| m.display_name())
                                .unwrap_or("Unavailable"),
                        );
                        for (label, value) in [
                            ("Minimum state", w.min_processor_state),
                            ("Maximum state", w.max_processor_state),
                        ] {
                            ui.weak(label);
                            ui.monospace(numeric(value.map(f64::from), "%"));
                            ui.end_row();
                        }
                        for (label, n, unit) in crate::values::tuning_values(&snapshot.tuning) {
                            ui.weak(label);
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
}
