use super::*;
use egui::{ComboBox, DragValue, Slider};
use std::ops::RangeInclusive;

const MODES: [WindowsPowerMode; 3] = [
    WindowsPowerMode::BestPowerEfficiency,
    WindowsPowerMode::Balanced,
    WindowsPowerMode::BestPerformance,
];

fn parameter<T: egui::emath::Numeric>(
    ui: &mut Ui,
    label: &str,
    help: &str,
    slot: &mut Option<T>,
    range: RangeInclusive<T>,
    initial: T,
    enabled: bool,
) {
    let mut checked = slot.is_some();
    if checkbox_with_tip(ui, &mut checked, label, help, enabled).changed() {
        *slot = checked.then_some(initial);
    }
    if let Some(value) = slot {
        ui.add_enabled(
            enabled,
            Slider::new(value, range.clone())
                .show_value(false)
                .clamping(egui::SliderClamping::Edits),
        );
        ui.add_enabled(
            enabled,
            DragValue::new(value)
                .range(range)
                .clamp_existing_to_range(false),
        );
    } else {
        ui.weak(if enabled { "Unchanged" } else { "Unavailable" });
        ui.label("");
    }
    ui.end_row();
}

fn valid_power_hierarchy(t: &TuningParams) -> bool {
    let mut prev = 0;
    for v in [t.stapm_limit_mw, t.slow_limit_mw, t.fast_limit_mw]
        .into_iter()
        .flatten()
    {
        if v < prev {
            return false;
        }
        prev = v;
    }
    true
}

fn can_apply(t: &TuningParams, s: &CoreStatusSnapshot) -> bool {
    let consent = &s.config.consent;
    valid_power_hierarchy(t)
        && (t.igpu_clock_mhz.is_none()
            || (s.capabilities.igpu_clock && consent.igpu_clock_accepted))
        && (t.co_all_core.is_none()
            || (s.capabilities.curve_optimizer_all_core && consent.curve_optimizer_accepted))
}

fn boost(ui: &mut Ui, w: &mut WindowsPowerConfig) {
    ComboBox::from_id_salt("boost")
        .width(180.0)
        .selected_text(
            w.boost_mode
                .map(|m| m.display_name())
                .unwrap_or("Unchanged"),
        )
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut w.boost_mode, None, "Unchanged");
            for &m in ProcessorBoostMode::all() {
                ui.selectable_value(&mut w.boost_mode, Some(m), m.display_name());
            }
        });
}

fn state(ui: &mut Ui, name: &str, help: &str, value: &mut Option<u8>, default: u8) {
    let mut enabled = value.is_some();
    if checkbox_with_tip(ui, &mut enabled, name, help, true).changed() {
        *value = enabled.then_some(default);
    }
    if let Some(v) = value {
        ui.add(DragValue::new(v).range(0..=100).suffix(" %"));
    }
}

fn valid_states(w: &WindowsPowerConfig) -> bool {
    w.min_processor_state.unwrap_or(0) <= w.max_processor_state.unwrap_or(100)
        && w.max_processor_state.unwrap_or(100) <= 100
}

fn valid_max_freq(max_freq_mhz: Option<u32>) -> bool {
    max_freq_mhz
        .is_none_or(|mhz| mhz == 0 || (MIN_CPU_MAX_FREQ_MHZ..=MAX_CPU_MAX_FREQ_MHZ).contains(&mhz))
}

fn valid_min_unparked(min_parked_cores_pct: Option<u8>) -> bool {
    min_parked_cores_pct
        .is_none_or(|pct| (MIN_CORE_PARKING_PCT..=MAX_CORE_PARKING_PCT).contains(&pct))
}

fn valid_windows_config(w: &WindowsPowerConfig) -> bool {
    valid_states(w)
        && w.dc_min_processor_state.unwrap_or(0) <= w.dc_max_processor_state.unwrap_or(100)
        && w.dc_max_processor_state.unwrap_or(100) <= 100
        && valid_max_freq(w.max_freq_mhz)
        && valid_max_freq(w.dc_max_freq_mhz)
        && valid_min_unparked(w.min_parked_cores_pct)
        && valid_min_unparked(w.dc_min_parked_cores_pct)
}

