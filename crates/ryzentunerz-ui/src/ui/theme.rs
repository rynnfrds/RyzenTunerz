use egui::{Color32 as Color, *};
use ryzentunerz_common::ThemeMode;

#[derive(Clone, Copy)]
pub struct Palette {
    pub canvas: Color,
    pub paper: Color,
    pub ink: Color,
    pub muted: Color,
    pub line: Color,
    pub control: Color,
    pub selected: Color,
    pub ok: Color,
    pub warning: Color,
    pub error: Color,
}

fn palette(dark: bool) -> Palette {
    let rgb = Color::from_rgb;
    if dark {
        Palette {
            canvas: rgb(24, 25, 27),
            paper: rgb(33, 34, 36),
            ink: rgb(243, 243, 241),
            muted: rgb(182, 184, 188),
            line: rgb(65, 67, 70),
            control: rgb(46, 47, 50),
            selected: rgb(64, 66, 69),
            ok: rgb(146, 213, 177),
            warning: rgb(242, 198, 124),
            error: rgb(255, 155, 149),
        }
    } else {
        Palette {
            canvas: rgb(243, 242, 238),
            paper: rgb(253, 252, 249),
            ink: rgb(30, 31, 32),
            muted: rgb(85, 86, 88),
            line: rgb(207, 206, 201),
            control: rgb(235, 234, 230),
            selected: rgb(218, 217, 212),
            ok: rgb(19, 102, 68),
            warning: rgb(132, 78, 4),
            error: rgb(164, 44, 40),
        }
    }
}

pub fn colors(ui: &Ui) -> Palette {
    palette(ui.visuals().dark_mode)
}

fn system_bahnschrift_path() -> Option<std::path::PathBuf> {
    let mut candidates = Vec::new();
    if let Some(windir) = std::env::var_os("WINDIR") {
        candidates.push(
            std::path::PathBuf::from(windir)
                .join("Fonts")
                .join("bahnschrift.ttf"),
        );
    }
    candidates.push(std::path::PathBuf::from(
        r"C:\Windows\Fonts\bahnschrift.ttf",
    ));
    candidates.into_iter().find(|path| path.is_file())
}

pub fn install_fonts(ctx: &Context) -> bool {
    let Some(path) = system_bahnschrift_path() else {
        return false;
    };
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    if bytes.is_empty() {
        return false;
    }
    let data = FontData::from_owned(bytes);
    let mut fonts = FontDefinitions::default();
    fonts
        .font_data
        .insert("bahnschrift".into(), std::sync::Arc::new(data));
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "bahnschrift".into());
    ctx.set_fonts(fonts);
    true
}

pub fn apply_theme(ctx: &Context, mode: ThemeMode) {
    let dark = mode == ThemeMode::Dark;
    ctx.set_theme(if dark { Theme::Dark } else { Theme::Light });
    let c = palette(dark);
    let mut v = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    v.panel_fill = c.canvas;
    v.window_fill = c.paper;
    v.faint_bg_color = c.control;
    v.extreme_bg_color = c.canvas;
    v.weak_text_color = Some(c.muted);
    v.selection.bg_fill = c.selected;
    v.selection.stroke = Stroke::new(1.0, c.ink);
    v.hyperlink_color = c.ink;
    v.window_stroke = Stroke::new(1.0, c.line);
    v.window_corner_radius = 4.into();
    v.warn_fg_color = c.warning;
    v.error_fg_color = c.error;
    let w = &mut v.widgets;
    for (widget, fill, line) in [
        (&mut w.noninteractive, c.paper, c.line),
        (&mut w.inactive, c.control, c.line),
        (&mut w.hovered, c.selected, c.muted),
        (&mut w.active, c.selected, c.ink),
        (&mut w.open, c.selected, c.muted),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(1.0, line);
        widget.fg_stroke = Stroke::new(1.5, c.ink);
        widget.corner_radius = 3.into();
        widget.expansion = 0.0;
    }
    ctx.global_style_mut(|s| {
        s.visuals = v;
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(12.0, 6.0);
        s.spacing.interact_size.y = 28.0;
        s.spacing.slider_width = 144.0;
        s.animation_time = 0.06;
        for (style, font) in [
            (TextStyle::Heading, FontId::proportional(24.0)),
            (TextStyle::Body, FontId::proportional(14.0)),
            (TextStyle::Button, FontId::proportional(14.0)),
            (TextStyle::Monospace, FontId::monospace(14.0)),
            (TextStyle::Small, FontId::proportional(12.0)),
        ] {
            s.text_styles.insert(style, font);
        }
    });
}

