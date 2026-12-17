use super::tokens::{Palette, palette};
#[cfg(test)]
use egui::Color32 as Color;
use egui::*;
use ryzentunerz_common::ThemeMode;

pub fn colors(ui: &Ui) -> Palette {
    palette(ui.visuals().dark_mode)
}

pub fn install_fonts(ctx: &Context) -> bool {
    let directory = std::path::Path::new(r"C:\Windows\Fonts");
    let mut fonts = FontDefinitions::default();
    let mut installed = false;
    for (family, candidates) in [
        (FontFamily::Proportional, &["segoeui.ttf"][..]),
        (
            FontFamily::Monospace,
            &["CascadiaMono.ttf", "consola.ttf"][..],
        ),
    ] {
        if let Some((name, bytes)) = candidates.iter().find_map(|&name| {
            let bytes = std::fs::read(directory.join(name)).ok()?;
            (!bytes.is_empty()).then_some((name, bytes))
        }) {
            fonts.font_data.insert(
                name.into(),
                std::sync::Arc::new(FontData::from_owned(bytes)),
            );
            fonts
                .families
                .entry(family)
                .or_default()
                .insert(0, name.into());
            installed = true;
        }
    }
    ctx.set_fonts(fonts);
    installed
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
        s.spacing.button_padding = vec2(8.0, 4.0);
        s.spacing.interact_size.y = 24.0;
        s.spacing.slider_width = 144.0;
        s.animation_time = 0.0;
        for (style, font) in [
            (TextStyle::Heading, FontId::proportional(20.0)),
            (TextStyle::Body, FontId::proportional(14.0)),
            (TextStyle::Button, FontId::proportional(14.0)),
            (TextStyle::Monospace, FontId::monospace(14.0)),
            (TextStyle::Small, FontId::proportional(12.0)),
        ] {
            s.text_styles.insert(style, font);
        }
    });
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
        for bg in [c.canvas, c.sidebar, c.paper, c.control, c.selected] {
            contrast(c.ink, bg);
            contrast(c.muted, bg);
            contrast(c.accent, bg);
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
