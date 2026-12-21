use super::*;

fn input<T: egui::emath::Numeric>(
    ui: &mut Ui,
    name: &str,
    help: &str,
    value: &mut T,
    range: std::ops::RangeInclusive<T>,
    unit: &str,
) {
    label_with_tip(ui, name, help);
    ui.add(
        egui::DragValue::new(value)
            .range(range)
            .clamp_existing_to_range(false)
            .speed(if unit == " ms" || unit == " mW" {
                100.0
            } else {
                0.1
            })
            .suffix(unit),
    );
    ui.end_row();
}

fn validate(config: &AdaptiveConfig) -> Option<&'static str> {
    if config.temp_recover_c >= config.temp_high_c {
        Some("Cool threshold must stay below Hot threshold.")
    } else if config.cpu_low_percent >= config.cpu_high_percent {
        Some("Idle CPU load must stay below Busy CPU load.")
    } else if config.min_stapm_mw < MIN_POWER_LIMIT_MW {
        Some("Minimum power (STAPM) must be at least 8000 mW.")
    } else if config.min_stapm_mw > config.max_stapm_mw {
        Some("Minimum power must not exceed Maximum power (STAPM).")
    } else {
        None
    }
}

impl Workspace {
    pub(super) fn adaptive(&mut self, ui: &mut Ui, s: &CoreStatusSnapshot) {
        let mut a = self
            .adaptive
            .clone()
            .unwrap_or_else(|| s.config.adaptive.clone());
        let available = s.backend.kind != BackendKind::PowerOnly
            && s.backend.available
            && s.capabilities.stapm_limit;
        let cap = if s.is_mock {
            AdaptiveConfig::default().max_stapm_mw
        } else {
            s.hardware.family.max_safe_stapm_mw()
        };
        let runtime = &s.adaptive_state;
        panel(ui, "Adaptive status and control", |ui| {
            ui.horizontal_wrapped(|ui| {
                let can_toggle = available || a.enabled;
                checkbox_with_tip(
                    ui,
                    &mut a.enabled,
                    "Enable adaptive power changes",
                    "Adaptive Performance: Optional loop that adjusts sustained power (STAPM) from CPU temperature, CPU load, AC/battery status, and dGPU load.",
                    can_toggle,
                );
                status(
                    ui,
                    if s.config.adaptive.enabled {
                        "Saved configuration enabled"
                    } else {
                        "Saved configuration disabled"
                    },
                    if s.config.adaptive.enabled {
                        colors(ui).accent
                    } else {
                        colors(ui).muted
                    },
                );
                status(
                    ui,
                    if runtime.active { "Runtime active" } else { "Runtime inactive" },
                    if runtime.active {
                        colors(ui).ok
                    } else {
                        colors(ui).muted
                    },
                );
            });
            if !available {
                ui.colored_label(
                    colors(ui).warning,
                    "Power control unavailable: Adaptive requires a supported STAPM backend.",
                );
            }
            if !runtime.decision_reason.is_empty() {
                ui.label(&runtime.decision_reason);
            } else if !s.config.adaptive.enabled {
                ui.weak("Adaptive changes are disabled in the saved configuration.");
            } else if !runtime.active {
                ui.weak("No active adaptive adjustment is reported in this snapshot.");
            }
        });
        panel(ui, "Workload and strategy", |ui| {
            ui.weak(
                "Runtime readings describe the last reported decision. Changes below remain a draft until saved.",
            );
            let state = runtime;
            status(ui, &format!("{:?}", state.workload), colors(ui).accent);
            ui.add(
                egui::ProgressBar::new(state.confidence.clamp(0.0, 1.0))
                    .text(format!("Confidence {:.0}%", state.confidence * 100.0)),
            );
            ui.label(format!(
                "Current / {}",
                state.current_adjustment.as_deref().unwrap_or("Unavailable")
            ));
            ui.label(format!(
                "Previous / {}",
                state
                    .previous_adjustment
                    .as_deref()
                    .unwrap_or("Unavailable")
            ));
            if !state.decision_reason.is_empty() {
                ui.label(&state.decision_reason);
            }
            ui.monospace(format!(
                "Cooldown {:.1} s",
                state.cooldown_remaining_ms as f64 / 1000.0
            ));
            egui::ComboBox::from_label("Strategy")
                .selected_text(format!("{:?}", a.strategy))
                .show_ui(ui, |ui| {
                    use AdaptiveStrategy::*;
                    for (choice, label) in [
                        (Balanced, "Balanced"),
                        (PreferGpu, "Prefer GPU"),
                        (PreferCpu, "Prefer CPU"),
                        (QuietThermal, "Quiet thermal"),
                        (BatterySaver, "Battery saver"),
                    ] {
                        ui.selectable_value(&mut a.strategy, choice, label);
                    }
                });
            ui.checkbox(&mut a.igpu_balance_enabled, "iGPU-aware power balance");
            ui.add_enabled(
                s.power.windows_capabilities.epp,
                egui::Checkbox::new(&mut a.allow_epp_adaptation, "Allow EPP adaptation"),
            );
            ui.add_enabled(
                s.power.windows_capabilities.boost_mode,
                egui::Checkbox::new(&mut a.allow_boost_adaptation, "Allow boost adaptation"),
            );
        });
        panel_pair(
            ui,
            ("Temperature & CPU load", |ui: &mut Ui| {
                egui::Grid::new("hysteresis").show(ui, |ui| {
                    input(
                        ui,
                        "Hot threshold",
                        "High Temperature (Tctl °C): Reaching or exceeding this CPU temp makes auto tuning step Sustained power (STAPM) down.",
                        &mut a.temp_high_c,
                        1.0..=105.0,
                        " °C",
                    );
                    input(
                        ui,
                        "Cool threshold",
                        "Recovery Temperature (Hysteresis °C): CPU temp must drop below this mark before Sustained power can step up again.",
                        &mut a.temp_recover_c,
                        0.0..=104.0,
                        " °C",
                    );
                    input(
                        ui,
                        "Busy CPU load",
                        "High CPU Load (%): Usage threshold qualifying as heavy demand so power can step up when temperatures are cool.",
                        &mut a.cpu_high_percent,
                        1.0..=100.0,
                        " %",
                    );
                    input(
                        ui,
                        "Idle CPU load",
                        "Low CPU Load (%): Usage below this threshold enters idle polling (Idle check) and eases Sustained power toward Minimum.",
                        &mut a.cpu_low_percent,
                        0.0..=99.0,
                        " %",
                    );
                });
            }),
            ("Check speed & cooldown", |ui: &mut Ui| {
                egui::Grid::new("timings").show(ui, |ui| {
                    input(
                        ui,
                        "Active check",
                        "Base Sampling Interval (ms): How often auto tuning samples sensors while the CPU is busy.",
                        &mut a.base_interval_ms,
                        250..=120000,
                        " ms",
                    );
                    input(
                        ui,
                        "Idle check",
                        "Idle Sampling Interval (ms): Slower polling interval when CPU is idle to keep background usage near zero.",
                        &mut a.idle_interval_ms,
                        250..=300000,
                        " ms",
                    );
                    input(
                        ui,
                        "Wait between steps",
                        "Cooldown (ms): Minimum pause after each STAPM change or firmware rejection before making another change.",
                        &mut a.cooldown_ms,
                        0..=600000,
                        " ms",
                    );
                });
                checkbox_with_tip(
                    ui,
                    &mut a.battery_eco_bias,
                    "Save power on battery",
                    "Battery Eco Bias: Caps adaptive STAPM to the midpoint between Minimum and Maximum power while unplugged.",
                    true,
                );
            }),
        );
        panel_pair(
            ui,
            ("Power range", |ui: &mut Ui| {
                egui::Grid::new("step").show(ui, |ui| {
                    input(
                        ui,
                        "Step size",
                        "STAPM Adjustment Step (mW): Power increment or decrement applied per adaptive decision.",
                        &mut a.step_mw,
                        1..=cap,
                        " mW",
                    );
                    input(
                        ui,
                        "Minimum power",
                        "Minimum STAPM (mW): Lowest sustained power floor allowed for auto tuning (minimum 8000 mW).",
                        &mut a.min_stapm_mw,
                        MIN_POWER_LIMIT_MW..=cap,
                        " mW",
                    );
                    input(
                        ui,
                        "Maximum power",
                        "Maximum STAPM (mW): Highest sustained power ceiling auto tuning can request within hardware safety caps.",
                        &mut a.max_stapm_mw,
                        MIN_POWER_LIMIT_MW..=cap,
                        " mW",
                    );
                });
            }),
            ("Dedicated GPU sharing", |ui: &mut Ui| {
                checkbox_with_tip(
                    ui,
                    &mut a.dgpu_headroom_enabled,
                    "Share power with dedicated GPU",
                    "dGPU Headroom Mode: Lowers CPU power when a discrete GPU is busy or warm so both share chassis cooling and power.",
                    true,
                );
                ui.add_enabled_ui(a.dgpu_headroom_enabled, |ui| {
                    egui::Grid::new("gpu").show(ui, |ui| {
                        input(
                            ui,
                            "GPU temp trigger",
                            "dGPU Temperature Threshold (°C): Activates CPU capping when a discrete GPU temp sensor is available.",
                            &mut a.dgpu_temp_threshold_c,
                            1.0..=105.0,
                            " °C",
                        );
                        input(
                            ui,
                            "GPU load trigger",
                            "dGPU Utilization Threshold (%): Activates CPU capping during discrete GPU workloads.",
                            &mut a.dgpu_util_threshold_percent,
                            0.0..=100.0,
                            " %",
                        );
                        input(
                            ui,
                            "CPU power share",
                            "dGPU CPU Cap Ratio (0.01 to 1.0): Fraction of Minimum-to-Maximum STAPM reserved for CPU during dGPU load.",
                            &mut a.dgpu_cpu_cap_ratio,
                            0.01..=1.0,
                            "",
                        );
                    });
                    if s.telemetry.as_ref().and_then(|t| t.dgpu_temp_c).is_none() {
                        ui.weak("Dedicated GPU temp sensor unavailable; load trigger active if dGPU present.");
                    }
                });
            }),
        );
        let issue = if a.enabled && a.max_stapm_mw > cap {
            Some("Reduce Maximum power to the supported hardware limit.")
        } else {
            validate(&a)
        };
        if let Some(text) = issue {
            ui.colored_label(colors(ui).warning, text);
        }
        let changed = a != s.config.adaptive;
        self.adaptive = changed.then(|| a.clone());
        if changed {
            status(ui, "Draft changes not saved", colors(ui).warning);
        } else {
            status(ui, "Saved settings", colors(ui).muted);
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled_ui(
                    changed && issue.is_none() && (available || !a.enabled),
                    |ui| primary(ui, "Save adaptive settings"),
                )
                .inner
            {
                self.queue(IpcRequest::SetAdaptiveConfig { config: a });
            }
            if ui
                .add_enabled(changed, egui::Button::new("Discard draft"))
                .clicked()
            {
                self.adaptive = None;
            }
        });
        panel(ui, "Adaptive decisions", |ui| {
            if s.adaptive_state.recent_decisions.is_empty() {
                ui.weak(if s.config.adaptive.enabled {
                    "No decisions recorded yet."
                } else {
                    "Adaptive performance is off."
                });
                return;
            }
            let width = ui.available_width() - 320.0;
            egui::Grid::new("decisions").striped(true).show(ui, |ui| {
                for h in ["UTC", "Action", "Target", "Reason"] {
                    ui.weak(h);
                }
                ui.end_row();
                for entry in &s.adaptive_state.recent_decisions {
                    ui.monospace(time(entry.timestamp_unix_ms));
                    ui.label(&entry.action);
                    ui.monospace(format!("{} mW", entry.target_stapm_mw));
                    ui.vertical(|ui| {
                        ui.set_max_width(width);
                        ui.label(&entry.reason);
                    });
                    ui.end_row();
                }
            });
        });
    }
}