fn windows_limits(
    ui: &mut Ui,
    max_freq_mhz: &mut Option<u32>,
    min_parked_cores_pct: &mut Option<u8>,
) {
    ui.horizontal_wrapped(|ui| {
        ui.horizontal(|ui| {
            let mut enabled = max_freq_mhz.is_some();
            if checkbox_with_tip(
                ui,
                &mut enabled,
                "Max CPU frequency (MHz)",
                "PROCFREQMAX caps peak CPU boost. A lower cap can free up shared APU power for the iGPU. Use 0 for unlimited.",
                true,
            )
            .changed()
            {
                *max_freq_mhz = enabled.then_some(0);
            }
            if let Some(mhz) = max_freq_mhz {
                ui.add(DragValue::new(mhz).range(0..=MAX_CPU_MAX_FREQ_MHZ).clamp_existing_to_range(false));
            }
        });
        ui.horizontal(|ui| {
            let mut enabled = min_parked_cores_pct.is_some();
            if checkbox_with_tip(
                ui,
                &mut enabled,
                "Min unparked cores (%)",
                "CPMINCORES sets the minimum percentage of unparked cores. At 100%, all cores stay unparked and core parking is disabled.",
                true,
            )
            .changed()
            {
                *min_parked_cores_pct = enabled.then_some(MIN_CORE_PARKING_PCT);
            }
            if let Some(pct) = min_parked_cores_pct {
                ui.add(DragValue::new(pct).range(MIN_CORE_PARKING_PCT..=MAX_CORE_PARKING_PCT).clamp_existing_to_range(false));
            }
        });
    });
    if !valid_max_freq(*max_freq_mhz) {
        ui.colored_label(
            colors(ui).warning,
            format!(
                "Enter 0 for unlimited or {MIN_CPU_MAX_FREQ_MHZ} to {MAX_CPU_MAX_FREQ_MHZ} MHz."
            ),
        );
    }
    if !valid_min_unparked(*min_parked_cores_pct) {
        ui.colored_label(
            colors(ui).warning,
            format!("Enter {MIN_CORE_PARKING_PCT} to {MAX_CORE_PARKING_PCT}% for unparked cores."),
        );
    }
}

fn windows_fields(ui: &mut Ui, w: &mut WindowsPowerConfig, c: &Capabilities) {
    ui.horizontal_wrapped(|ui| {
        ui.add_enabled_ui(c.cpu_boost_mode, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                boost(ui, w);
                info_tip(
                    ui,
                    "Processor Performance Boost Mode: controls how aggressively Windows allows CPU turbo/precision boost above base clock.",
                );
            });
        });
        state(
            ui,
            "Min speed",
            "Minimum Processor State (%): Lowest OS CPU P-state frequency floor (0 to 100%).",
            &mut w.min_processor_state,
            5,
        );
        state(
            ui,
            "Max speed",
            "Maximum Processor State (%): Ceiling for OS CPU performance P-states. Values below 100% can suppress boost.",
            &mut w.max_processor_state,
            100,
        );
    });
    if !valid_states(w) {
        ui.colored_label(
            colors(ui).warning,
            "Enter speeds from 0 to 100%, with minimum at or below maximum.",
        );
    }
    ui.add_enabled_ui(c.windows_power_plan, |ui| {
        windows_limits(ui, &mut w.max_freq_mhz, &mut w.min_parked_cores_pct);
    });
}

