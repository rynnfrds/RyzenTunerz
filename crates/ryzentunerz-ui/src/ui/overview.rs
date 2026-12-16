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
                ui.weak(if gpu.is_discrete {
                    "Discrete GPU"
                } else {
                    "Integrated GPU"
                });
            }
        });
        panel(&mut cols[1], "Profiles & power", |ui| {
            egui::Grid::new("overview power")
                .spacing([16.0, 8.0])
                .show(ui, |ui| {
                    field(ui, "Active profile", profile_name(s, &s.active_profile_id));
                    field(
                        ui,
                        "Effective profile",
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
                    field(ui, "Windows plan", &p.active_plan_name);
                    field(ui, "Power mode", p.active_power_mode.display_name());
                });
        });
    });
    panel(ui, "Backend & security", |ui| {
        let c = colors(ui);
        ui.horizontal_wrapped(|ui| {
            ui.label(s.backend.kind.display_name());
            if !s.is_mock {
                for (text, value) in [
                    ("Elevated", s.security.is_elevated),
                    ("PawnIO running", s.security.pawnio_service_running),
                    ("PM table ready", s.backend.pm_table_ready),
                ] {
                    ui.separator();
                    ui.colored_label(
                        if value { c.ok } else { c.muted },
                        format!("{text}  {}", yes(value)),
                    );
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
            ("Tctl", t.and_then(|v| v.tctl_temp_c), "°C"),
            ("Socket", t.and_then(|v| v.socket_power_w), "W"),
            ("STAPM", t.and_then(|v| v.stapm_value_w), "W"),
            ("Core average", t.and_then(|v| v.core_avg_clk_mhz), "MHz"),
            ("Core peak", t.and_then(|v| v.core_max_clk_mhz), "MHz"),
            ("iGPU clock", t.and_then(|v| v.igpu_clk_mhz), "MHz"),
            ("iGPU temperature", t.and_then(|v| v.igpu_temp_c), "°C"),
            ("CPU usage", t.map(|v| v.cpu_util_percent), "%"),
        ];
        for row in metrics.chunks(4) {
            ui.columns(4, |cols| {
                for (col, (name, value, unit)) in cols.iter_mut().zip(row) {
                    col.weak(*name);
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
