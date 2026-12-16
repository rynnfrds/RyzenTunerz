use super::*;

const SAMPLES: usize = 60;

pub fn record(history: &mut VecDeque<TelemetrySnapshot>, t: &TelemetrySnapshot) {
    if let Some(last) = history.back() {
        if t.source != last.source || t.timestamp_unix_ms < last.timestamp_unix_ms {
            history.clear();
        } else if t.timestamp_unix_ms == last.timestamp_unix_ms {
            return;
        }
    }
    if history.len() == SAMPLES {
        history.pop_front();
    }
    history.push_back(t.clone());
}

type Reading = fn(&TelemetrySnapshot) -> Option<f32>;
const METRICS: [(&str, &str, &str, Reading); 4] = [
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
];

fn sparklines(ui: &mut Ui, s: &CoreStatusSnapshot, history: &VecDeque<TelemetrySnapshot>) {
    let source = match s.telemetry.as_ref().map(|t| t.source) {
        Some(TelemetrySource::Mock) => "Mock Mode",
        Some(TelemetrySource::PmTableAndWin32) => "Hardware sensors + Windows",
        Some(TelemetrySource::Win32Only) => "Windows only",
        None if s.is_mock => "Mock Mode",
        None => "Unavailable",
    };
    ui.weak(format!(
        "Telemetry source   /   {source}      •      Last {SAMPLES} samples"
    ));
    for row in METRICS.chunks(2) {
        ui.columns(2, |cols| {
            for (col, &(name, help, unit, read)) in cols.iter_mut().zip(row) {
                panel_with_tip(col, name, help, |ui| {
                    let value = s.telemetry.as_ref().and_then(read);
                    ui.label(
                        RichText::new(numeric(value.map(f64::from), unit))
                            .monospace()
                            .size(22.0),
                    );
                    let (rect, _) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 68.0),
                        egui::Sense::hover(),
                    );
                    let c = colors(ui);
                    let painter = ui.painter_at(rect);
                    painter.hline(rect.x_range(), rect.bottom() - 1.0, (1.0, c.line));
                    let points: Vec<_> = history
                        .iter()
                        .map(|t| read(t).filter(|x| x.is_finite()))
                        .collect();
                    let high = points.iter().flatten().copied().fold(1.0, f32::max);
                    let scale = if unit == "%" { 100.0 } else { high };
                    let mut prev = None;
                    for (i, v) in points.iter().enumerate() {
                        let pos = v.map(|v| {
                            egui::pos2(
                                rect.right()
                                    - rect.width() * (points.len() - 1 - i) as f32
                                        / (SAMPLES - 1) as f32,
                                rect.bottom()
                                    - 2.0
                                    - (rect.height() - 4.0) * (v / scale).clamp(0.0, 1.0),
                            )
                        });
                        if let (Some(a), Some(b)) = (prev, pos) {
                            painter.line_segment([a, b], (1.5, c.ink));
                        }
                        prev = pos;
                    }
                });
            }
        });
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
        sparklines(ui, s, &self.history);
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
                    if s.osd_status.active {
                        status(ui, "Active", c.ok);
                    } else {
                        status(ui, "Off", c.muted);
                    }
                    if let Some(note) = &s.osd_status.etw_note {
                        weak_with_tip(ui, "Frame rate capture details", note);
                    }
                });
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
                    ui.add_enabled_ui(dirty, |ui| {
                        if primary(ui, "Apply overlay") {
                            self.queue(IpcRequest::SetOsdConfig {
                                config: config.clone(),
                            });
                        }
                        if ui.button("Reset").clicked() {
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
        for i in 1..=80 {
            let t = TelemetrySnapshot {
                timestamp_unix_ms: i,
                ..Default::default()
            };
            record(&mut samples, &t);
            record(&mut samples, &t);
        }
        assert_eq!(samples.len(), 60);
        assert_eq!(samples.front().unwrap().timestamp_unix_ms, 21);
    }
}
