use egui::{Align2, FontId, Response, Stroke, Ui, pos2, vec2};

use super::colors;

const GLYPHS: &[&[[(f32, f32); 2]]] = &[
    &[
        [(1., 1.), (13., 1.)],
        [(1., 1.), (1., 13.)],
        [(1., 13.), (13., 13.)],
        [(13., 1.), (13., 13.)],
        [(1., 5.), (13., 5.)],
    ],
    &[
        [(0., 8.), (4., 8.)],
        [(4., 8.), (6., 3.)],
        [(6., 3.), (9., 11.)],
        [(9., 11.), (11., 7.)],
        [(11., 7.), (14., 7.)],
    ],
    &[
        [(8., 0.), (2., 8.)],
        [(2., 8.), (7., 8.)],
        [(7., 8.), (6., 14.)],
        [(6., 14.), (12., 5.)],
        [(12., 5.), (8., 5.)],
    ],
    &[
        [(1., 11.), (5., 6.)],
        [(5., 6.), (8., 8.)],
        [(8., 8.), (13., 2.)],
        [(9., 2.), (13., 2.)],
        [(13., 2.), (13., 6.)],
    ],
    &[
        [(1., 4.), (12., 4.)],
        [(1., 7.), (9., 7.)],
        [(1., 10.), (6., 10.)],
        [(12., 7.), (12., 12.)],
    ],
    &[
        [(1., 3.), (13., 3.)],
        [(1., 3.), (1., 11.)],
        [(13., 3.), (13., 11.)],
        [(1., 11.), (13., 11.)],
        [(5., 7.), (9., 7.)],
    ],
    &[
        [(1., 2.), (13., 2.)],
        [(1., 2.), (1., 11.)],
        [(13., 2.), (13., 11.)],
        [(1., 11.), (13., 11.)],
        [(4., 14.), (10., 14.)],
    ],
    &[
        [(7., 1.), (13., 4.)],
        [(13., 4.), (13., 10.)],
        [(13., 10.), (7., 13.)],
        [(7., 13.), (1., 10.)],
        [(1., 10.), (1., 4.)],
        [(1., 4.), (7., 1.)],
        [(7., 4.), (7., 8.)],
    ],
    &[
        [(2., 12.), (2., 8.)],
        [(7., 12.), (7., 5.)],
        [(12., 12.), (12., 1.)],
    ],
    &[
        [(7., 0.), (7., 14.)],
        [(0., 7.), (14., 7.)],
        [(2., 2.), (12., 12.)],
        [(12., 2.), (2., 12.)],
    ],
    &[
        [(3., 3.), (11., 3.)],
        [(11., 3.), (11., 11.)],
        [(11., 11.), (3., 11.)],
        [(3., 11.), (3., 3.)],
        [(5., 0.), (5., 3.)],
        [(9., 11.), (9., 14.)],
    ],
    &[
        [(1., 3.), (13., 3.)],
        [(1., 7.), (13., 7.)],
        [(1., 11.), (13., 11.)],
        [(5., 1.), (5., 5.)],
        [(9., 5.), (9., 9.)],
        [(4., 9.), (4., 13.)],
    ],
];

pub fn navigation(
    ui: &mut Ui,
    index: usize,
    label: &str,
    collapsed: bool,
    active: bool,
) -> Response {
    let response = ui.add_sized(
        vec2(ui.available_width(), 24.0),
        egui::Button::new("").frame(false),
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), active, label)
    });
    let rect = response.rect;
    let c = colors(ui);
    if active || response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, 3, c.control);
        if response.has_focus() {
            ui.painter()
                .rect_stroke(rect, 3, (1.0, c.accent), egui::StrokeKind::Inside);
        }
    }
    let origin = pos2(
        if collapsed {
            rect.center().x - 7.0
        } else {
            rect.left() + 8.0
        },
        rect.center().y - 7.0,
    );
    let color = if active { c.accent } else { c.muted };
    for &[a, b] in GLYPHS[index] {
        ui.painter().line_segment(
            [origin + vec2(a.0, a.1), origin + vec2(b.0, b.1)],
            Stroke::new(1.2, color),
        );
    }
    if collapsed {
        response.on_hover_text(label)
    } else {
        ui.painter().text(
            pos2(rect.left() + 32.0, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(14.0),
            if active { c.ink } else { c.muted },
        );
        response
    }
}
