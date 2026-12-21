use super::*;
use egui::ComboBox;

const MODES: [WindowsPowerMode; 3] = [
    WindowsPowerMode::BestPowerEfficiency,
    WindowsPowerMode::Balanced,
    WindowsPowerMode::BestPerformance,
];

impl Workspace {
    pub(super) fn windows_power(&mut self, ui: &mut Ui, s: &CoreStatusSnapshot) {
        let p = &s.power;
        let c = &s.capabilities;
        panel(ui, "Windows power plan and mode", |ui| {
            ui.weak(
                "Choose a Windows plan, then its Power Mode overlay when supported. These choices apply immediately; advanced AC/DC processor requests are separate below.",
            );
            egui::Grid::new("power")
                .spacing([24.0, 8.0])
                .show(ui, |ui| {
                    label_with_tip(
                        ui,
                        "Windows Power Plan",
                        "Selects the active Windows power scheme (for example Balanced or OEM Laptop). Separate from Power Mode overlays.",
                    );
                    ui.add_enabled_ui(
                        c.windows_power_plan && !p.available_plans.is_empty(),
                        |ui| {
                            ComboBox::from_id_salt("plan")
                                .selected_text(&p.active_plan_name)
                                .show_ui(ui, |ui| {
                                    for plan in &p.available_plans {
                                        if ui
                                            .selectable_label(
                                                plan.guid == p.active_plan_guid,
                                                &plan.name,
                                            )
                                            .clicked()
                                        {
                                            self.queue(IpcRequest::SetWindowsPowerPlan {
                                                guid: plan.guid.clone(),
                                            });
                                        }
                                    }
                                });
                        },
                    );
                    ui.end_row();
                    label_with_tip(
                        ui,
                        "Windows Power Mode",
                        "Windows power slider overlay (Best Power Efficiency, Balanced, Best Performance). Works on Balanced and Balanced-based power plans (such as Laptop).",
                    );
                    ui.add_enabled_ui(
                        c.windows_power_mode && p.overlay_supported_on_active_plan,
                        |ui| {
                            ComboBox::from_id_salt("mode")
                                .selected_text(p.active_power_mode.display_name())
                                .show_ui(ui, |ui| {
                                    for mode in MODES {
                                        if ui
                                            .selectable_label(
                                                mode == p.active_power_mode,
                                                mode.display_name(),
                                            )
                                            .clicked()
                                        {
                                            self.queue(IpcRequest::SetWindowsPowerMode { mode });
                                        }
                                    }
                                });
                        },
                    );
                    ui.end_row();
                });
            if !p.overlay_supported_on_active_plan {
                ui.colored_label(
                    colors(ui).warning,
                    "Power Mode is unavailable on High Performance or Power Saver plans. Switch to Balanced or a Balanced-based plan (such as Laptop).",
                );
            }
            if !c.windows_power_plan {
                ui.colored_label(
                    colors(ui).muted,
                    "Windows plan switching is unsupported by the current backend.",
                );
            }
            if !c.windows_power_mode {
                ui.colored_label(
                    colors(ui).muted,
                    "Windows Power Mode overlay is unsupported by the current backend.",
                );
            }
        });
        self.advanced_power(ui, s);
        overview::readback(ui, s);
    }
}

