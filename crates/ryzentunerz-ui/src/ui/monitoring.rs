use super::*;

#[cfg(test)]
use charts::MAX_HISTORY as SAMPLES;
pub use charts::record;

type Reading = fn(&TelemetrySnapshot) -> Option<f32>;
const METRICS: [(&str, &str, &str, Reading); 12] = [
    (
        "CPU usage",
        "CPU Utilization (%): Overall Windows processor load measured via GetSystemTimes.",
        "%",
        |t| Some(t.cpu_util_percent),
    ),
    (
        "CPU temp",
        "Tctl Temperature (°C): AMD CPU die thermal control sensor read from the hardware PM table.",
        "°C",
        |t| t.tctl_temp_c,
    ),
    (
        "Power draw",
        "Socket / PPT Fast / STAPM Power (W): Live package power draw reported by the hardware PM table.",
        "W",
        |t| {
            t.socket_power_w
                .or(t.fast_value_w)
                .or(t.slow_value_w)
                .or(t.stapm_value_w)
        },
    ),
    (
        "Graphics speed",
        "iGPU Clock (MHz): Live integrated Radeon GPU frequency read from the hardware PM table.",
        "MHz",
        |t| t.igpu_clk_mhz,
    ),
    ("GPU usage", "GPU utilization", "%", |t| {
        t.igpu_util_percent.or(t.dgpu_util_percent)
    }),
    ("GPU temperature", "GPU temperature sensor", "°C", |t| {
        t.igpu_temp_c.or(t.dgpu_temp_c)
    }),
    (
        "CPU average clock",
        "Average CPU effective frequency",
        "MHz",
        |t| t.core_avg_clk_mhz,
    ),
    (
        "CPU peak clock",
        "Peak CPU effective frequency",
        "MHz",
        |t| t.core_max_clk_mhz,
    ),
    ("STAPM", "Sustained package power", "W", |t| t.stapm_value_w),
    ("PPT slow", "Slow package power", "W", |t| t.slow_value_w),
    ("PPT fast", "Fast package power", "W", |t| t.fast_value_w),
    (
        "Battery rate",
        "Positive when charging, negative when discharging",
        "W",
        |t| t.battery_rate_mw.map(|rate| rate as f32 / 1000.0),
    ),
];

pub(super) fn trends(
    ui: &mut Ui,
    history: &VecDeque<TelemetrySnapshot>,
    seconds: u32,
    count: usize,
) {
    let end = history.back().map_or(0, |t| t.timestamp_unix_ms);
    let start = end.saturating_sub(u64::from(seconds) * 1000);
    let chart = |ui: &mut Ui, unit, read: Reading| {
        let points = history
            .iter()
            .filter(|t| t.timestamp_unix_ms >= start)
            .map(|t| (t.timestamp_unix_ms, read(t)));
        charts::line_chart(ui, points, (start, end), unit, 68.0, true, None);
    };
    for row in METRICS[..count].chunks(2) {
        if let [a, b] = row {
            panel_with_tip_pair(
                ui,
                (a.0, a.1, |ui: &mut Ui| chart(ui, a.2, a.3)),
                (b.0, b.1, |ui: &mut Ui| chart(ui, b.2, b.3)),
            );
        } else {
            let (name, help, unit, read) = row[0];
            ui.columns(2, |cols| {
                panel_with_tip(&mut cols[0], name, help, |ui| chart(ui, unit, read));
            });
        }
    }
}

fn events(ui: &mut Ui, s: &CoreStatusSnapshot) {
    panel(ui, "Hardware & safety events", |ui| {
        if s.recent_events.is_empty() {
            ui.weak("No events recorded.");
            return;
        }
        let c = colors(ui);
        let width = (ui.available_width() - 320.0).max(240.0);
        egui::Grid::new("events")
            .spacing([16.0, 8.0])
            .striped(true)
            .show(ui, |ui| {
                for text in ["UTC", "Level", "Category", "Message"] {
                    ui.weak(text);
                }
                ui.end_row();
                for e in &s.recent_events {
                    ui.monospace(time(e.timestamp_unix_ms));
                    let (label, color) = match e.severity {
                        EventSeverity::Info => ("Info", c.muted),
                        EventSeverity::Warning => ("Warning", c.warning),
                        EventSeverity::Error => ("Error", c.error),
                    };
                    ui.colored_label(color, label);
                    ui.label(&e.category);
                    ui.vertical(|ui| {
                        ui.set_max_width(width);
                        ui.label(&e.message);
                    });
                    ui.end_row();
                }
            });
    });
}

