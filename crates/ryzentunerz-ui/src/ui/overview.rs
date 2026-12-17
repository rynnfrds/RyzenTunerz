use super::*;

impl Workspace {
    pub(super) fn overview(&mut self, ui: &mut Ui, s: &CoreStatusSnapshot) {
        panel(ui, "Live readings", |ui| {
            let t = s.telemetry.as_ref();
            let gpu = s.adlx.gpu.as_ref();
            let clock = t.and_then(|v| v.igpu_clk_mhz);
            let temp = t.and_then(|v| v.igpu_temp_c.or(v.dgpu_temp_c));
            let adlx_clock = gpu.and_then(|v| v.clock_mhz);
            let adlx_temp = gpu.and_then(|v| v.temp_c);
            let metrics = [
                (
                    "CPU temp",
                    "Tctl Temperature: Primary AMD CPU die control temperature used for thermal throttling (°C).",
                    t.and_then(|v| v.tctl_temp_c),
                    "°C",
                ),
                (
                    "Total power",
                    "Package Power (Socket / PPT Fast): Live electrical power drawn by CPU and integrated graphics (W). Uses Socket Power when exposed, falling back to PPT Fast/Slow.",
                    t.and_then(|v| v.socket_power_w.or(v.fast_value_w).or(v.slow_value_w)),
                    "W",
                ),
                (
                    "GPU usage",
                    "GPU utilization from the available graphics telemetry source.",
                    t.and_then(|v| v.igpu_util_percent.or(v.dgpu_util_percent)),
                    "%",
                ),
                (
                    "Avg CPU speed",
                    "Core Average Clock: Mean operating clock speed across CPU cores (MHz), from the PM table or Windows Processor Performance counters.",
                    t.and_then(|v| v.core_avg_clk_mhz),
                    "MHz",
                ),
                (
                    "Peak CPU speed",
                    "Core Peak Clock: Highest clock frequency currently reached across CPU cores (MHz), from the PM table or Windows Processor Performance counters.",
                    t.and_then(|v| v.core_max_clk_mhz),
                    "MHz",
                ),
                (
                    "Graphics speed",
                    if clock.is_none() && adlx_clock.is_some() {
                        "Current GPU clock (MHz). Source: AMD ADLX."
                    } else {
                        "Current integrated GPU clock (MHz)."
                    },
                    clock.or(adlx_clock),
                    "MHz",
                ),
                (
                    "Graphics temp",
                    if temp.is_none() && adlx_temp.is_some() {
                        "Current GPU temperature (°C). Source: AMD ADLX."
                    } else {
                        "Current GPU temperature (°C)."
                    },
                    temp.or(adlx_temp),
                    "°C",
                ),
                (
                    "CPU usage",
                    "CPU Utilization: System-wide processor busy percentage measured via Windows GetSystemTimes (%).",
                    t.map(|v| v.cpu_util_percent),
                    "%",
                ),
            ];
            for row in metrics.chunks(4) {
                ui.columns(4, |cols| {
                    for (col, (name, help, value, unit)) in cols.iter_mut().zip(row) {
                        metric_tile(col, name, help, *value, unit);
                    }
                });
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.strong("Quick profile actions");
            self.quick_profile(ui, s);
            if ui
                .add_enabled(!s.active_profile_id.is_empty(), egui::Button::new("Apply"))
                .clicked()
            {
                self.queue(IpcRequest::ApplyProfile {
                    profile_id: s.active_profile_id.clone(),
                });
            }
            if ui
                .add_enabled(
                    s.config.oem_snapshot.is_some(),
                    egui::Button::new("Restore OEM Settings"),
                )
                .clicked()
            {
                self.confirmation = Some((
                    "Restore OEM settings",
                    "Replace the current limits with the saved OEM baseline?",
                    IpcRequest::RestoreOemSettings,
                ));
            }
            if ui.link("Hardware Info").clicked() {
                self.page = Page::Hardware;
            }
        });
        identity(ui, s);
        panel(ui, "Adaptive performance", |ui| {
            ui.label(format!(
                "{:?} / {:?}",
                s.config.adaptive.strategy, s.adaptive_state.workload
            ));
            if let Some(finding) = &s.diagnostics.primary {
                ui.strong(&finding.summary);
            } else {
                ui.weak("No primary bottleneck reported.");
            }
        });
        if !self.history.is_empty() {
            super::monitoring::trends(ui, &self.history, 60, 2);
        }
        readback(ui, s);
    }
}

fn identity(ui: &mut Ui, s: &CoreStatusSnapshot) {
    let h = &s.hardware;
    let p = &s.power;
    ui.columns(2, |cols| {
        panel(&mut cols[0], "Hardware", |ui| {
            if h.brand_name.is_empty() || h.brand_name == "Unknown Processor" {
                ui.weak("CPU unavailable");
            } else {
                ui.strong(&h.brand_name);
                ui.weak(h.family.display_name());
                ui.monospace(format!(
                    "{} cores  /  {} threads",
                    h.physical_cores, h.logical_cores
                ));
            }
            ui.separator();
            if h.gpus.is_empty() {
                ui.weak("GPU unavailable");
            }
            for gpu in &h.gpus {
                ui.label(&gpu.name);
                let kind = if gpu.vendor == GpuVendor::Virtual {
                    "Virtual GPU"
                } else if gpu.is_discrete {
                    "Discrete GPU"
                } else {
                    "Integrated GPU"
                };
                ui.weak(kind);
            }
        });
        panel(&mut cols[1], "Profiles & power", |ui| {
            egui::Grid::new("overview power")
                .spacing([16.0, 8.0])
                .show(ui, |ui| {
                    field_with_tip(
                        ui,
                        "Selected profile",
                        "Active Profile: Base profile you chose before any automatic app rule override.",
                        profile_name(s, &s.active_profile_id),
                    );
                    field_with_tip(
                        ui,
                        "Running profile",
                        "Effective Profile: Profile currently enforced on the system (may come from an active App Profile rule).",
                        profile_name(s, &s.effective_profile_id),
                    );
                    let power = match (p.ac_online, p.battery_percent) {
                        (_, _) if s.is_mock => "Mock Mode".into(),
                        (true, Some(v)) => format!("AC  /  {v}%"),
                        (false, Some(v)) => format!("Battery  /  {v}%"),
                        (true, None) => "AC".into(),
                        (false, None) => "Battery".into(),
                    };
                    field(ui, "Power source", power);
                    field_with_tip(
                        ui,
                        "Windows plan",
                        "Windows Power Plan: Active Windows power scheme. Power Mode works on Balanced and Balanced-based plans (such as Laptop).",
                        &p.active_plan_name,
                    );
                    field_with_tip(
                        ui,
                        "Power mode",
                        "Windows Power Mode: Efficiency vs performance slider overlay (PowerSetActiveOverlayScheme). Works on Balanced-based power plans.",
                        p.active_power_mode.display_name(),
                    );
                });
        });
    });
    panel(ui, "Tuning engine & status", |ui| {
        let c = colors(ui);
        ui.horizontal_wrapped(|ui| {
            ui.label(s.backend.kind.display_name());
            if !s.is_mock {
                for (text, help, value) in [
                    (
                        "Admin access",
                        "Elevated Privileges: Whether the core service runs as Administrator (required for low-level SMU processor tuning).",
                        s.security.is_elevated,
                    ),
                    (
                        "Driver service",
                        "PawnIO Kernel Service: Whether the PawnIO Windows kernel driver service is currently active.",
                        s.security.pawnio_service_running,
                    ),
                    (
                        "Hardware sensors",
                        "PM Table Ready: Whether RyzenAdj can read live wattage, temperature, and clock metrics from the processor Power Metrics (PM) table.",
                        s.backend.pm_table_ready,
                    ),
                ] {
                    ui.separator();
                    ui.colored_label(
                        if value { c.ok } else { c.muted },
                        format!("{text}  {}", yes(value)),
                    );
                    info_tip(ui, help);
                }
            }
        });
        for warning in &s.security.warnings {
            ui.colored_label(c.warning, warning);
        }
    });
}

pub fn readback(ui: &mut Ui, s: &CoreStatusSnapshot) {
    panel(ui, "Requested vs actual applied", |ui| {
        let Some(r) = &s.requested_vs_actual else {
            ui.weak("No tuning result reported yet.");
            return;
        };
        let c = colors(ui);
        ui.weak(format!(
            "{}   /   {} UTC",
            profile_name(s, &r.profile_id),
            time(r.applied_at_unix_ms)
        ));
        if r.entries.is_empty() {
            ui.weak("No parameter readback available.");
        } else {
            egui::Grid::new("readback")
                .striped(true)
                .spacing([20.0, 8.0])
                .show(ui, |ui| {
                    for h in ["Parameter", "Requested", "Actual", "Status"] {
                        ui.weak(h);
                    }
                    ui.end_row();
                    for e in &r.entries {
                        use ApplyParamStatus::*;
                        let (friendly, tip) = crate::values::param_display(&e.name);
                        label_with_tip(ui, friendly, tip);
                        ui.monospace(numeric(e.requested, &e.unit));
                        ui.monospace(numeric(e.actual, &e.unit));
                        ui.vertical(|ui| {
                            let tone = match e.status {
                                Applied => c.ok,
                                ClampedByFirmware | SkippedNoConsent => c.warning,
                                RejectedByFirmware | Failed => c.error,
                                _ => c.muted,
                            };
                            status(ui, e.status.display_label(), tone);
                            if let Some(detail) = &e.detail {
                                ui.set_max_width(200.0);
                                ui.small(detail);
                            }
                        });
                        ui.end_row();
                    }
                });
        }
        for msg in &r.warnings {
            ui.colored_label(c.warning, msg);
        }
        for msg in &r.firmware_rejections {
            ui.colored_label(c.error, msg);
        }
    });
}
