use super::*;
use ryzentunerz_common::AppProcessPriority;

#[derive(Default)]
pub(super) struct RunningAppPicker {
    pub(super) apps: Vec<RunningAppInfo>,
    pub(super) loading: bool,
    pub(super) error: Option<String>,
    search: String,
}

impl RunningAppPicker {
    fn matches(app: &RunningAppInfo, query: &str) -> bool {
        [&app.window_title, &app.exe_name, &app.full_path]
            .into_iter()
            .any(|text| text.to_lowercase().contains(query))
    }
}

impl Workspace {
    pub(super) fn rules(&mut self, ui: &mut Ui, s: &CoreStatusSnapshot) {
        panel(ui, "Current foreground override", |ui| {
            if let Some(app) = &s.active_app_override {
                ui.strong(&app.exe_name);
                ui.label(format!(
                    "Rule / {}   •   Effective profile / {}",
                    app.rule_name,
                    profile_name(s, &app.profile_id)
                ));
                ui.weak(format!(
                    "Base profile to return to / {}",
                    profile_name(s, &app.previous_profile_id)
                ));
            } else {
                ui.weak("No application override active.");
            }
        });
        panel(ui, "Application rules", |ui| {
            let mut rules: Vec<_> = s.config.app_rules.iter().collect();
            rules.sort_by_key(|r| std::cmp::Reverse(r.priority));
            if rules.is_empty() {
                ui.weak(
                    "No application rules. Add an executable to switch profiles automatically.",
                );
            } else {
                egui::ScrollArea::horizontal()
                    .id_salt("rule table")
                    .show(ui, |ui| {
                        egui::Grid::new("rules")
                            .striped(true)
                            .spacing([12.0, 8.0])
                            .show(ui, |ui| {
                                for h in [
                                    "Executable",
                                    "Match",
                                    "Profile",
                                    "Priority",
                                    "Enabled",
                                    "Actions",
                                ] {
                                    ui.weak(h);
                                }
                                ui.end_row();
                                for r in rules {
                                    ui.vertical(|ui| {
                                        ui.set_max_width(180.0);
                                        ui.strong(&r.name);
                                        ui.add(egui::Label::new(&r.exe_pattern).truncate())
                                            .on_hover_text(&r.exe_pattern);
                                    });
                                    ui.label(if r.match_full_path {
                                        "Full path"
                                    } else {
                                        "Filename"
                                    });
                                    ui.label(profile_name(s, &r.profile_id));
                                    ui.monospace(r.priority.to_string());
                                    let mut enabled = r.enabled;
                                    if ui.checkbox(&mut enabled, "Enabled").changed() {
                                        self.queue(IpcRequest::UpsertAppRule {
                                            rule: AppRule {
                                                enabled,
                                                ..r.clone()
                                            },
                                        });
                                    }
                                    ui.horizontal(|ui| {
                                        if ui.button("Edit").clicked() {
                                            self.rule = Some(r.clone());
                                        }
                                        if ui.button("Delete").clicked() {
                                            let command = IpcRequest::DeleteAppRule {
                                                rule_id: r.id.clone(),
                                            };
                                            self.confirmation = Some((
                                                "Delete rule?",
                                                "Remove this application rule?",
                                                command,
                                            ));
                                        }
                                    });
                                    ui.end_row();
                                }
                            });
                    });
            }
            if ui
                .add_enabled(self.rule.is_none(), egui::Button::new("Add rule"))
                .clicked()
            {
                self.rule = Some(AppRule {
                    id: format!("rule-{}", crate::values::now_ms()),
                    profile_id: s.active_profile_id.clone(),
                    ..Default::default()
                });
            }
        });
        let Some(mut rule) = self.rule.take() else {
            self.background_efficiency(ui, s);
            return;
        };
        let mut cancel = false;
        panel(ui, "Rule editor", |ui| {
            ui.weak(
                  "Choose an application first, then select the profile to use while its window is in the foreground.",
              );
            section_header(ui, "Choose application");
            egui::Grid::new("edit rule")
                .spacing([16.0, 8.0])
                .show(ui, |ui| {
                    label_with_tip(
                        ui,
                        "App file",
                        "Executable Pattern: Target .exe filename (e.g. game.exe) or full executable path watched via foreground window events (no process injection).",
                    );
                    ui.vertical(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut rule.exe_pattern).desired_width(340.0),
                        );
                        ui.horizontal(|ui| {
                            if ui.button("Browse...").clicked()
                                && let Some(path) = self.file(Dialog::Executable)
                            {
                                rule.exe_pattern = path.to_string_lossy().into_owned();
                                rule.match_full_path = true;
                                if rule.name.trim().is_empty() {
                                    rule.name = path
                                        .file_stem()
                                        .unwrap_or_default()
                                        .to_string_lossy()
                                        .into_owned();
                                }
                            }
                            if ui.button("Pick running app...").clicked() {
                                self.running_picker = Some(RunningAppPicker {
                                    loading: true,
                                    ..Default::default()
                                });
                                self.queue(IpcRequest::ListRunningApps);
                            }
                            info_tip(
                                ui,
                                "Running Window List: Inspects visible application windows via Win32 EnumWindows (zero process injection).",
                            );
                        });
                    });
                    ui.end_row();
                      label_with_tip(
                          ui,
                          "Rule name",
                          "Rule Name: Friendly label identifying this rule in the list and active status.",
                      );
                      ui.add(egui::TextEdit::singleline(&mut rule.name).desired_width(340.0));
                      ui.end_row();
                label_with_tip(
                    ui,
                    "Match mode",
                    "Path Match Mode: Filename matches any .exe with that name; Full path matches only the exact executable location.",
                );
                ui.horizontal(|ui| {
                    if ui
                        .radio_value(&mut rule.match_full_path, false, "Filename")
                        .changed()
                    {
                        rule.exe_pattern = rule
                            .exe_pattern
                            .rsplit(['\\', '/'])
                            .next()
                            .unwrap_or_default()
                            .into();
                    }
                    ui.radio_value(&mut rule.match_full_path, true, "Full path");
                });
                ui.end_row();
                label_with_tip(
                    ui,
                    "Profile to apply",
                    "Target Profile: Profile applied automatically while this app is in the foreground. Your previous profile is restored afterward.",
                );
                egui::ComboBox::from_id_salt("target")
                    .selected_text(profile_name(s, &rule.profile_id))
                    .show_ui(ui, |ui| {
                        for p in &s.config.profiles {
                            ui.selectable_value(&mut rule.profile_id, p.id.clone(), &p.name);
                        }
                    });
                ui.end_row();
                label_with_tip(
                    ui,
                    "Priority",
                    "Rule Priority: Higher numeric priority wins if multiple enabled rules match.",
                );
                ui.add(egui::DragValue::new(&mut rule.priority));
                ui.end_row();
                label_with_tip(
                    ui,
                    "Enabled",
                    "Rule Enabled: Toggles whether foreground window monitoring evaluates and activates this rule.",
                );
                ui.checkbox(&mut rule.enabled, "Use this rule");
                ui.end_row();
            });
            ui.collapsing("Process controls (advanced)", |ui| {
                  ui.weak(
                      "These temporary controls apply only while the matched app is in the foreground.",
                  );
                  ui.horizontal(|ui| {
                      ui.strong("Temporary process boost");
                      info_tip(
                          ui,
                          "RyzenTunerz uses Win32 APIs to adjust process priority and Windows core parking, and to request a 1 ms timer period from the daemon. No DLL injection is required. The boost ends when the app loses focus or exits.",
                      );
                  });
                  ui.horizontal_wrapped(|ui| {
                ui.horizontal(|ui| {
                    ui.label("Process priority");
                    egui::ComboBox::from_id_salt("app process priority")
                        .selected_text(rule.boost.process_priority.display_name())
                        .show_ui(ui, |ui| {
                            for priority in [
                                AppProcessPriority::Unchanged,
                                AppProcessPriority::AboveNormal,
                                AppProcessPriority::High,
                            ] {
                                ui.selectable_value(
                                    &mut rule.boost.process_priority,
                                    priority,
                                    priority.display_name(),
                                );
                            }
                  });
              });
                });
                ui.checkbox(&mut rule.boost.disable_core_parking, "Disable core parking");
                ui.checkbox(
                    &mut rule.boost.high_precision_timer,
                    "High-precision timer (1 ms)",
                ).on_hover_text("On Windows 11, the process requesting a timer resolution receives it. Visibility and occlusion can affect the result; this rule does not guarantee a 1 ms timer for the target game.");
                ui.horizontal_wrapped(|ui| {
                    ui.label("Process QoS");
                    segmented_control(ui, &mut rule.boost.qos_mode, &[
                        (ProcessQosMode::Unchanged, "Unchanged"),
                        (ProcessQosMode::HighQos, "High QoS"),
                        (ProcessQosMode::EcoQos, "Eco QoS"),
                    ]);
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label("CPU affinity");
                    segmented_control(ui, &mut rule.boost.affinity_policy, &[
                        (CpuAffinityPolicy::Unchanged, "Unchanged"),
                        (CpuAffinityPolicy::PreferPhysicalCores, "Prefer physical cores"),
                        (CpuAffinityPolicy::CustomMask, "Custom mask"),
                    ]);
                });
                if rule.boost.affinity_policy == CpuAffinityPolicy::CustomMask {
                    let mask = rule.boost.custom_affinity_mask.get_or_insert(1);
                    ui.add(egui::DragValue::new(mask).hexadecimal(1, false, true).prefix("0x"));
                }
                ui.checkbox(&mut rule.boost.use_cpu_sets, "Use CPU sets");
            });
            let valid = !rule.name.trim().is_empty()
                && !rule.exe_pattern.trim().is_empty()
                && (rule.boost.affinity_policy != CpuAffinityPolicy::CustomMask
                    || rule.boost.custom_affinity_mask.is_some_and(|v| v != 0))
                && s.config.profiles.iter().any(|p| p.id == rule.profile_id);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled_ui(valid, |ui| primary(ui, "Save rule"))
                    .inner
                {
                    self.queue(IpcRequest::UpsertAppRule { rule: rule.clone() });
                }
                cancel = ui.button("Cancel").clicked();
            });
        });
        if !cancel {
            self.rule = Some(rule);
        }
        self.background_efficiency(ui, s);
    }

    fn background_efficiency(&mut self, ui: &mut Ui, s: &CoreStatusSnapshot) {
        panel(ui, "Background Process Efficiency Mode", |ui| {
            ui.weak("Add executable names for apps you want to run in efficiency mode. Windows system processes are protected.");
            let current = &s.config.background_efficiency;
            let (mut config, mut target) = self
                .background
                .take()
                .unwrap_or_else(|| (current.clone(), String::new()));
            ui.checkbox(&mut config.enabled, "Enable efficiency mode");
            ui.checkbox(
                &mut config.apply_below_normal_priority,
                "Use below-normal priority",
            );
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut target)
                        .desired_width(156.0)
                        .hint_text("app.exe"),
                );
                let name = target.trim();
                let valid = name.to_ascii_lowercase().ends_with(".exe")
                    && !name.contains(['/', '\\', ':', '*', '?'])
                    && !config
                        .target_exes
                        .iter()
                        .any(|e| e.eq_ignore_ascii_case(name));
                if ui
                    .add_enabled(valid, egui::Button::new("Add executable"))
                    .clicked()
                {
                    config.target_exes.push(name.to_owned());
                    target.clear();
                }
            });
            let mut remove = None;
            for (index, exe) in config.target_exes.iter().enumerate() {
                ui.push_id(index, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.monospace(exe);
                        if ui.small_button("Remove").clicked() {
                            remove = Some(index);
                        }
                    })
                });
            }
            if let Some(index) = remove {
                config.target_exes.remove(index);
            }
            if ui
                .add_enabled(
                    config != *current,
                    egui::Button::new("Save efficiency settings"),
                )
                .clicked()
            {
                self.queue(IpcRequest::SetBackgroundEfficiencyConfig {
                    config: config.clone(),
                });
            }
            if config != *current || !target.is_empty() {
                self.background = Some((config, target));
            }
        });
    }

    pub(super) fn pick_running_app(&mut self, ui: &Ui) {
        let (Some(picker), Some(rule)) = (&mut self.running_picker, &mut self.rule) else {
            return;
        };
        let mut selected = None;
        let modal = egui::Modal::new(ui.make_persistent_id("running apps")).show(ui.ctx(), |ui| {
            ui.set_width(420.0);
            ui.heading("Running apps");
            let refresh = ui
                .horizontal_wrapped(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut picker.search)
                            .desired_width(220.0)
                            .hint_text("Search running apps"),
                    );
                    let refresh = ui
                        .add_enabled(!picker.loading, egui::Button::new("Refresh"))
                        .clicked();
                    if ui.button("Cancel").clicked() {
                        ui.close();
                    }
                    refresh
                })
                .inner;
            if picker.loading {
                ui.spinner();
            }
            if let Some(error) = &picker.error {
                ui.colored_label(colors(ui).error, error);
            }
            let query = picker.search.trim().to_lowercase();
            egui::ScrollArea::vertical()
                .max_height(300.0)
                .show(ui, |ui| {
                    let mut found = false;
                    for app in picker
                        .apps
                        .iter()
                        .filter(|app| RunningAppPicker::matches(app, &query))
                    {
                        found = true;
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(!picker.loading, egui::Button::new("Select"))
                                .clicked()
                            {
                                selected = Some(app.clone());
                            }
                            ui.vertical(|ui| {
                                ui.add(egui::Label::new(&app.window_title).truncate());
                                ui.add(
                                    egui::Label::new(RichText::new(&app.exe_name).weak())
                                        .truncate(),
                                );
                            });
                        });
                        ui.separator();
                    }
                    if !found && !picker.loading && picker.error.is_none() {
                        ui.weak("No matching running apps.");
                    }
                });
            refresh
        });
        if let Some(app) = selected {
            rule.exe_pattern = if rule.match_full_path {
                app.full_path
            } else {
                app.exe_name.clone()
            };
            if rule.name.trim().is_empty() {
                rule.name = if app.window_title.trim().is_empty() {
                    std::path::Path::new(&app.exe_name)
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                } else {
                    app.window_title
                };
            }
            self.running_picker = None;
        } else if modal.should_close() {
            self.running_picker = None;
        } else if modal.inner {
            picker.loading = true;
            picker.error = None;
            self.queue(IpcRequest::ListRunningApps);
        }
    }
}
