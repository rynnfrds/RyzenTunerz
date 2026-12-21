use super::{theme::colors, tokens::Palette};
use egui::{Color32 as Color, *};

fn card_frame(c: Palette) -> Frame {
    Frame::new()
        .fill(c.paper)
        .stroke((1.0, c.line))
        .corner_radius(4)
        .inner_margin(12)
}

fn card_content(ui: &mut Ui, title: &str, help: Option<&str>, body: impl FnOnce(&mut Ui)) {
    ui.set_min_width(ui.available_width());
    let title = RichText::new(title).strong().size(16.0);
    if let Some(help) = help {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(title);
            info_tip(ui, help);
        });
    } else {
        ui.label(title);
    }
    ui.add_space(4.0);
    body(ui);
}

pub fn compact_card(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui)) {
    card_frame(colors(ui)).show(ui, |ui| card_content(ui, title, None, body));
}

pub use compact_card as panel;

pub fn panel_with_tip(ui: &mut Ui, title: &str, help: &str, body: impl FnOnce(&mut Ui)) {
    card_frame(colors(ui)).show(ui, |ui| card_content(ui, title, Some(help), body));
}

fn card_pair(ui: &mut Ui, left: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui)) {
    let c = colors(ui);
    if ui.available_width() < 760.0 {
        card_frame(c).show(ui, left);
        card_frame(c).show(ui, right);
        return;
    }
    let frame = card_frame(c);
    ui.columns(2, |cols| {
        let (left_col, right_col) = cols.split_at_mut(1);
        let left_col = &mut left_col[0];
        let right_col = &mut right_col[0];
        let mut left_frame = frame.begin(left_col);
        let mut right_frame = frame.begin(right_col);

        left(&mut left_frame.content_ui);
        right(&mut right_frame.content_ui);
        let max_h = left_frame
            .content_ui
            .min_rect()
            .height()
            .max(right_frame.content_ui.min_rect().height());
        // set_min_height measures from the current cursor after content has been laid out.
        for content in [&mut left_frame.content_ui, &mut right_frame.content_ui] {
            content.expand_to_include_y(content.min_rect().top() + max_h);
        }

        let _rects = (
            left_frame.end(left_col).rect,
            right_frame.end(right_col).rect,
        );
        #[cfg(test)]
        left_col.ctx().data_mut(|data| {
            data.get_temp_mut_or_default::<Vec<(Rect, Rect)>>(Id::unique("test card pair rects"))
                .push(_rects);
        });
    });
}

pub fn panel_pair(
    ui: &mut Ui,
    (left_title, left_body): (&str, impl FnOnce(&mut Ui)),
    (right_title, right_body): (&str, impl FnOnce(&mut Ui)),
) {
    card_pair(
        ui,
        |ui| card_content(ui, left_title, None, left_body),
        |ui| card_content(ui, right_title, None, right_body),
    );
}

pub fn panel_with_tip_pair(
    ui: &mut Ui,
    (left_title, left_help, left_body): (&str, &str, impl FnOnce(&mut Ui)),
    (right_title, right_help, right_body): (&str, &str, impl FnOnce(&mut Ui)),
) {
    card_pair(
        ui,
        |ui| card_content(ui, left_title, Some(left_help), left_body),
        |ui| card_content(ui, right_title, Some(right_help), right_body),
    );
}

pub fn primary(ui: &mut Ui, label: &str) -> bool {
    let c = colors(ui);
    let button = if ui.is_enabled() {
        Button::new(RichText::new(label).strong().color(c.canvas)).fill(c.accent)
    } else {
        Button::new(RichText::new(label).strong().color(c.muted))
            .fill(c.control)
            .stroke((1.0, c.line))
    };
    ui.add(button).clicked()
}

pub fn status_pill(ui: &mut Ui, label: &str, color: Color) {
    Frame::new()
        .stroke((1.0, color))
        .inner_margin(Margin::symmetric(8, 3))
        .corner_radius(3)
        .show(ui, |ui| {
            ui.add(Label::new(RichText::new(label).size(12.0).color(color)).extend());
        });
}

pub use status_pill as status;

pub fn numeric(value: Option<f64>, unit: &str) -> String {
    match value.filter(|v| v.is_finite()) {
        Some(n) if n.fract() == 0.0 => format!("{n:.0} {unit}"),
        Some(n) => format!("{n:.2} {unit}"),
        None => "Unavailable".into(),
    }
}

pub fn info_tip(ui: &mut Ui, help: &str) {
    let response = ui
        .add(
            Button::new(RichText::new("?").size(12.0).strong())
                .small()
                .min_size(vec2(22.0, 22.0)),
        )
        .on_hover_text("Open help (Enter or Space)");
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect.expand(2.0),
            3.0,
            egui::Stroke::new(1.5, colors(ui).accent),
            egui::StrokeKind::Outside,
        );
    }
    let _ = Popup::menu(&response)
        .width(300.0)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_max_width(300.0);
            ui.label(help);
        });
}

pub fn label_with_tip(ui: &mut Ui, text: &str, help: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        ui.label(text);
        info_tip(ui, help);
    });
}

pub fn weak_with_tip(ui: &mut Ui, text: &str, help: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        ui.weak(text);
        info_tip(ui, help);
    });
}

pub fn checkbox_with_tip(
    ui: &mut Ui,
    checked: &mut bool,
    text: &str,
    help: &str,
    enabled: bool,
) -> Response {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        let resp = ui.add_enabled(enabled, Checkbox::new(checked, text));
        info_tip(ui, help);
        resp
    })
    .inner
}

pub fn field(ui: &mut Ui, label: &str, value: impl Into<WidgetText>) {
    ui.weak(label);
    ui.label(value);
    ui.end_row();
}