impl Workspace {
    pub(super) fn tuning(&mut self, ui: &mut Ui, s: &CoreStatusSnapshot) {
        let profiles = &s.config.profiles;
        if !self.selected.is_empty()
            && !profiles.iter().any(|p| p.id == self.selected)
            && let Some(first) = profiles.first()
        {
            self.selected = first.id.clone();
        }
        panel(ui, "Profile library", |ui| {
            ui.add_enabled_ui(self.profile.is_none(), |ui| {
                ui.horizontal_wrapped(|ui| {
                    ComboBox::from_id_salt("profile")
                        .width(160.0)
                        .selected_text(profile_name(s, &self.selected))
                        .show_ui(ui, |ui| {
                            for p in profiles {
                                ui.selectable_value(&mut self.selected, p.id.clone(), &p.name);
                            }
                        });
                    if ui.button("New").clicked() {
                        self.profile = Some(Profile {
                            id: format!("custom-{}", crate::values::now_ms()),
                            name: String::new(),
                            description: String::new(),
                            kind: ProfileKind::Custom,
                            ..Default::default()
                        });
                    }
                    if let Some(p) = profiles.iter().find(|p| p.id == self.selected) {
                        if ui
                            .add_enabled(!p.is_builtin, egui::Button::new("Edit"))
                            .clicked()
                        {
                            self.profile = Some(p.clone());
                        }
                        if ui.button("Duplicate").clicked() {
                            self.queue(IpcRequest::DuplicateProfile {
                                source_id: p.id.clone(),
                                new_name: format!("{} copy", p.name),
                            });
                        }
                        if ui
                            .add_enabled(!p.is_builtin, egui::Button::new("Delete"))
                            .clicked()
                        {
                            self.confirmation = Some((
                                "Delete custom profile?",
                                "The selected profile will be removed from the library.",
                                IpcRequest::DeleteProfile {
                                    profile_id: p.id.clone(),
                                },
                            ));
                        }
                        if ui.button("Export TOML").clicked() {
                            self.queue(IpcRequest::ExportProfileToml {
                                profile_id: p.id.clone(),
                            });
                        }
                    }
                    if ui.button("Import TOML").clicked()
                        && let Some(path) = self.file(Dialog::Import)
                    {
                        match std::fs::read_to_string(path) {
                            Ok(toml_content) => {
                                self.queue(IpcRequest::ImportProfileToml { toml_content })
                            }
                            Err(e) => self.notice = Some((true, e.to_string())),
                        }
                    }
                });
                if let Some(p) = profiles.iter().find(|p| p.id == self.selected) {
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled_ui(can_apply(&p.tuning, s), |ui| {
                                primary(ui, "Apply profile")
                            })
                            .inner
                        {
                            self.queue(IpcRequest::ApplyProfile {
                                profile_id: p.id.clone(),
                            });
                        }
                        ui.weak(&p.description);
                    });
                }
            });
            if profiles.iter().all(|p| p.is_builtin) {
                ui.weak("No custom profiles. Create a profile or duplicate a preset.");
            }
        });

        let editing = self.profile.is_some();
        if let Some(mut profile) = self
            .profile
            .take()
            .or_else(|| profiles.iter().find(|p| p.id == self.selected).cloned())
        {
            let original = profile.clone();
            let mut cancel = false;
            panel(ui, "Power & thermal limits", |ui| {
                if editing && !profile.is_builtin {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Name");
                        ui.text_edit_singleline(&mut profile.name);
                        ui.label("Description");
                        ui.text_edit_singleline(&mut profile.description);
                    });
                }
                ui.weak(concat!(
                    "Check a parameter to request a change. Unchecked ",
                    "values stay under system control."
                ));
                let c = &s.capabilities;
                let family = s.hardware.family;
                let active = s.backend.available && s.backend.kind != BackendKind::PowerOnly;
                let consent = &s.config.consent;
                let t = &mut profile.tuning;
                let max = family.max_safe_stapm_mw();
                let ppt = family.max_safe_ppt_mw();
                egui::Grid::new("limits")
                    .spacing([24.0, 8.0])
                    .show(ui, |ui| {
                        parameter(
                            ui,
                            "Sustained power (mW)",
                            "STAPM Limit (Skin Temperature Aware Power Management): Long-term average APU wattage budget (1000 mW = 1 W). Must not exceed Medium burst power.",
                            &mut t.stapm_limit_mw,
                            MIN_POWER_LIMIT_MW..=max,
                            15000,
                            active && c.stapm_limit,
                        );
                        parameter(
                            ui,
                            "Short burst power (mW)",
                            "Fast PPT Limit (Package Power Tracking Fast): Short transient wattage peak for a few seconds. Must satisfy Short burst >= Medium burst.",
                            &mut t.fast_limit_mw,
                            MIN_POWER_LIMIT_MW..=ppt,
                            25000,
                            active && c.fast_limit,
                        );
                        parameter(
                            ui,
                            "Medium burst power (mW)",
                            "Slow PPT Limit (Package Power Tracking Slow): Medium-duration wattage bridged between bursts and sustained power (Sustained <= Medium <= Short).",
                            &mut t.slow_limit_mw,
                            MIN_POWER_LIMIT_MW..=ppt,
                            20000,
                            active && c.slow_limit,
                        );
                        parameter(
                            ui,
                            "Max CPU temp (°C)",
                            "Tctl Temperature Limit: CPU die thermal ceiling where the processor scales power and clocks down.",
                            &mut t.tctl_temp_c,
                            MIN_TCTL_TEMP_C..=MAX_TCTL_TEMP_C,
                            80,
                            active && c.tctl_temp,
                        );
                        parameter(
                            ui,
                            "Sustained window (s)",
                            "STAPM Time Constant: Time window in seconds governing how quickly sustained thermal budget accumulates.",
                            &mut t.stapm_time_s,
                            MIN_TIME_CONSTANT_S..=MAX_TIME_CONSTANT_S,
                            100,
                            active && c.stapm_time,
                        );
                        parameter(
                            ui,
                            "Burst duration (s)",
                            "Slow PPT Time Constant: Duration in seconds controlling how long Medium burst holds before tapering to Sustained power.",
                            &mut t.slow_time_s,
                            MIN_TIME_CONSTANT_S..=MAX_TIME_CONSTANT_S,
                            10,
                            active && c.slow_time,
                        );
                        parameter(
                            ui,
                            "Graphics clock (MHz)",
                            "iGPU Clock (set_gfx_clk): Fixed target frequency for integrated Radeon graphics. Requires hardware consent and may be unsupported on some firmwares.",
                            &mut t.igpu_clock_mhz,
                            MIN_IGPU_CLOCK_MHZ..=MAX_IGPU_CLOCK_MHZ,
                            1000,
                            active && c.igpu_clock && consent.igpu_clock_accepted,
                        );
                        parameter(
                            ui,
                            "CPU undervolt (steps)",
                            "Curve Optimizer All-Core (set_coall): Negative all-core voltage offset (-30 to 0 steps; mV per step varies by chip). Locked by BIOS on many laptops.",
                            &mut t.co_all_core,
                            MIN_CO_ALL_CORE..=MAX_CO_ALL_CORE,
                            0,
                            active
                                && c.curve_optimizer_all_core
                                && consent.curve_optimizer_accepted,
                        );
                    });
                ui.horizontal_wrapped(|ui| {
                    if active
                        && c.igpu_clock
                        && !consent.igpu_clock_accepted
                        && ui.button("Enable Graphics clock...").clicked()
                    {
                        self.confirmation = Some((
                            "Allow Graphics clock (iGPU) changes?",
                            concat!(
                                "Changing graphics frequency may cause overheating, ",
                                "display corruption or system crashes. Confirm only ",
                                "if you accept these risks."
                            ),
                            IpcRequest::GrantConsent {
                                igpu_clock: Some(true),
                                curve_optimizer: None,
                            },
                        ));
                    }
                    if active
                        && c.curve_optimizer_all_core
                        && !consent.curve_optimizer_accepted
                        && ui.button("Enable CPU undervolt...").clicked()
                    {
                        self.confirmation = Some((
                            "Allow CPU undervolt (Curve Optimizer)?",
                            concat!(
                                "Voltage offsets can cause instability, crashes and ",
                                "data loss. The voltage change in mV per step ",
                                "varies with hardware. Confirm only if you accept ",
                                "these risks."
                            ),
                            IpcRequest::GrantConsent {
                                igpu_clock: None,
                                curve_optimizer: Some(true),
                            },
                        ));
                    }
                });
                if editing && !profile.is_builtin {
                    ui.collapsing("Windows settings saved with this profile", |ui| {
                        let w = &mut profile.windows_power;
                        ui.horizontal_wrapped(|ui| {
                            ui.add_enabled_ui(c.windows_power_plan, |ui| {
                                let selected = w
                                    .power_plan_guid
                                    .as_deref()
                                    .map(|id| {
                                        s.power
                                            .available_plans
                                            .iter()
                                            .find(|p| p.guid == id)
                                            .map(|p| p.name.as_str())
                                            .unwrap_or(id)
                                    })
                                    .unwrap_or("Keep current plan")
                                    .to_owned();
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 5.0;
                                    ComboBox::from_id_salt("profile plan")
                                        .selected_text(selected)
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut w.power_plan_guid,
                                                None,
                                                "Keep current plan",
                                            );
                                            for p in &s.power.available_plans {
                                                ui.selectable_value(
                                                    &mut w.power_plan_guid,
                                                    Some(p.guid.clone()),
                                                    &p.name,
                                                );
                                            }
                                        });
                                    info_tip(
                                        ui,
                                        "Optional Windows Power Plan activated automatically whenever this profile is applied.",
                                    );
                                });
                            });
                            ui.add_enabled_ui(c.windows_power_mode, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 5.0;
                                    ComboBox::from_id_salt("profile mode")
                                        .selected_text(
                                            w.power_mode
                                                .map(|m| m.display_name())
                                                .unwrap_or("Keep current mode"),
                                        )
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut w.power_mode,
                                                None,
                                                "Keep current mode",
                                            );
                                            for mode in MODES {
                                                ui.selectable_value(
                                                    &mut w.power_mode,
                                                    Some(mode),
                                                    mode.display_name(),
                                                );
                                            }
                                        });
                                    info_tip(
                                        ui,
                                        "Optional Windows Power Mode overlay applied with this profile (works on Balanced and Balanced-based plans such as Laptop).",
                                    );
                                });
                            });
                        });
                        label_with_tip(
                            ui,
                            "Plugged in (AC)",
                            "When all battery settings are left unchanged, these settings apply to the current power source.",
                        );
                        windows_fields(ui, w, c);
                        ui.strong("Battery (DC)");
                        ui.add_enabled_ui(c.windows_power_plan, |ui| {
                            windows_limits(
                                ui,
                                &mut w.dc_max_freq_mhz,
                                &mut w.dc_min_parked_cores_pct,
                            );
                        });
                    });
                }
                if !valid_power_hierarchy(&profile.tuning) {
                    ui.colored_label(
                        colors(ui).warning,
                        "Power limits must satisfy Sustained <= Medium burst <= Short burst (STAPM <= Slow PPT <= Fast PPT).",
                    );
                }
                if editing || original != profile {
                    ui.horizontal_wrapped(|ui| {
                        if !profile.is_builtin
                            && ui
                                .add_enabled_ui(
                                    !profile.name.trim().is_empty()
                                        && valid_power_hierarchy(&profile.tuning)
                                        && valid_windows_config(&profile.windows_power),
                                    |ui| primary(ui, "Save profile"),
                                )
                                .inner
                        {
                            self.queue(IpcRequest::UpsertProfile {
                                profile: profile.clone(),
                            });
                        }
                        if ui
                            .add_enabled(
                                active
                                    && can_apply(&profile.tuning, s)
                                    && valid_windows_config(&profile.windows_power),
                                egui::Button::new("Apply once"),
                            )
                            .clicked()
                        {
                            self.queue(IpcRequest::ApplyAdHocTuning {
                                tuning: profile.tuning.clone(),
                                windows_power: profile.windows_power.clone(),
                            });
                        }
                        cancel = ui.button("Cancel edits").clicked();
                    });
                    if profile.is_builtin {
                        ui.weak(
                            "Temporary adjustments only. Duplicate the preset to save changes.",
                        );
                    }
                }
            });
            if !cancel && (editing || original != profile) {
                self.profile = Some(profile);
            }
        }
        overview::readback(ui, s);
        self.windows_power(ui, s);
    }

    fn windows_power(&mut self, ui: &mut Ui, s: &CoreStatusSnapshot) {
        let p = &s.power;
        let c = &s.capabilities;
        panel(ui, "Windows power management", |ui| {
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
            for (i, (label, current)) in [
                (
                    "AC   /   Plugged in",
                    WindowsPowerConfig {
                        boost_mode: p.ac_boost_mode,
                        min_processor_state: p.ac_min_state,
                        max_processor_state: p.ac_max_state,
                        max_freq_mhz: p.ac_max_freq_mhz,
                        min_parked_cores_pct: p.ac_min_parked_cores_pct,
                        ..Default::default()
                    },
                ),
                (
                    "DC   /   Battery",
                    WindowsPowerConfig {
                        boost_mode: p.dc_boost_mode,
                        min_processor_state: p.dc_min_state,
                        max_processor_state: p.dc_max_state,
                        max_freq_mhz: p.dc_max_freq_mhz,
                        min_parked_cores_pct: p.dc_min_parked_cores_pct,
                        ..Default::default()
                    },
                ),
            ]
            .into_iter()
            .enumerate()
            {
                ui.separator();
                ui.strong(format!("{label}    •    CPU boost & speed limits"));
                let mut draft = self.processor[i].clone().unwrap_or_else(|| current.clone());
                ui.push_id(label, |ui| {
                    ui.add_enabled_ui(c.cpu_boost_mode || c.windows_power_plan, |ui| {
                        windows_fields(ui, &mut draft, c)
                    });
                    let changed = draft != current;
                    let valid = valid_windows_config(&draft)
                        && (draft.boost_mode.is_some()
                            || draft.min_processor_state.is_some()
                            || draft.max_processor_state.is_some()
                            || draft.max_freq_mhz.is_some()
                            || draft.min_parked_cores_pct.is_some());
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                changed && valid,
                                egui::Button::new(if i == 0 { "Apply AC" } else { "Apply DC" }),
                            )
                            .clicked()
                        {
                            self.queue(IpcRequest::SetProcessorPowerSettings {
                                ac: i == 0,
                                boost_mode: draft.boost_mode,
                                min_state: draft.min_processor_state,
                                max_state: draft.max_processor_state,
                                max_freq_mhz: draft.max_freq_mhz,
                                min_parked_cores_pct: draft.min_parked_cores_pct,
                            });
                        }
                        if ui
                            .add_enabled(changed, egui::Button::new("Reset"))
                            .clicked()
                        {
                            draft = current.clone();
                        }
                    });
                });
                self.processor[i] = (draft != current).then_some(draft);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_windows_processor_limits_for_each_power_source() {
        let mut config = WindowsPowerConfig {
            max_freq_mhz: Some(0),
            dc_max_freq_mhz: Some(MAX_CPU_MAX_FREQ_MHZ),
            min_parked_cores_pct: Some(MIN_CORE_PARKING_PCT),
            dc_min_parked_cores_pct: Some(MAX_CORE_PARKING_PCT),
            ..Default::default()
        };
        assert!(valid_windows_config(&config));
        config.max_freq_mhz = Some(MIN_CPU_MAX_FREQ_MHZ - 1);
        assert!(!valid_windows_config(&config));
        config.max_freq_mhz = Some(MIN_CPU_MAX_FREQ_MHZ);
        config.dc_max_freq_mhz = Some(MAX_CPU_MAX_FREQ_MHZ + 1);
        assert!(!valid_windows_config(&config));
        config.dc_max_freq_mhz = None;
        config.dc_min_parked_cores_pct = Some(MAX_CORE_PARKING_PCT + 1);
        assert!(!valid_windows_config(&config));
    }
}