impl Workspace {
    pub(super) fn monitoring(&mut self, ui: &mut Ui, s: &CoreStatusSnapshot) {
        if self.history_window == 0 {
            self.history_window = 60;
        }
        panel(ui, "Live observation", |ui| {
            ui.weak(
                "History controls and charts are read-only. On-screen display settings are separate below.",
            );
            ui.horizontal_wrapped(|ui| {
                segmented_control(
                    ui,
                    &mut self.history_window,
                    &[(30, "30s"), (60, "60s"), (180, "180s"), (300, "300s")],
                );
                let paused = self.paused_history.is_some();
                if ui
                    .button(if paused {
                        "Resume history"
                    } else {
                        "Pause history"
                    })
                    .clicked()
                {
                    self.paused_history = if paused {
                        None
                    } else {
                        Some(self.history.clone())
                    };
                }
                if let Some(t) = s.telemetry.as_ref() {
                    ui.weak(format!("{:?} / GPU {:?}", t.source, t.gpu_telemetry_source));
                } else {
                    status(ui, "Telemetry unavailable", colors(ui).muted);
                }
            });
        });
        let history = self.paused_history.as_ref().unwrap_or(&self.history);
        trends(ui, history, self.history_window, METRICS.len());
        if let Some(t) = history.back().or(s.telemetry.as_ref()) {
            panel(ui, "Per-core utilization and clock", |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (i, utilization) in t.per_core_util_percent.iter().enumerate() {
                        let clock = t.per_core_clk_mhz.get(i).copied().map(f64::from);
                        ui.monospace(format!(
                            "CPU {i}  {utilization:.0}%  {}",
                            numeric(clock, "MHz")
                        ));
                    }
                    if t.per_core_util_percent.is_empty() {
                        ui.weak("Per-core sensors unavailable");
                    }
                });
            });
            panel(ui, "Limit utilization", |ui| {
                for (name, draw, limit) in [
                    ("STAPM", t.stapm_value_w, t.stapm_limit_w),
                    ("PPT slow", t.slow_value_w, t.slow_limit_w),
                    ("PPT fast", t.fast_value_w, t.fast_limit_w),
                    ("CPU TDC", t.tdc_vdd_a, t.tdc_vdd_limit_a),
                    ("CPU EDC", t.edc_vdd_a, t.edc_vdd_limit_a),
                    ("SoC TDC", t.tdc_soc_a, t.tdc_soc_limit_a),
                    ("SoC EDC", t.edc_soc_a, t.edc_soc_limit_a),
                ] {
                    if let Some((draw, limit)) = draw.zip(limit).filter(|(_, limit)| *limit > 0.0) {
                        let ratio = draw / limit;
                        ui.add(
                            egui::ProgressBar::new(ratio.clamp(0.0, 1.0))
                                .text(format!("{name} / {:.0}%", ratio * 100.0)),
                        );
                    } else {
                        ui.weak(format!("{name} / Unavailable"));
                    }
                }
            });
        }
        self.overlay(ui, s);
        events(ui, s);
    }

    fn overlay(&mut self, ui: &mut Ui, s: &CoreStatusSnapshot) {
        let current = &s.config.osd;
        let mut config = self.osd.take().unwrap_or_else(|| current.clone());
        panel_with_tip(
            ui,
            "On-screen display (OSD)",
            "Zero-Injection Native OSD: Minimalist Win32 click-through layered overlay powered by Windows ETW FPS events without game DLL injection.",
            |ui| {
                let c = colors(ui);
                ui.horizontal_wrapped(|ui| {
                    status(
                        ui,
                        if current.enabled {
                            "Configured on"
                        } else {
                            "Configured off"
                        },
                        if current.enabled { c.accent } else { c.muted },
                    );
                    status(
                        ui,
                        if s.osd_status.active {
                            "Runtime active"
                        } else {
                            "Runtime off"
                        },
                        if s.osd_status.active { c.ok } else { c.muted },
                    );
                    if let Some(note) = &s.osd_status.etw_note {
                        weak_with_tip(ui, "Frame rate capture details", note);
                    }
                });
                ui.weak(
                      "These controls configure the on-screen display; they do not change monitoring history.",
                  );
                ui.checkbox(&mut config.enabled, "Show overlay on screen");
                ui.horizontal_wrapped(|ui| {
                    label_with_tip(
                        ui,
                        "Layout",
                        "Overlay Layout: Single line renders a slim horizontal monitoring bar; Stacked shows a compact vertical list without a title bar.",
                    );
                    for layout in [OsdLayout::SingleLine, OsdLayout::Stacked] {
                        ui.selectable_value(&mut config.layout, layout, layout.display_name());
                    }
                    label_with_tip(
                        ui,
                        "Position",
                        "Screen Anchor: Places the overlay along the top or bottom edge of your primary work area.",
                    );
                    egui::ComboBox::from_id_salt("osd corner")
                        .selected_text(config.corner.display_name())
                        .show_ui(ui, |ui| {
                            for corner in [
                                OsdCorner::TopLeft,
                                OsdCorner::TopCenter,
                                OsdCorner::TopRight,
                                OsdCorner::BottomLeft,
                                OsdCorner::BottomCenter,
                                OsdCorner::BottomRight,
                            ] {
                                ui.selectable_value(
                                    &mut config.corner,
                                    corner,
                                    corner.display_name(),
                                );
                            }
                        });
                });
                ui.horizontal_wrapped(|ui| {
                    label_with_tip(
                        ui,
                        "Text size",
                        "Overlay Text Size: Scales the Bahnschrift overlay font from 10 px to 20 px.",
                    );
                    ui.add(
                        egui::Slider::new(&mut config.font_size, 10..=20)
                            .clamping(egui::SliderClamping::Edits)
                            .suffix(" px"),
                    );
                    label_with_tip(
                        ui,
                        "Background opacity",
                        "Background Opacity: 0% hides the background card completely for floating shadowed text; higher values add a dark translucent backing.",
                    );
                    ui.add(
                        egui::Slider::new(&mut config.opacity_percent, 0..=100)
                            .clamping(egui::SliderClamping::Edits)
                            .suffix(" %"),
                    );
                });
                interval_picker(
                    ui,
                    "Refresh interval",
                    &mut config.refresh_ms,
                    &[250, 500, 1000, 2000],
                    "ms",
                );
                ui.columns(2, |cols| {
                    cols[0].checkbox(&mut config.show_fps, "Frame rate (FPS)");
                    cols[0].checkbox(&mut config.show_frametime, "Frame time & 1% low");
                    cols[0].checkbox(&mut config.show_cpu_temp, "CPU temp");
                    cols[0].checkbox(&mut config.show_power, "Power draw");
                    cols[1].checkbox(&mut config.show_cpu_clock, "CPU speed");
                    cols[1].checkbox(&mut config.show_cpu_usage, "CPU usage");
                    cols[1].checkbox(&mut config.show_power_source, "Power source");
                });
                let dirty = config != *current;
                ui.horizontal_wrapped(|ui| {
                    if dirty {
                        status(ui, "Overlay draft not applied", c.warning);
                    }
                    ui.add_enabled_ui(dirty, |ui| {
                        if primary(ui, "Apply overlay settings") {
                            self.queue(IpcRequest::SetOsdConfig {
                                config: config.clone(),
                            });
                        }
                        if ui.button("Discard overlay draft").clicked() {
                            config.clone_from(current);
                        }
                    });
                });
            },
        );
        self.osd = (config != *current).then_some(config);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_is_bounded_and_deduplicated() {
        let mut samples = VecDeque::new();
        for i in 1..=SAMPLES as u64 + 20 {
            let t = TelemetrySnapshot {
                timestamp_unix_ms: i,
                ..Default::default()
            };
            record(&mut samples, &t);
            record(&mut samples, &t);
        }
        assert_eq!(samples.len(), SAMPLES);
        assert_eq!(samples.front().unwrap().timestamp_unix_ms, 21);
    }
}