pub fn field_with_tip(ui: &mut Ui, label: &str, help: &str, value: impl Into<WidgetText>) {
    weak_with_tip(ui, label, help);
    ui.label(value);
    ui.end_row();
}

pub fn yes(value: bool) -> &'static str {
    if value { "Yes" } else { "No" }
}

pub fn time(ms: u64) -> String {
    if ms == 0 {
        return "Unavailable".into();
    }
    let s = ms / 1000;
    format!("{:02}:{:02}:{:02}", s / 3600 % 24, s / 60 % 60, s % 60)
}

pub fn segmented_control<T: Copy + PartialEq>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) {
    ui.horizontal_wrapped(|ui| {
        for &(option, label) in options {
            ui.selectable_value(value, option, label);
        }
    });
}

pub fn metric_tile_row<'a>(
    ui: &mut Ui,
    columns: usize,
    tiles: impl IntoIterator<Item = (&'a str, &'a str, Option<f32>, &'a str)>,
) {
    let tiles: Vec<_> = tiles.into_iter().collect();
    let available = ui.available_width();
    let columns = if available < 520.0 {
        columns.min(2)
    } else if available < 780.0 {
        columns.min(3)
    } else {
        columns
    }
    .max(1);
    for row in tiles.chunks(columns) {
        ui.columns(columns, |cols| {
            for (col, &(name, help, value, unit)) in cols.iter_mut().zip(row) {
                metric_tile(col, name, help, value, unit);
            }
            let max_h = cols
                .iter()
                .map(|col| col.min_rect().height())
                .fold(0.0, f32::max);
            for col in cols {
                col.expand_to_include_y(col.min_rect().top() + max_h);
            }
        });
    }
}

fn metric_tile(ui: &mut Ui, name: &str, help: &str, value: Option<f32>, unit: &str) {
    ui.weak(name).on_hover_text(help);
    let label = numeric(value.map(f64::from), unit);
    if value.is_some() {
        ui.label(RichText::new(label).monospace().size(18.0))
            .on_hover_text(help);
    } else {
        ui.weak(label);
    }
}

pub fn capability_badge(ui: &mut Ui, supported: bool) {
    let c = colors(ui);
    status(
        ui,
        if supported {
            "Supported"
        } else {
            "Unsupported"
        },
        if supported { c.ok } else { c.muted },
    );
}

pub fn compact_table(ui: &mut Ui, id: &'static str, headers: &[&str], rows: impl FnOnce(&mut Ui)) {
    let min_width = (headers.len() as f32 * 112.0).max(ui.available_width());
    ScrollArea::horizontal()
        .id_salt(id)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.set_min_width(min_width);
            egui::Grid::new(id)
                .num_columns(headers.len())
                .spacing([12.0, 4.0])
                .striped(true)
                .show(ui, |ui| {
                    for header in headers {
                        ui.weak(*header);
                    }
                    ui.end_row();
                    rows(ui);
                });
        });
}

pub fn section_header(ui: &mut Ui, title: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(title).strong());
}

pub struct SliderControl<'a> {
    pub label: &'a str,
    pub help: &'a str,
    pub unit: &'a str,
    pub actual: Option<f64>,
    pub baseline: Option<f64>,
    pub slot: &'a mut Option<u32>,
    pub range: std::ops::RangeInclusive<u32>,
    pub initial: u32,
    pub available: bool,
    pub supported: bool,
    pub apply_status: Option<ryzentunerz_common::ApplyParamStatus>,
}

pub fn slider_control(ui: &mut Ui, control: SliderControl<'_>) {
    let SliderControl {
        label,
        help,
        unit,
        actual,
        baseline,
        slot,
        range,
        initial,
        available,
        supported,
        apply_status,
    } = control;
    let enabled = available && supported;
    let tooltip = format!("{help} Range: {} to {} {unit}.", range.start(), range.end());
    let mut requested = slot.is_some();
    if checkbox_with_tip(ui, &mut requested, label, &tooltip, enabled).changed() {
        *slot = requested.then_some(initial);
    }
    ui.monospace(numeric(actual, unit));
    ui.monospace(numeric(baseline, unit));
    ui.horizontal(|ui| {
        if let Some(value) = slot {
            ui.add_enabled(
                enabled,
                DragValue::new(value)
                    .range(range)
                    .clamp_existing_to_range(false),
            );
            if ui.add_enabled(enabled, Button::new("Reset")).clicked() {
                *slot = None;
            }
        } else {
            ui.weak("Keep");
        }
    });
    if !available {
        status(ui, "Unavailable", colors(ui).muted);
    } else if let Some(result) = apply_status.filter(|_| supported) {
        status(ui, result.display_label(), colors(ui).muted);
    } else {
        capability_badge(ui, supported);
    }
    ui.end_row();
}

pub fn toast_banner(ui: &mut Ui, message: &str, error: bool) -> bool {
    ui.horizontal_wrapped(|ui| {
        let dismiss = ui.small_button("Dismiss").clicked();
        let c = colors(ui);
        ui.colored_label(if error { c.error } else { c.ok }, message);
        dismiss
    })
    .inner
}

pub fn confirm_modal(ui: &Ui, title: &str, message: &str, confirm_label: &str) -> (bool, bool) {
    let modal = Modal::new(ui.make_persistent_id("confirmation")).show(ui.ctx(), |ui| {
        ui.set_width(400.0);
        ui.heading(title);
        ui.label(message);
        ui.horizontal(|ui| {
            if ui.button("Cancel").clicked() {
                ui.close();
            }
            primary(ui, confirm_label)
        })
        .inner
    });
    (modal.inner, modal.should_close())
}
