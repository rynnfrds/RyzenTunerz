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
        let capture_available = s.is_mock
            || s.capabilities.etw_capture_available
            || s.capabilities.presentmon_available;
        let tuning_available = s.is_mock
            || ((s.backend.available && s.backend.kind != BackendKind::PowerOnly)
                || s.power.windows_capabilities.epp
                || s.power.windows_capabilities.boost_mode);
        let available = autotune_available(s);
        let target = !config.target_exe.trim().is_empty() || config.target_pid.is_some();
        let benchmark_running = s.benchmark.phase == BenchmarkPhase::Running;
        let best_applied = state.phase == BenchmarkPhase::Completed
            && state.status_message == "Applied the winning AutoTune candidate";
        let rollback_available = state.baseline.is_some()
            && !running
            && (best_applied || state.phase == BenchmarkPhase::Failed);
        panel(ui, "Temporary AutoTune run", |ui| {
            ui.label(
                "AutoTune captures a baseline, tries temporary settings, then restores the baseline. Apply best is the separate action that keeps the winning candidate.",
            );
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
            ui.horizontal_wrapped(|ui| {
                status(
                    ui,
                    if capture_available {
                        "Frame capture available"
                    } else {
                        "Frame capture unavailable"
                    },
                    if capture_available {
                        colors(ui).ok
                    } else {
                        colors(ui).warning
                    },
                );
                status(
                    ui,
                    if tuning_available {
                        "Tuning backend available"
                    } else {
                        "Tuning backend unavailable"
                    },
                    if tuning_available {
                        colors(ui).ok
                    } else {
                        colors(ui).warning
                    },
                );
            });
            if !target {
                ui.colored_label(
                    colors(ui).warning,
                    "Blocked: choose a target executable or select a running app.",
                );
            }
            if !capture_available {
                ui.colored_label(
                    colors(ui).warning,
                    "Blocked: neither PresentMon nor native ETW frame capture is available.",
                );
            }
            if !tuning_available {
                ui.colored_label(
                    colors(ui).warning,
                    "Blocked: processor tuning and Windows EPP/boost controls are unavailable.",
                );
            }
            if benchmark_running {
                ui.colored_label(
                    colors(ui).warning,
                    "Blocked: a benchmark capture is running. Finish or cancel it before AutoTune.",
                );
            }
            if best_applied {
                ui.colored_label(
                    colors(ui).warning,
                    "Use Rollback to restore the previous settings before starting another AutoTune run.",
                );
            }
            super::benchmarks::native_etw_note(ui, s);
            ui.weak(
                "Candidate generation respects supported hardware and OEM safety limits. VRM, voltage, and thermal ceilings are not search targets.",
            );
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        available
                            && target
                            && !running
                            && !benchmark_running
                            && !best_applied,
                        egui::Button::new("Start AutoTune"),
                    )
                    .clicked()
                {
                    self.autotune_review_candidate = None;
                    self.queue(IpcRequest::StartAutoTune {
                        config: config.clone(),
                    });
                }
                if ui
                    .add_enabled(running, egui::Button::new("Cancel"))
                    .clicked()
                {
                    self.queue(IpcRequest::CancelAutoTune);
                    self.autotune_review_candidate = None;
                }
                if ui
                    .add_enabled(
                        rollback_available,
                        egui::Button::new("Rollback"),
                    )
                    .clicked()
                {
                    self.confirmation = Some((
                        "Roll back AutoTune",
                        "Restore the hardware and Windows power values saved before this AutoTune session.",
                        IpcRequest::RollbackAutoTune,
                    ));
                }
            });
        });
        self.autotune = Some(config.clone());
        panel(ui, "Step progress", |ui| {
            ui.label(progress_label(state.phase, &state.status_message));
            if running {
                status(ui, "Temporary candidate active", colors(ui).accent);
            } else if best_applied {
                status(ui, "Winning candidate applied", colors(ui).ok);
            } else if state.phase == BenchmarkPhase::Completed {
                status(
                    ui,
                    "Baseline restored; review a winner to apply",
                    colors(ui).muted,
                );
            }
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
                    if best_applied {
                        status(ui, "Already applied", colors(ui).ok);
                    } else if ui.button("Review recommendation").clicked() {
                        self.autotune_review_candidate = Some(best.index);
                    }
                    if rollback_available {
                        ui.weak("Rollback to the saved pre-run values is available above.");
                    }
                });
            });
        } else if state.phase == BenchmarkPhase::Completed {
            panel(ui, "Recommendation", |ui| {
                ui.weak("No candidate beat the baseline. There is no result to apply.");
            });
        }

        if let Some(index) = self.autotune_review_candidate
            && let Some(candidate) = state.candidates.iter().find(|c| c.index == index)
        {
            let result_config = state.config.as_ref().unwrap_or(&config);
            panel(ui, "Review AutoTune recommendation", |ui| {
                ui.heading(&candidate.name);
                ui.label(format!(
                    "Objective / {}   •   Score / {:.2}   •   Change vs baseline / {:+.1}%",
                    objective(result_config.objective),
                    candidate.score,
                    candidate.delta_vs_baseline_pct
                ));
                let target_label = if result_config.target_exe.trim().is_empty() {
                    result_config
                        .target_pid
                        .map_or_else(|| "Unavailable".to_owned(), |pid| format!("PID {pid}"))
                } else {
                    result_config.target_exe.clone()
                };
                ui.label(format!("Target / {target_label}"));
                super::benchmarks::comparison(
                    ui,
                    state.baseline.as_ref().map(|r| &r.metrics),
                    candidate.metrics.as_ref(),
                    false,
                );
                section_header(ui, "Requested processor settings");
                let tuning_requests = super::tuning_request_summary(&candidate.tuning);
                if tuning_requests.is_empty() {
                    ui.weak("No processor tuning changes are requested.");
                } else {
                    for request in tuning_requests {
                        ui.label(request);
                    }
                }
                section_header(ui, "Requested Windows settings");
                let windows_requests =
                    super::windows_power_request_summary(&candidate.windows_power);
                if windows_requests.is_empty() {
                    ui.weak("No Windows power changes are requested.");
                } else {
                    for request in windows_requests {
                        ui.label(request);
                    }
                }
                section_header(ui, "Current hardware and Windows limits");
                ui.label(format!(
                    "Processor / {} / {} physical / {} logical cores",
                    s.hardware.family.display_name(),
                    s.hardware.physical_cores,
                    s.hardware.logical_cores
                ));
                ui.label(format!(
                    "Safe ceilings / STAPM {} mW / PPT {} mW",
                    s.hardware.family.max_safe_stapm_mw(),
                    s.hardware.family.max_safe_ppt_mw()
                ));
                ui.label(format!(
                    "Backend / {}   •   Windows plan / {}   •   Power mode / {}",
                    s.backend.kind.display_name(),
                    s.power.active_plan_name,
                    s.power.active_power_mode.display_name()
                ));
                ui.label(format!(
                    "Windows controls / EPP {} / Boost {} / Frequency cap {} / Core parking {}",
                    yes(s.power.windows_capabilities.epp),
                    yes(s.power.windows_capabilities.boost_mode),
                    yes(s.power.windows_capabilities.max_freq),
                    yes(s.power.windows_capabilities.core_parking_min
                        || s.power.windows_capabilities.core_parking_max)
                ));
                ui.label(format!(
                    "Run size / {} total steps including baseline / {} s per step",
                    state.total_steps, result_config.step_duration_s
                ));
                ui.weak(
                    "These values come from the current status snapshot. Candidate limits are bounded by the processor family and supported settings.",
                );
                section_header(ui, "Recovery");
                if rollback_available {
                    ui.label(
                        "Rollback is available above and restores the pre-run hardware and Windows power values.",
                    );
                } else if running {
                    ui.label(
                        "Cancel AutoTune to stop the temporary run and restore the pre-run settings.",
                    );
                } else if state.baseline.is_some() {
                    ui.label(
                        "AutoTune restores the baseline after testing. Apply best keeps the winner; Rollback becomes available after that.",
                    );
                } else {
                    ui.colored_label(
                        colors(ui).warning,
                        "No AutoTune rollback baseline is available.",
                    );
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label("Optional profile name");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.recommendation_name)
                            .desired_width(180.0)
                            .char_limit(64),
                    );
                });
                let apply_allowed = state.phase == BenchmarkPhase::Completed
                    && state.best_candidate_index == Some(candidate.index)
                    && candidate.metrics.is_some()
                    && candidate.accepted
                    && !running
                    && !best_applied;
                if state.phase != BenchmarkPhase::Completed {
                    ui.colored_label(
                        colors(ui).warning,
                        "Blocked: complete AutoTune before applying a recommendation.",
                    );
                } else if state.best_candidate_index != Some(candidate.index) {
                    ui.colored_label(
                        colors(ui).warning,
                        "Blocked: this candidate is no longer the current best result.",
                    );
                } else if candidate.metrics.is_none() {
                    ui.colored_label(
                        colors(ui).warning,
                        "Blocked: this candidate has no benchmark measurements.",
                    );
                } else if !candidate.accepted {
                    ui.colored_label(
                        colors(ui).warning,
                        "Blocked: this candidate did not meet AutoTune acceptance criteria.",
                    );
                } else if best_applied {
                    ui.colored_label(
                        colors(ui).warning,
                        "This winning candidate has already been applied.",
                    );
                }
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(apply_allowed, egui::Button::new("Apply best"))
                        .clicked()
                    {
                        let name = self.recommendation_name.trim();
                        self.queue(IpcRequest::ApplyAutoTuneBest {
                            save_profile_name: (!name.is_empty()).then(|| name.to_owned()),
                        });
                        self.autotune_review_candidate = None;
                    }
                    if ui.button("Discard review").clicked() {
                        self.autotune_review_candidate = None;
                    }
                });
            });
        } else if self.autotune_review_candidate.is_some() {
            self.autotune_review_candidate = None;
        }

        ui.weak(
            "The report below is the latest general tuning apply. Check its profile and timestamp; it may describe an earlier action and is not automatically linked to this recommendation.",
        );
        super::overview::readback(ui, s);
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
