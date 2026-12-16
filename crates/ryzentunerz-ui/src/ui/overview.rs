use super::*;

pub fn show(ui: &mut Ui, s: &CoreStatusSnapshot) {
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
                        "Active profile",
                        "User-selected base profile before any automatic app rule override.",
                        profile_name(s, &s.active_profile_id),
                    );
                    field_with_tip(
                        ui,
                        "Effective profile",
                        "Profile currently enforced on the system (may come from an active Application Profile rule).",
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
                        "Active Windows Power Plan GUID/scheme. Power Mode overlays only take effect when set to Balanced.",
                        &p.active_plan_name,
                    );
                    field_with_tip(
                        ui,
                        "Power mode",
                        "Active Windows Power Mode slider overlay controlling scheduler efficiency vs performance bias.",
                        p.active_power_mode.display_name(),
                    );
                });
        });
    });
    panel(ui, "Backend & security", |ui| {
        let c = colors(ui);
        ui.horizontal_wrapped(|ui| {
            ui.label(s.backend.kind.display_name());
            if !s.is_mock {
                for (text, help, value) in [
                    (
                        "Elevated",
                        "Whether the core service runs as Administrator (required for SMU hardware tuning).",
                        s.security.is_elevated,
                    ),
                    (
                        "PawnIO running",
                        "Whether the PawnIO kernel service is active on this machine.",
                        s.security.pawnio_service_running,
                    ),
                    (
                        "PM table ready",
                        "Whether RyzenAdj can read live SMU power and thermal metrics from the hardware PM table.",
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
    panel(ui, "Live readings", |ui| {
        let t = s.telemetry.as_ref();
        let metrics = [
            (
                "Tctl",
                "CPU die control temperature (Tctl) used by AMD thermal management and throttling.",
                t.and_then(|v| v.tctl_temp_c),
                "°C",
            ),
            (
                "Socket",
                "Total APU/CPU package power draw (PPT) reported by the PM table.",
                t.and_then(|v| v.socket_power_w),
                "W",
            ),
            (
                "STAPM",
                "Current Skin Temperature Aware Power Management (sustained) thermal/power budget usage.",
                t.and_then(|v| v.stapm_value_w),
                "W",
            ),
            (
                "Core average",
                "Mean clock speed across all physical CPU cores.",
                t.and_then(|v| v.core_avg_clk_mhz),
                "MHz",
            ),
            (
                "Core peak",
                "Highest clock frequency currently measured on any single CPU core.",
                t.and_then(|v| v.core_max_clk_mhz),
                "MHz",
            ),
            (
                "iGPU clock",
                "Current integrated Radeon GPU graphics clock speed.",
                t.and_then(|v| v.igpu_clk_mhz),
                "MHz",
            ),
            (
                "iGPU temp",
                "Current integrated GPU thermal sensor reading.",
                t.and_then(|v| v.igpu_temp_c),
                "°C",
            ),
            (
                "CPU usage",
                "System-wide CPU busy percentage measured via Windows GetSystemTimes.",
                t.map(|v| v.cpu_util_percent),
                "%",
            ),
        ];
        for row in metrics.chunks(4) {
            ui.columns(4, |cols| {
                for (col, (name, help, value, unit)) in cols.iter_mut().zip(row) {
                    weak_with_tip(col, name, help);
                    col.monospace(numeric(value.map(f64::from), unit));
                }
            });
        }
    });
    readback(ui, s);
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
                        ui.label(&e.name);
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