pub fn panel(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui)) {
    let c = colors(ui);
    Frame::new()
        .fill(c.paper)
        .stroke((1.0, c.line))
        .corner_radius(4)
        .inner_margin(16)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(RichText::new(title).strong().size(16.0));
            ui.add_space(4.0);
            body(ui);
        });
}

pub fn panel_with_tip(ui: &mut Ui, title: &str, help: &str, body: impl FnOnce(&mut Ui)) {
    let c = colors(ui);
    Frame::new()
        .fill(c.paper)
        .stroke((1.0, c.line))
        .corner_radius(4)
        .inner_margin(16)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(RichText::new(title).strong().size(16.0));
                info_tip(ui, help);
            });
            ui.add_space(4.0);
            body(ui);
        });
}

pub fn primary(ui: &mut Ui, label: &str) -> bool {
    let c = colors(ui);
    ui.add(Button::new(RichText::new(label).strong().color(c.canvas)).fill(c.ink))
        .clicked()
}

pub fn status(ui: &mut Ui, label: &str, color: Color) {
    Frame::new()
        .stroke((1.0, color))
        .inner_margin(Margin::symmetric(8, 3))
        .corner_radius(3)
        .show(ui, |ui| {
            ui.add(Label::new(RichText::new(label).size(12.0).color(color)).extend());
        });
}

pub fn numeric(value: Option<f64>, unit: &str) -> String {
    match value.filter(|v| v.is_finite()) {
        Some(n) if n.fract() == 0.0 => format!("{n:.0} {unit}"),
        Some(n) => format!("{n:.2} {unit}"),
        None => "Unavailable".into(),
    }
}

pub fn info_tip(ui: &mut Ui, help: &str) {
    let (rect, resp) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
    let hot = resp.hovered() || resp.contains_pointer();
    let c = colors(ui);
    let fg = if hot { c.ink } else { c.muted };
    let center = rect.center();
    let painter = ui.painter();
    if hot {
        painter.circle_filled(center, 6.5, c.selected);
    }
    painter.circle_stroke(center, 6.5, Stroke::new(1.0, fg));
    painter.circle_filled(pos2(center.x, center.y - 2.6), 1.0, fg);
    painter.line_segment(
        [
            pos2(center.x, center.y - 0.5),
            pos2(center.x, center.y + 3.4),
        ],
        Stroke::new(1.4, fg),
    );
    let tip = |ui: &mut Ui| {
        ui.set_max_width(300.0);
        ui.label(help);
    };
    resp.on_hover_cursor(CursorIcon::Help)
        .on_hover_ui(tip)
        .on_disabled_hover_ui(tip);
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

#[cfg(test)]
mod tests {
    use super::*;
    fn luminance(color: Color) -> f64 {
        fn linear(channel: u8) -> f64 {
            let c = f64::from(channel) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b())
    }

    fn wcag(dark: bool) {
        let c = palette(dark);
        let contrast = |text, bg| {
            let (a, b) = (luminance(text), luminance(bg));
            let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
            assert!(ratio >= 4.5, "{text:?} on {bg:?} has contrast {ratio}");
        };
        for bg in [c.canvas, c.paper, c.control, c.selected] {
            contrast(c.ink, bg);
            contrast(c.muted, bg);
        }
        contrast(c.canvas, c.ink);
        for tone in [c.ok, c.warning, c.error] {
            contrast(tone, c.paper);
            contrast(tone, c.canvas);
        }
    }
    #[test]
    fn wcag_dark() {
        wcag(true)
    }
    #[test]
    fn wcag_light() {
        wcag(false)
    }
}
