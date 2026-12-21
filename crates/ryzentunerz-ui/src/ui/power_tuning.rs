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

fn hint_supported(hint: CpuPowerHint, caps: &Capabilities) -> bool {
    match hint {
        CpuPowerHint::PowerSaving => caps.power_saving_hint,
        CpuPowerHint::MaxPerformance => caps.max_performance_hint,
    }
}

fn supported_settings(t: &TuningParams, s: &CoreStatusSnapshot) -> bool {
    let c = &s.capabilities;
    [
        (t.stapm_limit_mw.is_some(), c.stapm_limit),
        (t.slow_limit_mw.is_some(), c.slow_limit),
        (t.fast_limit_mw.is_some(), c.fast_limit),
        (t.tctl_temp_c.is_some(), c.tctl_temp),
        (t.stapm_time_s.is_some(), c.stapm_time),
        (t.slow_time_s.is_some(), c.slow_time),
        (t.igpu_clock_mhz.is_some(), c.igpu_clock),
        (t.co_all_core.is_some(), c.curve_optimizer_all_core),
        (
            t.vrm_current_ma.is_some()
                || t.vrmmax_current_ma.is_some()
                || t.vrmsoc_current_ma.is_some()
                || t.vrmsocmax_current_ma.is_some(),
            c.vrm_current_limits,
        ),
        (
            t.apu_skin_temp_c.is_some(),
            c.skin_temp_limits && s.hardware.family != RyzenFamily::StrixPoint,
        ),
        (t.dgpu_skin_temp_c.is_some(), c.skin_temp_limits),
        (
            t.min_gfxclk_mhz.is_some() || t.max_gfxclk_mhz.is_some(),
            c.igpu_clock_range,
        ),
        (
            t.min_fclk_mhz.is_some() || t.max_fclk_mhz.is_some(),
            c.fclk_clock_range,
        ),
    ]
    .into_iter()
    .all(|(requested, supported)| !requested || supported)
        && t.cpu_boost_hint.is_none_or(|hint| hint_supported(hint, c))
}

fn has_required_consent(t: &TuningParams, consent: &UserConsent) -> bool {
    (consent.igpu_clock_accepted
        || [
            t.igpu_clock_mhz,
            t.min_gfxclk_mhz,
            t.max_gfxclk_mhz,
            t.min_fclk_mhz,
            t.max_fclk_mhz,
        ]
        .iter()
        .all(Option::is_none))
        && (t.co_all_core.is_none() || consent.curve_optimizer_accepted)
}

fn can_apply(t: &TuningParams, s: &CoreStatusSnapshot) -> bool {
    valid_power_hierarchy(t)
        && supported_settings(t, s)
        && has_required_consent(t, &s.config.consent)
}

