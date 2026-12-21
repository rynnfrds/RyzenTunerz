use super::*;

impl Workspace {
    pub(super) fn diagnostics(&mut self, ui: &mut Ui, s: &CoreStatusSnapshot) {
        panel(ui, "Primary bottleneck", |ui| {
            ui.weak(
                "Start with the primary finding, then check its measured evidence and suggested next step.",
            );
            if let Some(finding) = &s.diagnostics.primary {
                diagnostic_row(ui, finding);
            } else {
                ui.weak("No bottleneck reported.");
            }
        });
        panel(ui, "Diagnostic findings", |ui| {
            if s.diagnostics.findings.is_empty() {
                ui.weak("No recent findings.");
            }
            for finding in &s.diagnostics.findings {
                diagnostic_row(ui, finding);
                ui.separator();
            }
        });
        panel(ui, "RAM and memory bandwidth", |ui| {
            let m = &s.memory;
            if m.installed_ram_mb == 0 {
                ui.weak("Memory inventory unavailable.");
            } else {
                ui.monospace(format!(
                    "Installed {} MB / Usable {} MB / Available {} MB",
                    m.installed_ram_mb, m.usable_ram_mb, m.available_ram_mb
                ));
                ui.monospace(format!(
                    "Pressure {:.0}% / UMA {}",
                    m.memory_pressure_percent,
                    numeric(m.uma_reserved_mb.map(|v| v as f64), "MB")
                ));
            }
            let speed = numeric(m.configured_speed_mts.map(f64::from), "MT/s");
            ui.label(
                [m.technology.trim(), speed.as_str()]
                    .into_iter()
                    .filter(|value| !value.is_empty())
                    .collect::<Vec<_>>()
                    .join(" / "),
            );
            ui.label(&m.topology_note);
            ui.label(format!(
                "Theoretical peak / {}",
                numeric(m.theoretical_peak_gbps.map(f64::from), "GB/s")
            ));
            ui.weak(
                "Theoretical peak is an estimate; the last memory benchmark, when present, shows measured results for this system.",
            );
            ui.weak(&m.bandwidth_limitation_note);
            if ui.button("Run Memory Bandwidth Benchmark").clicked() {
                self.queue(IpcRequest::RunMemoryBenchmark);
            }
            if let Some(result) = &s.last_memory_benchmark {
                ui.monospace(format!(
                    "Read {:.2} GB/s / Copy {:.2} GB/s / {} MB buffer / {} ms",
                    result.read_gbps, result.copy_gbps, result.buffer_size_mb, result.duration_ms
                ));
            }
        });
        cooling(ui, &s.cooling);
    }
}

fn diagnostic_row(ui: &mut Ui, finding: &BottleneckDiagnostic) {
    ui.horizontal_wrapped(|ui| {
        ui.strong(format!("{:?}", finding.kind));
        status(
            ui,
            &format!("{:?} confidence", finding.confidence),
            colors(ui).accent,
        );
        ui.monospace(format!("{:.1} s observed", finding.observation_period_s));
    });
    ui.label(&finding.summary);
    if !finding.supporting_measurements.is_empty() {
        ui.weak("Supporting evidence");
        for measurement in &finding.supporting_measurements {
            ui.label(measurement);
        }
    }
    if !finding.suggested_action.is_empty() {
        ui.weak("Suggested next step");
        ui.strong(&finding.suggested_action);
    }
}

pub(super) fn cooling(ui: &mut Ui, cooling: &CoolingStatus) {
    panel(ui, "Chassis and cooling", |ui| {
        if let Some(chassis) = &cooling.chassis {
            ui.strong(format!("{} {}", chassis.manufacturer, chassis.model));
            ui.monospace(&chassis.bios_version);
        }
        ui.label(format!(
            "Fan speed / {}",
            numeric(cooling.fan_rpm.map(f64::from), "RPM")
        ));
        ui.label(format!(
            "Fan duty / {}",
            numeric(cooling.fan_percent.map(f64::from), "%")
        ));
        ui.label(format!(
            "Sensor source / {}",
            cooling
                .fan_telemetry_source
                .as_deref()
                .unwrap_or("Unavailable")
        ));
        ui.label(format!(
            "Fan control / {}",
            if cooling.fan_control_supported {
                "Supported"
            } else {
                "Unsupported"
            }
        ));
        ui.weak(&cooling.explanation);
    });
}
