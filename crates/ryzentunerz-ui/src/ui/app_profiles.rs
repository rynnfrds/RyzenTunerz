use super::*;

impl Workspace {
    pub(super) fn rules(&mut self, ui: &mut Ui, s: &CoreStatusSnapshot) {
        panel(ui, "Active app override", |ui| {
            if let Some(app) = &s.active_app_override {
                ui.strong(format!(
                    "{}   /   {}",
                    app.exe_name,
                    profile_name(s, &app.profile_id)
                ));
                ui.weak(format!(
                    "{}   •   Previous profile  {}",
                    app.rule_name,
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
                                    if ui
                                        .checkbox(&mut enabled, "")
                                        .on_hover_text("Enable rule")
                                        .changed()
                                    {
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
            return;
        };
        let mut cancel = false;
        panel(ui, "Rule editor", |ui| {
            egui::Grid::new("edit rule").show(ui, |ui| {
                label_with_tip(
                    ui,
                    "Rule name",
                    "Rule Name: Friendly label identifying this rule in the list and active status.",
                );
                ui.text_edit_singleline(&mut rule.name);
                ui.end_row();
                label_with_tip(
                    ui,
                    "App file",
                    "Executable Pattern: Target .exe filename (e.g. game.exe) or full executable path watched via foreground window events (no process injection).",
                );
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut rule.exe_pattern).desired_width(320.0));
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
                });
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
            let valid = !rule.name.trim().is_empty()
                && !rule.exe_pattern.trim().is_empty()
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
    }
}
