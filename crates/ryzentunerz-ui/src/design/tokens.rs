use egui::Color32 as Color;

#[derive(Clone, Copy)]
pub struct Palette {
    pub sidebar: Color,
    pub accent: Color,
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

pub fn palette(dark: bool) -> Palette {
    let rgb = Color::from_rgb;
    if dark {
        Palette {
            sidebar: rgb(21, 22, 25),
            accent: rgb(169, 180, 208),
            canvas: rgb(17, 18, 20),
            paper: rgb(25, 27, 31),
            ink: rgb(240, 241, 243),
            muted: rgb(160, 165, 174),
            line: rgb(43, 46, 53),
            control: rgb(32, 34, 39),
            selected: rgb(43, 46, 53),
            ok: rgb(128, 184, 156),
            warning: rgb(212, 173, 115),
            error: rgb(217, 130, 130),
        }
    } else {
        Palette {
            sidebar: rgb(240, 242, 246),
            accent: rgb(63, 79, 120),
            canvas: rgb(246, 247, 249),
            paper: rgb(255, 255, 255),
            ink: rgb(30, 31, 32),
            muted: rgb(85, 86, 88),
            line: rgb(207, 206, 201),
            control: rgb(235, 237, 241),
            selected: rgb(222, 226, 235),
            ok: rgb(19, 102, 68),
            warning: rgb(132, 78, 4),
            error: rgb(164, 44, 40),
        }
    }
}