impl Workspace {
    fn advanced_power(&mut self, ui: &mut Ui, s: &CoreStatusSnapshot) {
        panel(ui, "Advanced AC/DC processor settings", |ui| {
            ui.weak(
                "These requests tune Windows processor behavior independently for plugged-in (AC) and battery (DC) power.",
            );
            segmented_control(ui, &mut self.dc, &[(false, "AC"), (true, "DC")]);
            let caps = &s.power.windows_capabilities;
            let cppc = caps
                .autonomous_cppc_enabled
                .map_or("Unavailable", |v| if v { "Enabled" } else { "Disabled" });
            ui.label(format!("Autonomous CPPC / {cppc}"));
            if !caps.cppc_explanation.is_empty() {
                ui.weak(&caps.cppc_explanation);
            }
            let p = &s.power;
            let dc = self.dc;
            let index = usize::from(dc);
            let current = AdvancedProcessorPowerRequest {
                epp_percent: if dc {
                    p.dc_epp_percent
                } else {
                    p.ac_epp_percent
                },
                boost_mode: if dc { p.dc_boost_mode } else { p.ac_boost_mode },
                min_state: if dc { p.dc_min_state } else { p.ac_min_state },
                max_state: if dc { p.dc_max_state } else { p.ac_max_state },
                max_freq_mhz: if dc {
                    p.dc_max_freq_mhz
                } else {
                    p.ac_max_freq_mhz
                },
                min_parked_cores_pct: if dc {
                    p.dc_min_parked_cores_pct
                } else {
                    p.ac_min_parked_cores_pct
                },
                max_parked_cores_pct: if dc {
                    p.dc_max_parked_cores_pct
                } else {
                    p.ac_max_parked_cores_pct
                },
                core_parking_inc_policy: if dc {
                    p.dc_core_parking_inc_policy
                } else {
                    p.ac_core_parking_inc_policy
                },
                core_parking_dec_policy: if dc {
                    p.dc_core_parking_dec_policy
                } else {
                    p.ac_core_parking_dec_policy
                },
                perf_inc_policy: if dc {
                    p.dc_perf_inc_policy
                } else {
                    p.ac_perf_inc_policy
                },
                perf_dec_policy: if dc {
                    p.dc_perf_dec_policy
                } else {
                    p.ac_perf_dec_policy
                },
                perf_inc_threshold_pct: if dc {
                    p.dc_perf_inc_threshold_pct
                } else {
                    p.ac_perf_inc_threshold_pct
                },
                perf_dec_threshold_pct: if dc {
                    p.dc_perf_dec_threshold_pct
                } else {
                    p.ac_perf_dec_threshold_pct
                },
                perf_inc_time: if dc {
                    p.dc_perf_inc_time
                } else {
                    p.ac_perf_inc_time
                },
                perf_dec_time: if dc {
                    p.dc_perf_dec_time
                } else {
                    p.ac_perf_dec_time
                },
            };
            let mut draft = self.processor[index].clone().unwrap_or_default();
            egui::Grid::new("advanced_power")
                .num_columns(3)
                .spacing([12.0, 4.0])
                .striped(true)
                .show(ui, |ui| {
                    ui.weak("Setting");
                    ui.weak("Windows readback");
                    ui.weak("Requested");
                    ui.end_row();
                    edit(
                        ui,
                        "Energy performance preference (%)",
                        caps.epp,
                        current.epp_percent,
                        &mut draft.epp_percent,
                        |ui, value| {
                            let mut enabled = value.is_some();
                            ui.horizontal(|ui| {
                                if ui
                                    .checkbox(&mut enabled, "")
                                    .on_hover_text("Include EPP in request")
                                    .changed()
                                {
                                    *value = enabled.then_some(current.epp_percent.unwrap_or(50));
                                }
                                if let Some(epp) = value {
                                    ui.add(egui::Slider::new(epp, 0..=100).suffix("%"));
                                } else {
                                    ui.weak("Keep");
                                }
                            });
                        },
                    );
                    edit(
                        ui,
                        "Processor boost mode",
                        caps.boost_mode,
                        current.boost_mode,
                        &mut draft.boost_mode,
                        |ui, value| {
                            choice(ui, value, (0..7).filter_map(ProcessorBoostMode::from_index))
                        },
                    );
                    edit(
                        ui,
                        "Minimum processor state (%)",
                        caps.min_max_state,
                        current.min_state,
                        &mut draft.min_state,
                        |ui, value| number(ui, value, 100),
                    );
                    edit(
                        ui,
                        "Maximum processor state (%)",
                        caps.min_max_state,
                        current.max_state,
                        &mut draft.max_state,
                        |ui, value| number(ui, value, 100),
                    );
                    edit(
                        ui,
                        "Maximum CPU frequency (MHz)",
                        caps.max_freq,
                        current.max_freq_mhz,
                        &mut draft.max_freq_mhz,
                        |ui, value| number(ui, value, 20000),
                    );
                    edit(
                        ui,
                        "Minimum unparked cores (%)",
                        caps.core_parking_min,
                        current.min_parked_cores_pct,
                        &mut draft.min_parked_cores_pct,
                        |ui, value| number(ui, value, 100),
                    );
                    edit(
                        ui,
                        "Maximum unparked cores (%)",
                        caps.core_parking_max,
                        current.max_parked_cores_pct,
                        &mut draft.max_parked_cores_pct,
                        |ui, value| number(ui, value, 100),
                    );
                    edit(
                        ui,
                        "Core parking increase policy",
                        caps.core_parking_policies,
                        current.core_parking_inc_policy,
                        &mut draft.core_parking_inc_policy,
                        |ui, value| {
                            choice(ui, value, (0..3).filter_map(CoreParkingPolicy::from_index))
                        },
                    );
                    edit(
                        ui,
                        "Core parking decrease policy",
                        caps.core_parking_policies,
                        current.core_parking_dec_policy,
                        &mut draft.core_parking_dec_policy,
                        |ui, value| {
                            choice(ui, value, (0..3).filter_map(CoreParkingPolicy::from_index))
                        },
                    );
                    edit(
                        ui,
                        "Performance increase policy",
                        caps.perf_policies,
                        current.perf_inc_policy,
                        &mut draft.perf_inc_policy,
                        |ui, value| {
                            choice(ui, value, (0..4).filter_map(PerfScalingPolicy::from_index))
                        },
                    );
                    edit(
                        ui,
                        "Performance decrease policy",
                        caps.perf_policies,
                        current.perf_dec_policy,
                        &mut draft.perf_dec_policy,
                        |ui, value| {
                            choice(ui, value, (0..4).filter_map(PerfScalingPolicy::from_index))
                        },
                    );
                    edit(
                        ui,
                        "Performance increase threshold (%)",
                        caps.perf_thresholds,
                        current.perf_inc_threshold_pct,
                        &mut draft.perf_inc_threshold_pct,
                        |ui, value| number(ui, value, 100),
                    );
                    edit(
                        ui,
                        "Performance decrease threshold (%)",
                        caps.perf_thresholds,
                        current.perf_dec_threshold_pct,
                        &mut draft.perf_dec_threshold_pct,
                        |ui, value| number(ui, value, 100),
                    );
                    edit(
                        ui,
                        "Performance increase interval",
                        caps.perf_intervals,
                        current.perf_inc_time,
                        &mut draft.perf_inc_time,
                        |ui, value| number(ui, value, 100000),
                    );
                    edit(
                        ui,
                        "Performance decrease interval",
                        caps.perf_intervals,
                        current.perf_dec_time,
                        &mut draft.perf_dec_time,
                        |ui, value| number(ui, value, 100000),
                    );
                });
            let changed = draft != AdvancedProcessorPowerRequest::default();
            let min = draft.min_state.or(current.min_state);
            let max = draft.max_state.or(current.max_state);
            let parking_min = draft.min_parked_cores_pct.or(current.min_parked_cores_pct);
            let parking_max = draft.max_parked_cores_pct.or(current.max_parked_cores_pct);
            let valid = !min.zip(max).is_some_and(|(a, b)| a > b)
                && !parking_min.zip(parking_max).is_some_and(|(a, b)| a > b);
            if !valid {
                ui.colored_label(
                    colors(ui).warning,
                    "Minimum limits must be at or below their maximum.",
                );
            }
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(changed && valid, egui::Button::new("Apply"))
                    .clicked()
                {
                    self.queue(IpcRequest::SetAdvancedProcessorPower {
                        ac: !dc,
                        settings: draft.clone(),
                    });
                }
                if ui
                    .add_enabled(changed, egui::Button::new("Reset draft"))
                    .clicked()
                {
                    draft = AdvancedProcessorPowerRequest::default();
                }
            });
            self.processor[index] =
                (draft != AdvancedProcessorPowerRequest::default()).then_some(draft);
        });
    }
}

