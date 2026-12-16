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
        Some("Recovery temperature must be below the high threshold.")
    } else if config.cpu_low_percent >= config.cpu_high_percent {
        Some("Low load must be below high load.")
    } else if config.min_stapm_mw < MIN_POWER_LIMIT_MW {
        Some("Minimum STAPM must be at least 8000 mW.")
    } else if config.min_stapm_mw > config.max_stapm_mw {
        Some("Minimum STAPM must not exceed maximum STAPM.")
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
        ui.horizontal_wrapped(|ui| {
            let can_toggle = available || a.enabled;
            checkbox_with_tip(
                ui,
                &mut a.enabled,
                "Enable adaptive performance",
                "Optional control loop that dynamically adjusts STAPM power limit based on CPU temperature, CPU load, power source, and discrete GPU load.",
                can_toggle,
            );
            if !available {
                ui.weak("STAPM control unavailable");
            } else if s.adaptive_state.active {
                status(ui, "Active", colors(ui).ok);
            } else {
                ui.weak("Inactive");
            }
        });
        ui.columns(2, |cols| {
            panel(&mut cols[0], "Temperature & CPU load", |ui| {
                egui::Grid::new("hysteresis").show(ui, |ui| {
                    input(
                        ui,
                        "High temperature",
                        "CPU Tctl threshold (°C). Reaching or exceeding this temperature causes adaptive tuning to step STAPM down.",
                        &mut a.temp_high_c,
                        1.0..=105.0,
                        " °C",
                    );
                    input(
                        ui,
                        "Recover below",
                        "Lower CPU Tctl hysteresis threshold (°C). Temperature must drop below this mark before STAPM can increase again.",
                        &mut a.temp_recover_c,
                        0.0..=104.0,
                        " °C",
                    );
                    input(
                        ui,
                        "High CPU load",
                        "CPU busy percentage (%) considered high demand; allows stepping STAPM upward when thermal headroom is available.",
                        &mut a.cpu_high_percent,
                        1.0..=100.0,
                        " %",
                    );
                    input(
                        ui,
                        "Low CPU load",
                        "CPU busy percentage (%) below which the system is treated as idle, stretching polling to Idle interval and easing STAPM toward Minimum.",
                        &mut a.cpu_low_percent,
                        0.0..=99.0,
                        " %",
                    );
                });
            });
            panel(&mut cols[1], "Sampling & cooldown", |ui| {
                egui::Grid::new("timings").show(ui, |ui| {
                    input(
                        ui,
                        "Base interval",
                        "Polling interval (ms) used when adaptive performance is active and CPU load is above the idle threshold.",
                        &mut a.base_interval_ms,
                        250..=120000,
                        " ms",
                    );
                    input(
                        ui,
                        "Idle interval",
                        "Slower polling interval (ms) used when CPU is idle to keep background CPU usage near zero.",
                        &mut a.idle_interval_ms,
                        250..=300000,
                        " ms",
                    );
                    input(
                        ui,
                        "Cooldown",
                        "Minimum wait time (ms) after any STAPM change or firmware rejection before another adjustment is allowed.",
                        &mut a.cooldown_ms,
                        0..=600000,
                        " ms",
                    );
                });
                checkbox_with_tip(
                    ui,
                    &mut a.battery_eco_bias,
                    "Favor efficiency on battery",
                    "Caps adaptive STAPM to the midpoint between Minimum and Maximum STAPM while unplugged on battery power.",
                    true,
                );
            });
        });
        ui.columns(2, |cols| {
            panel(&mut cols[0], "Power budget", |ui| {
                egui::Grid::new("step").show(ui, |ui| {
                    input(
                        ui,
                        "Adjustment step",
                        "STAPM power step size (mW) applied per adaptive increase or decrease decision.",
                        &mut a.step_mw,
                        1..=cap,
                        " mW",
                    );
                    input(
                        ui,
                        "Minimum STAPM",
                        "Lowest sustained STAPM floor (mW) adaptive tuning is permitted to set (minimum 8000 mW).",
                        &mut a.min_stapm_mw,
                        MIN_POWER_LIMIT_MW..=cap,
                        " mW",
                    );
                    input(
                        ui,
                        "Maximum STAPM",
                        "Highest sustained STAPM ceiling (mW) adaptive tuning can request, bounded by hardware safety limits.",
                        &mut a.max_stapm_mw,
                        MIN_POWER_LIMIT_MW..=cap,
                        " mW",
                    );
                });
            });
            panel(&mut cols[1], "Dedicated GPU headroom", |ui| {
                checkbox_with_tip(
                    ui,
                    &mut a.dgpu_headroom_enabled,
                    "Reserve thermal and power headroom",
                    "Reduces CPU STAPM when a discrete GPU is active or warm so both chips share chassis cooling and power delivery.",
                    true,
                );
                ui.add_enabled_ui(a.dgpu_headroom_enabled, |ui| {
                    egui::Grid::new("gpu").show(ui, |ui| {
                        input(
                            ui,
                            "Temperature",
                            "Discrete GPU temperature threshold (°C) triggering CPU power capping when a dGPU temperature sensor is present.",
                            &mut a.dgpu_temp_threshold_c,
                            1.0..=105.0,
                            " °C",
                        );
                        input(
                            ui,
                            "Utilization",
                            "Discrete GPU utilization threshold (%) activating CPU power capping during GPU-intensive workloads.",
                            &mut a.dgpu_util_threshold_percent,
                            0.0..=100.0,
                            " %",
                        );
                        input(
                            ui,
                            "CPU cap ratio",
                            "Fraction (0.01 to 1.0) between Minimum and Maximum STAPM used to cap CPU wattage while dGPU headroom mode is active.",
                            &mut a.dgpu_cpu_cap_ratio,
                            0.01..=1.0,
                            "",
                        );
                    });
                    if s.telemetry.as_ref().and_then(|t| t.dgpu_temp_c).is_none() {
                        ui.weak("dGPU temp sensor unavailable; util trigger active if dGPU present.");
                    }
                });
            });
        });
        let issue = if a.enabled && a.max_stapm_mw > cap {
            Some("Reduce maximum STAPM to the supported hardware limit.")
        } else {
            validate(&a)
        };
        if let Some(text) = issue {
            ui.colored_label(colors(ui).warning, text);
        }
        let changed = a != s.config.adaptive;
        self.adaptive = changed.then(|| a.clone());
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
                .add_enabled(changed, egui::Button::new("Reset"))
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
