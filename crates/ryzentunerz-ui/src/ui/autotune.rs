use super::*;

impl Workspace {
    pub(super) fn autotune(&mut self, ui: &mut Ui, s: &CoreStatusSnapshot) {
        let state = &s.autotune;
        let mut config = self.autotune.take().unwrap_or_else(|| AutoTuneConfig {
            step_duration_s: 15,
            min_improvement_pct: 2.0,
            ..Default::default()
        });
        let running = state.phase == BenchmarkPhase::Running;
        let available = autotune_available(s);
        panel(ui, "Search configuration", |ui| {
            egui::ComboBox::from_label("Objective")
                .selected_text(objective(config.objective))
                .show_ui(ui, |ui| {
                    use AutoTuneObjective::*;
                    for value in [
                        MaxFps,
                        StableFrametime,
                        Best1PctLow,
                        PerfPerWatt,
                        LowerTemp,
                        BalancedGaming,
                    ] {
                        ui.selectable_value(&mut config.objective, value, objective(value));
                    }
                });
            self.target_picker(ui, &mut config.target_exe, &mut config.target_pid);
            interval_picker(
                ui,
                "Step duration",
                &mut config.step_duration_s,
                &[10, 15, 30, 60],
                "s",
            );
            ui.horizontal_wrapped(|ui| {
                ui.label("Minimum improvement");
                ui.add(
                    egui::DragValue::new(&mut config.min_improvement_pct)
                        .range(1.0..=10.0)
                        .speed(0.1)
                        .fixed_decimals(1)
                        .suffix("%"),
                );
            });
            if !available {
                ui.weak("AutoTune requires frame capture and supported processor tuning or Windows power controls.");
            }
            super::benchmarks::native_etw_note(ui, s);
            ui.weak("AutoTune preserves VRM limits, voltage, and thermal ceilings.");
            ui.horizontal_wrapped(|ui| {
                let target = !config.target_exe.trim().is_empty() || config.target_pid.is_some();
                if ui
                    .add_enabled(
                        available
                            && target
                            && !running
                            && s.benchmark.phase != BenchmarkPhase::Running,
                        egui::Button::new("Start"),
                    )
                    .clicked()
                {
                    self.queue(IpcRequest::StartAutoTune {
                        config: config.clone(),
                    });
                }
                if ui
                    .add_enabled(running, egui::Button::new("Cancel"))
                    .clicked()
                {
                    self.queue(IpcRequest::CancelAutoTune);
                }
                if ui
                    .add_enabled(
                        !running && state.baseline.is_some(),
                        egui::Button::new("Rollback"),
                    )
                    .clicked()
                {
                    self.confirmation = Some((
                        "Roll back AutoTune",
                        "Restore the settings used for the baseline capture?",
                        IpcRequest::RollbackAutoTune,
                    ));
                }
            });
        });
        self.autotune = Some(config);
        panel(ui, "Step progress", |ui| {
            ui.label(format!("{:?} / {}", state.phase, state.status_message));
            if state.total_steps > 0 {
                ui.add(
                    egui::ProgressBar::new(state.current_step as f32 / state.total_steps as f32)
                        .text(format!(
                            "{} / {} / {}",
                            state.current_step, state.total_steps, state.current_candidate_name
                        )),
                );
            }
            if let Some(error) = &state.error {
                ui.colored_label(colors(ui).error, error);
            }
        });
        panel(ui, "Candidate results", |ui| {
            if state.candidates.is_empty() {
                ui.weak("No candidates recorded.");
            } else {
                compact_table(
                    ui,
                    "autotune_results",
                    &["Candidate", "Score", "Change", "Result"],
                    |ui| {
                        for (step, candidate) in (2..).zip(&state.candidates) {
                            ui.label(&candidate.name);
                            if candidate.metrics.is_none() && candidate.rejection_reason.is_none() {
                                ui.monospace("-");
                                ui.monospace("-");
                                ui.label(if running && state.current_step == step {
                                    "Running"
                                } else {
                                    "Pending"
                                });
                                ui.end_row();
                                continue;
                            }
                            ui.monospace(format!("{:.2}", candidate.score));
                            ui.monospace(format!("{:+.1}%", candidate.delta_vs_baseline_pct));
                            ui.label(if candidate.accepted {
                                "Accepted"
                            } else {
                                candidate.rejection_reason.as_deref().unwrap_or("Rejected")
                            });
                            ui.end_row();
                        }
                    },
                );
            }
        });
        if let Some(best) = state
            .candidates
            .iter()
            .find(|c| Some(c.index) == state.best_candidate_index)
        {
            panel(ui, "Recommendation", |ui| {
                ui.strong(&best.name);
                super::benchmarks::comparison(
                    ui,
                    state.baseline.as_ref().map(|r| &r.metrics),
                    best.metrics.as_ref(),
                    false,
                );
                ui.horizontal_wrapped(|ui| {
                    ui.label("Save as profile (optional)");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.recommendation_name)
                            .desired_width(160.0),
                    );
                    if ui
                        .add_enabled(!running, egui::Button::new("Apply best"))
                        .clicked()
                    {
                        let name = self.recommendation_name.trim();
                        self.queue(IpcRequest::ApplyAutoTuneBest {
                            save_profile_name: (!name.is_empty()).then(|| name.to_owned()),
                        });
                    }
                });
            });
        }
    }
}

pub(super) fn autotune_available(s: &CoreStatusSnapshot) -> bool {
    s.is_mock
        || ((s.capabilities.etw_capture_available || s.capabilities.presentmon_available)
            && ((s.backend.available && s.backend.kind != BackendKind::PowerOnly)
                || s.power.windows_capabilities.epp
                || s.power.windows_capabilities.boost_mode))
}

fn objective(value: AutoTuneObjective) -> &'static str {
    use AutoTuneObjective::*;
    match value {
        MaxFps => "Maximum FPS",
        StableFrametime => "Stable frametime",
        Best1PctLow => "Best 1% low",
        PerfPerWatt => "Performance per watt",
        LowerTemp => "Lower temperature",
        BalancedGaming => "Balanced gaming",
    }
}