fn edit<T: std::fmt::Debug + Copy>(
    ui: &mut Ui,
    label: &str,
    supported: bool,
    actual: Option<T>,
    draft: &mut Option<T>,
    input: impl FnOnce(&mut Ui, &mut Option<T>),
) {
    ui.label(label);
    ui.label(actual.map_or_else(|| "Unavailable".into(), |v| format!("{v:?}")));
    if supported {
        ui.push_id(label, |ui| input(ui, draft));
    } else {
        *draft = None;
        ui.add_enabled(false, egui::Button::new("Unsupported"))
            .on_disabled_hover_text(
                "Windows does not expose this setting for the current hardware or plan.",
            );
    }
    ui.end_row();
}

fn number<T: egui::emath::Numeric>(ui: &mut Ui, value: &mut Option<T>, max: T) {
    ui.horizontal(|ui| {
        let mut change = value.is_some();
        if ui
            .checkbox(&mut change, "")
            .on_hover_text("Include in request")
            .changed()
        {
            *value = change.then(|| T::from_f64(0.0));
        }
        if let Some(value) = value {
            ui.add(egui::DragValue::new(value).range(T::from_f64(0.0)..=max));
        } else {
            ui.weak("Keep");
        }
    });
}

fn choice<T: Copy + PartialEq + std::fmt::Debug>(
    ui: &mut Ui,
    value: &mut Option<T>,
    options: impl Iterator<Item = T>,
) {
    ComboBox::from_id_salt("policy")
        .selected_text(value.map_or_else(|| "Keep".into(), |v| format!("{v:?}")))
        .show_ui(ui, |ui| {
            ui.selectable_value(value, None, "Keep");
            for option in options {
                ui.selectable_value(value, Some(option), format!("{option:?}"));
            }
        });
}
