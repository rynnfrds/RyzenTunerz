use egui::{Align2, FontId, Sense, Ui, pos2, vec2};
use ryzentunerz_common::TelemetrySnapshot;
use std::collections::VecDeque;

use super::{colors, time};

pub const MAX_HISTORY: usize = 360;

pub fn record(history: &mut VecDeque<TelemetrySnapshot>, sample: &TelemetrySnapshot) {
    if let Some(last) = history.back() {
        if sample.source != last.source || sample.timestamp_unix_ms < last.timestamp_unix_ms {
            history.clear();
        } else if sample.timestamp_unix_ms == last.timestamp_unix_ms {
            return;
        }
    }
    if history.len() == MAX_HISTORY {
        history.pop_front();
    }
    history.push_back(sample.clone());
}

pub fn line_chart(
    ui: &mut Ui,
    points: impl IntoIterator<Item = (u64, Option<f32>)>,
    domain: (u64, u64),
    unit: &str,
    height: f32,
    timestamp: bool,
    y_range: Option<std::ops::RangeInclusive<f32>>,
) {
    let points: Vec<_> = points
        .into_iter()
        .map(|(x, y)| (x, y.filter(|v| v.is_finite())))
        .collect();
    let (mut min, mut max, mut sum, mut count) = (f32::INFINITY, f32::NEG_INFINITY, 0.0, 0);
    for value in points.iter().filter_map(|(_, value)| *value) {
        min = min.min(value);
        max = max.max(value);
        sum += f64::from(value);
        count += 1;
    }
    if count == 0 {
        ui.weak("No samples in this window");
        return;
    }
    let (axis_min, axis_max) = y_range.map_or((min, max), |range| range.into_inner());
    let (outer, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let mut rect = outer.shrink2(vec2(4.0, 8.0));
    rect.min.x += 44.0;
    let c = colors(ui);
    let painter = ui.painter_at(outer);
    let plot = |x: u64, y: f32| {
        pos2(
            rect.left()
                + (x.saturating_sub(domain.0) as f32
                    / domain.1.saturating_sub(domain.0).max(1) as f32)
                    * rect.width(),
            rect.bottom()
                - ((y.clamp(axis_min, axis_max) - axis_min) / (axis_max - axis_min).max(0.01))
                    * rect.height(),
        )
    };
    for i in 0..=4 {
        let y = egui::lerp(rect.bottom()..=rect.top(), i as f32 / 4.0);
        painter.hline(rect.x_range(), y, (1.0, c.line));
    }
    for (value, y) in [(axis_max, rect.top()), (axis_min, rect.bottom())] {
        painter.text(
            pos2(outer.left(), y),
            Align2::LEFT_CENTER,
            format!("{value:.0}"),
            FontId::monospace(10.0),
            c.muted,
        );
    }
    let mut previous = None;
    for &(x, y) in &points {
        let point = y.map(|y| plot(x, y));
        if let (Some(a), Some(b)) = (previous, point) {
            painter.add(egui::Shape::convex_polygon(
                vec![a, b, pos2(b.x, rect.bottom()), pos2(a.x, rect.bottom())],
                c.accent.gamma_multiply(0.12),
                egui::Stroke::NONE,
            ));
            painter.line_segment([a, b], (1.5, c.accent));
        }
        previous = point;
    }
    if let Some(pointer) = response.hover_pos()
        && let Some((x, value, point)) = points
            .iter()
            .filter_map(|&(x, y)| {
                let y = y?;
                Some((x, y, plot(x, y)))
            })
            .min_by(|a, b| {
                (a.2.x - pointer.x)
                    .abs()
                    .total_cmp(&(b.2.x - pointer.x).abs())
            })
    {
        painter.vline(point.x, rect.y_range(), (1.0, c.muted));
        painter.circle_filled(point, 3.0, c.accent);
        let label = if timestamp {
            format!("{} UTC", time(x))
        } else {
            format!("Frame {}", x + 1)
        };
        response.on_hover_text(format!("{label} / {value:.2} {unit}"));
    }
    ui.monospace(format!(
        "Min {min:.1} / Avg {:.1} / Max {max:.1} {unit}",
        sum / f64::from(count)
    ));
}