fn cpu_power_hint(ui: &mut Ui, value: &mut Option<CpuPowerHint>, c: &Capabilities, active: bool) {
    ui.label("CPU power hint");
    ui.add_enabled_ui(
        active && (c.power_saving_hint || c.max_performance_hint || value.is_some()),
        |ui| {
            ComboBox::from_id_salt("cpu_power_hint")
                .width(112.0)
                .selected_text(value.map(CpuPowerHint::display_name).unwrap_or("Unchanged"))
                .show_ui(ui, |ui| {
                    ui.selectable_value(value, None, "Unchanged");
                    for hint in [CpuPowerHint::PowerSaving, CpuPowerHint::MaxPerformance] {
                        ui.add_enabled_ui(hint_supported(hint, c), |ui| {
                            ui.selectable_value(value, Some(hint), hint.display_name());
                        });
                    }
                });
        },
    );
    ui.end_row();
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
        let selected_before = self.selected.clone();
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
                        if p.id == s.active_profile_id {
                            status(ui, "Active base profile", colors(ui).accent);
                        } else {
                            status(ui, "Draft selection", colors(ui).muted);
                        }
                        if ui.button("Review & Apply").clicked() {
                            self.profile_review_id = Some(p.id.clone());
                        }
                        ui.weak(&p.description);
                    });
                }
            });
            if profiles.iter().all(|p| p.is_builtin) {
                ui.weak("No custom profiles. Create a profile or duplicate a preset.");
            }
        });

        if self.selected != selected_before {
            self.apply_once_review = None;
        }
        if self.selected != selected_before || self.profile.is_some() {
            self.profile_review_id = None;
        }
        if let Some(review_id) = self.profile_review_id.clone() {
            if let Some(p) = profiles.iter().find(|p| p.id == review_id) {
                panel(ui, "Review profile apply", |ui| {
                    ui.heading(&p.name);
                    if !p.description.trim().is_empty() {
                        ui.label(&p.description);
                    }
                    if s.active_app_override.is_some() {
                        ui.colored_label(
                            colors(ui).warning,
                            "Applying this base profile will end the active Game Profiles override.",
                        );
                    }
                    section_header(ui, "Tuning requests");
                    let tuning_requests = super::tuning_request_summary(&p.tuning);
                    if tuning_requests.is_empty() {
                        ui.weak("No processor tuning values are requested by this profile.");
                    } else {
                        for request in tuning_requests {
                            ui.label(request);
                        }
                    }
                    section_header(ui, "Windows power requests");
                    let windows_requests = super::windows_power_request_summary(&p.windows_power);
                    if windows_requests.is_empty() {
                        ui.weak("No Windows power changes are requested by this profile.");
                    } else {
                        for request in windows_requests {
                            ui.label(request);
                        }
                    }
                    section_header(ui, "Recovery");
                    if let Some(snapshot) = &s.config.oem_snapshot {
                        ui.label(if snapshot.verified {
                            "Restore OEM settings is available from Overview; its saved baseline is verified."
                        } else {
                            "Restore OEM settings is available from Overview; its saved baseline is not verified."
                        });
                    } else if p.id != s.active_profile_id {
                        ui.label(format!(
                            "No OEM baseline is saved. Reapply {} from this library to restore the current base profile.",
                            profile_name(s, &s.active_profile_id)
                        ));
                    } else {
                        ui.label(
                            "No OEM baseline is saved. Choose another saved profile here to change the requested settings.",
                        );
                    }
                    let hierarchy_valid = valid_power_hierarchy(&p.tuning);
                    let settings_supported = supported_settings(&p.tuning, s);
                    let consent_granted = has_required_consent(&p.tuning, &s.config.consent);
                    let windows_valid = valid_windows_config(&p.windows_power);
                    if !hierarchy_valid {
                        ui.colored_label(
                            colors(ui).warning,
                            "Blocked: sustained, medium-burst, and short-burst limits are out of order.",
                        );
                    }
                    if !settings_supported {
                        ui.colored_label(
                            colors(ui).warning,
                            "Blocked: this hardware or backend does not support every requested setting.",
                        );
                    }
                    if !consent_granted {
                        ui.colored_label(
                            colors(ui).warning,
                            "Blocked: grant consent for the requested clock or undervolt settings first.",
                        );
                    }
                    if !windows_valid {
                        ui.colored_label(
                            colors(ui).warning,
                            "Blocked: the requested Windows power limits are invalid.",
                        );
                    }
                    ui.horizontal_wrapped(|ui| {
                        let apply = ui
                            .add_enabled_ui(
                                hierarchy_valid
                                    && settings_supported
                                    && consent_granted
                                    && windows_valid,
                                |ui| primary(ui, &format!("Apply {}", p.name)),
                            )
                            .inner;
                        if apply {
                            self.queue(IpcRequest::ApplyProfile {
                                profile_id: p.id.clone(),
                            });
                            self.profile_review_id = None;
                        }
                        if ui.button("Discard review").clicked() {
                            self.profile_review_id = None;
                        }
                    });
                });
            } else {
                self.profile_review_id = None;
            }
        }

        let editing = self.profile.is_some();
        if let Some(mut profile) = self
            .profile
            .take()
            .or_else(|| profiles.iter().find(|p| p.id == self.selected).cloned())
        {
            let original = profile.clone();
            let draft_changed = profiles
                .iter()
                .find(|saved| saved.id == profile.id)
                .is_none_or(|saved| saved != &profile);
            let mut cancel = false;
            panel(ui, "Power & thermal limits", |ui| {
                if draft_changed {
                    status(ui, "Draft not saved", colors(ui).warning);
                    ui.weak(
                        "Save profile stores this draft in the library. Review Apply once sends it temporarily; Discard draft drops the unsaved edits.",
                    );
                } else if editing {
                    status(ui, "Editing saved profile", colors(ui).muted);
                }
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
                section_header(ui, "Standard power and thermal limits");
                let live = s.telemetry.as_ref();
                let oem = s.config.oem_snapshot.as_ref().map(|o| &o.tuning);
                ui.weak(
                    "Live telemetry is separate from requested settings. Latest status belongs to the most recent apply report and may come from another profile.",
                );
                compact_table(
                    ui,
                    "limits",
                    &[
                        "Limit",
                        "Live telemetry",
                        "OEM baseline",
                        "Requested",
                        "Latest status",
                    ],
                    |ui| {
                        slider_control(
                            ui,
                            SliderControl {
                                label: "STAPM",
                                help: "Long-term APU power ceiling.",
                                unit: "mW",
                                actual: live
                                    .and_then(|t| t.stapm_limit_w)
                                    .map(|v| f64::from(v) * 1000.0),
                                baseline: oem.and_then(|t| t.stapm_limit_mw).map(f64::from),
                                slot: &mut t.stapm_limit_mw,
                                range: MIN_POWER_LIMIT_MW..=max,
                                initial: 15000,
                                available: active,
                                supported: c.stapm_limit,
                                apply_status: s
                                    .requested_vs_actual
                                    .as_ref()
                                    .and_then(|r| {
                                        r.entries.iter().find(|e| e.name == "stapm_limit_mw")
                                    })
                                    .map(|e| e.status),
                            },
                        );
                        slider_control(
                            ui,
                            SliderControl {
                                label: "Slow PPT",
                                help: "Medium-duration package power ceiling.",
                                unit: "mW",
                                actual: live
                                    .and_then(|t| t.slow_limit_w)
                                    .map(|v| f64::from(v) * 1000.0),
                                baseline: oem.and_then(|t| t.slow_limit_mw).map(f64::from),
                                slot: &mut t.slow_limit_mw,
                                range: MIN_POWER_LIMIT_MW..=ppt,
                                initial: 20000,
                                available: active,
                                supported: c.slow_limit,
                                apply_status: s
                                    .requested_vs_actual
                                    .as_ref()
                                    .and_then(|r| {
                                        r.entries.iter().find(|e| e.name == "slow_limit_mw")
                                    })
                                    .map(|e| e.status),
                            },
                        );
                        slider_control(
                            ui,
                            SliderControl {
                                label: "Fast PPT",
                                help: "Short-duration package power ceiling.",
                                unit: "mW",
                                actual: live
                                    .and_then(|t| t.fast_limit_w)
                                    .map(|v| f64::from(v) * 1000.0),
                                baseline: oem.and_then(|t| t.fast_limit_mw).map(f64::from),
                                slot: &mut t.fast_limit_mw,
                                range: MIN_POWER_LIMIT_MW..=ppt,
                                initial: 25000,
                                available: active,
                                supported: c.fast_limit,
                                apply_status: s
                                    .requested_vs_actual
                                    .as_ref()
                                    .and_then(|r| {
                                        r.entries.iter().find(|e| e.name == "fast_limit_mw")
                                    })
                                    .map(|e| e.status),
                            },
                        );
                        slider_control(
                            ui,
                            SliderControl {
                                label: "Tctl",
                                help: "CPU thermal ceiling.",
                                unit: "°C",
                                actual: None,
                                baseline: oem.and_then(|t| t.tctl_temp_c).map(f64::from),
                                slot: &mut t.tctl_temp_c,
                                range: MIN_TCTL_TEMP_C..=family.max_safe_tctl_temp_c(),
                                initial: 80,
                                available: active,
                                supported: c.tctl_temp,
                                apply_status: s
                                    .requested_vs_actual
                                    .as_ref()
                                    .and_then(|r| {
                                        r.entries.iter().find(|e| e.name == "tctl_temp_c")
                                    })
                                    .map(|e| e.status),
                            },
                        );
                        slider_control(
                            ui,
                            SliderControl {
                                label: "STAPM time",
                                help: "Sustained thermal averaging window.",
                                unit: "s",
                                actual: None,
                                baseline: oem.and_then(|t| t.stapm_time_s).map(f64::from),
                                slot: &mut t.stapm_time_s,
                                range: MIN_TIME_CONSTANT_S..=MAX_TIME_CONSTANT_S,
                                initial: 100,
                                available: active,
                                supported: c.stapm_time,
                                apply_status: s
                                    .requested_vs_actual
                                    .as_ref()
                                    .and_then(|r| {
                                        r.entries.iter().find(|e| e.name == "stapm_time_s")
                                    })
                                    .map(|e| e.status),
                            },
                        );
                        slider_control(
                            ui,
                            SliderControl {
                                label: "Slow PPT time",
                                help: "Medium-duration burst window.",
                                unit: "s",
                                actual: None,
                                baseline: oem.and_then(|t| t.slow_time_s).map(f64::from),
                                slot: &mut t.slow_time_s,
                                range: MIN_TIME_CONSTANT_S..=MAX_TIME_CONSTANT_S,
                                initial: 10,
                                available: active,
                                supported: c.slow_time,
                                apply_status: s
                                    .requested_vs_actual
                                    .as_ref()
                                    .and_then(|r| {
                                        r.entries.iter().find(|e| e.name == "slow_time_s")
                                    })
                                    .map(|e| e.status),
                            },
                        );
                    },
                );
                section_header(ui, "CPU power hint");
                egui::Grid::new("smu_hint").show(ui, |ui| {
                    cpu_power_hint(ui, &mut t.cpu_boost_hint, c, active)
                });
                ui.collapsing("Expert controls (advanced)", |ui| {
                    ui.colored_label(colors(ui).warning, "Current, clock and voltage changes can cause instability. Review the control limits and any required consent before applying.");
                    section_header(ui, "Clock, current and thermal limits");
                    egui::Grid::new("expert_limits").spacing([12.0, 4.0]).show(ui, |ui| {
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
                        parameter(
                            ui,
                            "TDC VDD (mA)",
                            "Sustained current limit for the CPU rail.",
                            &mut t.vrm_current_ma,
                            MIN_VRM_CURRENT_MA..=MAX_VRM_CURRENT_MA,
                            30000,
                            active && c.vrm_current_limits,
                        );
                        parameter(
                            ui,
                            "EDC VDD (mA)",
                            "Peak current limit for the CPU rail.",
                            &mut t.vrmmax_current_ma,
                            MIN_VRM_CURRENT_MA..=MAX_VRM_CURRENT_MA,
                            50000,
                            active && c.vrm_current_limits,
                        );
                        parameter(
                            ui,
                            "TDC SoC (mA)",
                            "Sustained current limit for the SoC rail.",
                            &mut t.vrmsoc_current_ma,
                            MIN_VRM_CURRENT_MA..=MAX_VRM_CURRENT_MA,
                            15000,
                            active && c.vrm_current_limits,
                        );
                        parameter(
                            ui,
                            "EDC SoC (mA)",
                            "Peak current limit for the SoC rail.",
                            &mut t.vrmsocmax_current_ma,
                            MIN_VRM_CURRENT_MA..=MAX_VRM_CURRENT_MA,
                            20000,
                            active && c.vrm_current_limits,
                        );
                        parameter(
                            ui,
                            "APU skin temp (°C)",
                            "APU skin temperature limit (STT). Firmware may reject it.",
                            &mut t.apu_skin_temp_c,
                            MIN_SKIN_TEMP_C..=MAX_SKIN_TEMP_C,
                            45,
                            active && c.skin_temp_limits && family != RyzenFamily::StrixPoint,
                        );
                        parameter(
                            ui,
                            "dGPU skin temp (°C)",
                            "Discrete GPU skin temperature limit (STT). Firmware may reject it.",
                            &mut t.dgpu_skin_temp_c,
                            MIN_SKIN_TEMP_C..=MAX_SKIN_TEMP_C,
                            45,
                            active && c.skin_temp_limits,
                        );
                        parameter(
                            ui,
                            "Min iGPU clock (MHz)",
                            "Forced minimum integrated graphics clock. Firmware readback is unavailable.",
                            &mut t.min_gfxclk_mhz,
                            MIN_GFXCLK_MHZ..=MAX_GFXCLK_MHZ,
                            400,
                            active && c.igpu_clock_range && consent.igpu_clock_accepted,
                        );
                        parameter(
                            ui,
                            "Max iGPU clock (MHz)",
                            "Forced maximum integrated graphics clock. Firmware readback is unavailable.",
                            &mut t.max_gfxclk_mhz,
                            MIN_GFXCLK_MHZ..=MAX_GFXCLK_MHZ,
                            1500,
                            active && c.igpu_clock_range && consent.igpu_clock_accepted,
                        );
                        parameter(
                            ui,
                            "Min FCLK (MHz)",
                            "Forced minimum Infinity Fabric clock. Firmware readback is unavailable.",
                            &mut t.min_fclk_mhz,
                            MIN_FCLK_MHZ..=MAX_FCLK_MHZ,
                            400,
                            active && c.fclk_clock_range && consent.igpu_clock_accepted,
                        );
                        parameter(
                            ui,
                            "Max FCLK (MHz)",
                            "Forced maximum Infinity Fabric clock. Firmware readback is unavailable.",
                            &mut t.max_fclk_mhz,
                            MIN_FCLK_MHZ..=MAX_FCLK_MHZ,
                            1200,
                            active && c.fclk_clock_range && consent.igpu_clock_accepted,
                        );
                    });
                    ui.horizontal_wrapped(|ui| {
                    if active
                        && (c.igpu_clock || c.igpu_clock_range || c.fclk_clock_range)
                        && !consent.igpu_clock_accepted
                        && ui.button("Enable iGPU/FCLK clock forcing...").clicked()
                    {
                        self.confirmation = Some((
                            "Allow iGPU and FCLK clock forcing?",
                            concat!(
                                "This covers fixed iGPU clocks and iGPU/FCLK ranges. ",
                                "Forcing clocks may cause overheating, ",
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
                if !active {
                    ui.colored_label(
                        colors(ui).warning,
                        "Processor tuning is unavailable with the current backend.",
                    );
                }
                if !valid_windows_config(&profile.windows_power) {
                    ui.colored_label(
                        colors(ui).warning,
                        "Windows AC/DC limits are invalid. Check minimum and maximum processor states, frequency caps, and core parking values.",
                    );
                }
                if !supported_settings(&profile.tuning, s) {
                    ui.colored_label(
                        colors(ui).warning,
                        "This profile requests settings unavailable on this hardware or backend.",
                    );
                }
                if !has_required_consent(&profile.tuning, consent) {
                    ui.colored_label(
                        colors(ui).warning,
                        "Grant consent before applying the requested clock or undervolt settings.",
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
                            self.apply_once_review = None;
                        }
                        if ui.button("Review Apply once").clicked() {
                            self.apply_once_review = Some(profile.clone());
                        }
                        cancel = ui.button("Discard draft").clicked();
                        if cancel {
                            self.apply_once_review = None;
                        }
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
        if let Some(review) = self.apply_once_review.clone() {
            panel(ui, "Review Apply once", |ui| {
                ui.strong(format!("{} / one-time request", review.name));
                let draft_matches = self.profile.as_ref().is_some_and(|draft| draft == &review);
                if !draft_matches {
                    ui.colored_label(
                        colors(ui).warning,
                        "The draft changed after this review. Discard this review and review the current draft again.",
                    );
                }
                section_header(ui, "Tuning requests");
                let tuning_requests = super::tuning_request_summary(&review.tuning);
                let has_tuning_requests = !tuning_requests.is_empty();
                if !has_tuning_requests {
                    ui.weak("No processor tuning values are requested by this draft.");
                } else {
                    for request in tuning_requests {
                        ui.label(request);
                    }
                }
                section_header(ui, "Windows power requests");
                let windows_requests = super::windows_power_request_summary(&review.windows_power);
                let has_windows_requests = !windows_requests.is_empty();
                if !has_windows_requests {
                    ui.weak("No Windows power changes are requested by this draft.");
                } else {
                    for request in windows_requests {
                        ui.label(request);
                    }
                }
                let has_requests = has_tuning_requests || has_windows_requests;
                if !has_requests {
                    ui.colored_label(
                        colors(ui).warning,
                        "Blocked: this draft requests no tuning or Windows power changes.",
                    );
                }
                section_header(ui, "Recovery");
                if let Some(snapshot) = &s.config.oem_snapshot {
                    ui.label(if snapshot.verified {
                        "Restore OEM settings is available from Overview using the verified saved baseline."
                    } else {
                        "Restore OEM settings is available from Overview using the saved, unverified baseline."
                    });
                } else {
                    ui.label(format!(
                        "No OEM baseline is saved. Reapply {} from the profile library to restore its requests.",
                        profile_name(s, &s.active_profile_id)
                    ));
                }
                let hierarchy_valid = valid_power_hierarchy(&review.tuning);
                let settings_supported = supported_settings(&review.tuning, s);
                let consent_granted = has_required_consent(&review.tuning, &s.config.consent);
                let windows_valid = valid_windows_config(&review.windows_power);
                let backend_available =
                    s.backend.available && s.backend.kind != BackendKind::PowerOnly;
                if !backend_available {
                    ui.colored_label(
                        colors(ui).warning,
                        "Blocked: processor tuning is unavailable with the current backend.",
                    );
                }
                if !hierarchy_valid {
                    ui.colored_label(
                        colors(ui).warning,
                        "Blocked: sustained, medium-burst, and short-burst limits are out of order.",
                    );
                }
                if !settings_supported {
                    ui.colored_label(
                        colors(ui).warning,
                        "Blocked: this hardware or backend does not support every requested setting.",
                    );
                }
                if !consent_granted {
                    ui.colored_label(
                        colors(ui).warning,
                        "Blocked: grant consent for the requested clock or undervolt settings first.",
                    );
                }
                if !windows_valid {
                    ui.colored_label(
                        colors(ui).warning,
                        "Blocked: the requested Windows power limits are invalid.",
                    );
                }
                ui.horizontal_wrapped(|ui| {
                    let apply = ui
                        .add_enabled_ui(
                            draft_matches
                                && has_requests
                                && backend_available
                                && can_apply(&review.tuning, s)
                                && windows_valid,
                            |ui| primary(ui, "Apply once"),
                        )
                        .inner;
                    if apply {
                        self.queue(IpcRequest::ApplyAdHocTuning {
                            tuning: review.tuning.clone(),
                            windows_power: review.windows_power.clone(),
                        });
                        self.apply_once_review = None;
                    }
                    if ui.button("Discard review").clicked() {
                        self.apply_once_review = None;
                    }
                });
            });
        }
        overview::readback(ui, s);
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

    #[test]
    fn new_clock_fields_require_consent_and_their_own_capability() {
        let mut s = CoreStatusSnapshot::default();
        for t in [
            TuningParams {
                min_gfxclk_mhz: Some(400),
                ..Default::default()
            },
            TuningParams {
                max_gfxclk_mhz: Some(1200),
                ..Default::default()
            },
            TuningParams {
                min_fclk_mhz: Some(500),
                ..Default::default()
            },
            TuningParams {
                max_fclk_mhz: Some(1000),
                ..Default::default()
            },
        ] {
            s.capabilities.igpu_clock_range = true;
            s.capabilities.fclk_clock_range = true;
            s.config.consent.igpu_clock_accepted = false;
            assert!(!can_apply(&t, &s));
            s.config.consent.igpu_clock_accepted = true;
            assert!(can_apply(&t, &s));
            s.capabilities.igpu_clock_range =
                t.min_gfxclk_mhz.is_none() && t.max_gfxclk_mhz.is_none();
            s.capabilities.fclk_clock_range = t.min_fclk_mhz.is_none() && t.max_fclk_mhz.is_none();
            assert!(!can_apply(&t, &s));
        }
    }

    #[test]
    fn blocks_unsupported_vrm_skin_and_power_hint_requests() {
        let mut s = CoreStatusSnapshot::default();
        let mut t = TuningParams {
            vrmsocmax_current_ma: Some(20_000),
            apu_skin_temp_c: Some(46),
            cpu_boost_hint: Some(CpuPowerHint::MaxPerformance),
            ..Default::default()
        };
        assert!(!can_apply(&t, &s));
        s.capabilities.vrm_current_limits = true;
        s.capabilities.skin_temp_limits = true;
        s.capabilities.power_saving_hint = true;
        assert!(!can_apply(&t, &s));
        t.cpu_boost_hint = Some(CpuPowerHint::PowerSaving);
        assert!(can_apply(&t, &s));
        s.hardware.family = RyzenFamily::StrixPoint;
        assert!(!can_apply(&t, &s));
        t.apu_skin_temp_c = None;
        t.dgpu_skin_temp_c = Some(50);
        assert!(can_apply(&t, &s));
        s.capabilities.skin_temp_limits = false;
        assert!(!can_apply(&t, &s));
        s.capabilities.skin_temp_limits = true;
        s.capabilities.vrm_current_limits = false;
        assert!(!can_apply(&t, &s));
    }

    #[test]
    fn populated_hardware_controls_fit_minimum_window_width() {
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        let mut s = CoreStatusSnapshot::default();
        s.backend.available = true;
        s.backend.kind = BackendKind::Mock;
        s.hardware.family = RyzenFamily::Raven;
        s.capabilities = Capabilities {
            vrm_current_limits: true,
            igpu_clock_range: true,
            fclk_clock_range: true,
            power_saving_hint: true,
            max_performance_hint: true,
            ..Default::default()
        };
        s.config.consent.igpu_clock_accepted = true;
        let mut screen = Workspace {
            page: Page::Tuning,
            profile: Some(Profile {
                name: "Tuning test".into(),
                tuning: TuningParams {
                    vrm_current_ma: Some(MAX_VRM_CURRENT_MA),
                    vrmmax_current_ma: Some(MAX_VRM_CURRENT_MA),
                    vrmsoc_current_ma: Some(MAX_VRM_CURRENT_MA),
                    vrmsocmax_current_ma: Some(MAX_VRM_CURRENT_MA),
                    min_gfxclk_mhz: Some(MIN_GFXCLK_MHZ),
                    max_gfxclk_mhz: Some(MAX_GFXCLK_MHZ),
                    min_fclk_mhz: Some(MIN_FCLK_MHZ),
                    max_fclk_mhz: Some(MAX_FCLK_MHZ),
                    cpu_boost_hint: Some(CpuPowerHint::MaxPerformance),
                    ..Default::default()
                },
                ..Default::default()
            }),
            ..Default::default()
        };
        for pass in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(920.0, 1100.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| screen.content(ui, &s));
            output.textures_delta.clear();
            if pass == 2 {
                for shape in output.shapes {
                    if let egui::Shape::Text(t) = shape.shape {
                        assert!(t.pos.x + t.galley.size().x <= 920.0, "{}", t.galley.text());
                    }
                }
            }
            assert!(screen.request.is_none());
        }
    }
}
