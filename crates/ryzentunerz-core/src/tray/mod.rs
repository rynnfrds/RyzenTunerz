use crate::profiles::PRESETS;
use ryzentunerz_common::{ProfileKind, WindowsPowerMode, WindowsPowerPlanInfo};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, VK_F1,
};

#[cfg(windows)]
mod win32;
#[cfg(windows)]
pub use win32::{TrayController, TrayHandle, spawn_tray_thread};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayCommand {
    SelectProfile(String),
    SetWindowsPowerPlan(String),
    SetWindowsPowerMode(WindowsPowerMode),
    ToggleAdaptive,
    ToggleOsd,
    RestoreOemSettings,
    OpenSettings,
    Exit,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrayViewModel {
    pub active_profile_id: String,
    pub active_profile_name: String,
    pub active_profile_kind: ProfileKind,
    pub custom_profiles: Vec<(String, String)>,
    pub power_plans: Vec<WindowsPowerPlanInfo>,
    pub power_mode: WindowsPowerMode,
    pub adaptive_enabled: bool,
    pub osd_enabled: bool,
    pub backend_summary: String,
}

#[derive(Debug)]
enum MenuItem {
    Header(String),
    Separator,
    Action(String, TrayCommand),
    Toggle(String, TrayCommand, bool),
    Radio(String, TrayCommand, bool),
    Submenu(&'static str, Vec<MenuItem>),
}

impl TrayViewModel {
    fn menu(&self) -> Vec<MenuItem> {
        use MenuItem::*;
        use TrayCommand::*;
        let profile = |id: &str, name: &str| {
            Radio(
                name.into(),
                SelectProfile(id.into()),
                self.active_profile_id == id,
            )
        };
        let mut items = vec![
            Header(format!("Current Profile: {}", self.active_profile_name)),
            Separator,
        ];
        items.extend(
            PRESETS
                .iter()
                .map(|&(id, kind)| profile(id, kind.display_name())),
        );
        let custom = self
            .custom_profiles
            .iter()
            .map(|(id, name)| profile(id, name))
            .collect();
        let plans = self
            .power_plans
            .iter()
            .map(|plan| {
                let label = if plan.name.trim().is_empty() {
                    plan.guid.clone()
                } else {
                    plan.name.clone()
                };
                Radio(
                    label,
                    SetWindowsPowerPlan(plan.guid.clone()),
                    plan.is_active,
                )
            })
            .collect();
        let modes = [
            WindowsPowerMode::BestPowerEfficiency,
            WindowsPowerMode::Balanced,
            WindowsPowerMode::BestPerformance,
        ]
        .into_iter()
        .map(|mode| {
            Radio(
                mode.display_name().into(),
                SetWindowsPowerMode(mode),
                mode == self.power_mode,
            )
        })
        .collect();
        items.extend([
            Submenu("Custom Profiles", custom),
            Separator,
            Submenu("Windows Power Plan", plans),
            Submenu("Windows Power Mode", modes),
            Toggle(
                "Adaptive Performance".into(),
                ToggleAdaptive,
                self.adaptive_enabled,
            ),
            Toggle(
                "On-Screen Display (OSD)".into(),
                ToggleOsd,
                self.osd_enabled,
            ),
            Action("Restore OEM Settings".into(), RestoreOemSettings),
            Separator,
            Action("Open Settings".into(), OpenSettings),
            Action("Exit".into(), Exit),
        ]);
        items
    }

    fn tooltip(&self) -> [u16; 128] {
        let power = match self
            .power_plans
            .iter()
            .find(|plan| plan.is_active && !plan.name.trim().is_empty())
        {
            Some(plan) => format!("{} / {}", plan.name, self.power_mode.display_name()),
            None => self.power_mode.display_name().into(),
        };
        let text = format!(
            "RyzenTunerz - {}\n{}\n{}",
            self.active_profile_name, power, self.backend_summary
        );
        win32_text(&text)
    }
}

fn win32_text<const N: usize>(text: &str) -> [u16; N] {
    let mut buffer = [0; N];
    let mut pos = 0;
    for ch in text.chars().filter(|&c| c != '\0') {
        if pos + ch.len_utf16() >= N {
            break;
        }
        pos += ch.encode_utf16(&mut buffer[pos..]).len();
    }
    buffer
}

pub fn parse_hotkey_combo(combo: &str) -> Option<(u32, u32)> {
    let mut parts = combo.split('+').map(str::trim);
    let key = parts.next_back()?.to_ascii_uppercase();
    let key = match key.as_bytes() {
        [key @ (b'0'..=b'9' | b'A'..=b'Z')] => u32::from(*key),
        [b'F', digit @ b'1'..=b'9'] => u32::from(VK_F1) + u32::from(digit - b'1'),
        [b'F', b'1', digit @ b'0'..=b'2'] => u32::from(VK_F1) + 9 + u32::from(digit - b'0'),
        _ => return None,
    };
    let mut modifiers = MOD_NOREPEAT;
    for part in parts {
        let modifier = match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => MOD_CONTROL,
            "alt" => MOD_ALT,
            "shift" => MOD_SHIFT,
            "win" => MOD_WIN,
            _ => return None,
        };
        if modifiers & modifier != 0 {
            return None;
        }
        modifiers |= modifier;
    }
    Some((modifiers, key))
}

/// 10x10 pixel glyphs inset into a 16x16 ARGB tile. Integer coordinates
/// avoid text rasterization or reliance on an installed symbol font.
fn icon_pixels(kind: ProfileKind) -> [u32; 256] {
    use ProfileKind::*;
    let (color, rows): (u32, [u16; 10]) = match kind {
        // Chip, leaf, scales, lightning, controller, sliders.
        OemDefault => (
            0x536279,
            [
                0x0a4, 0x1fe, 0x102, 0x331, 0x132, 0x132, 0x331, 0x102, 0x1fe, 0x0a4,
            ],
        ),
        Eco => (
            0x087e49,
            [
                0x003, 0x01f, 0x07f, 0x0f3, 0x1e7, 0x1cf, 0x19e, 0x0fc, 0x1c0, 0x300,
            ],
        ),
        Balanced => (
            0x1765c4,
            [
                0x030, 0x1fe, 0x132, 0x132, 0x2b5, 0x2b5, 0x3b7, 0x030, 0x030, 0x0fc,
            ],
        ),
        Performance => (
            0xc7480d,
            [
                0x01c, 0x038, 0x070, 0x0e0, 0x1fe, 0x0fc, 0x038, 0x070, 0x0e0, 0x0c0,
            ],
        ),
        Gaming => (
            0x763ccb,
            [0, 0x0cc, 0x1fe, 0x3bb, 0x31f, 0x3b5, 0x3ff, 0x38e, 0x306, 0],
        ),
        Custom => (
            0x126f80,
            [0x0c0, 0x3ff, 0x0c0, 0, 0x00c, 0x3ff, 0x00c, 0, 0x3ff, 0x060],
        ),
    };
    std::array::from_fn(|i| {
        let (x, y) = (i % 16, i / 16);
        if x.min(15 - x) + y.min(15 - y) < 2 {
            0
        } else if (3..13).contains(&x) && (3..13).contains(&y) && rows[y - 3] & (1 << (12 - x)) != 0
        {
            0xffffffff
        } else {
            0xff000000 | color
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_hotkey_parser_accepts_only_supported_combinations() {
        assert_eq!(parse_hotkey_combo("0"), Some((MOD_NOREPEAT, b'0'.into())));
        assert_eq!(
            parse_hotkey_combo(" control + ALT + a "),
            Some((MOD_NOREPEAT | MOD_CONTROL | MOD_ALT, b'A'.into()))
        );
        assert_eq!(
            parse_hotkey_combo("Win+Shift+f12"),
            Some((MOD_NOREPEAT | MOD_WIN | MOD_SHIFT, u32::from(VK_F1) + 11))
        );
        for invalid in [
            "",
            "Ctrl",
            "Ctrl++A",
            "+A",
            "Ctrl+A+B",
            "Ctrl+F0",
            "F13",
            "Ctrl+Control+A",
            "Meta+A",
        ] {
            assert_eq!(parse_hotkey_combo(invalid), None, "{invalid}");
        }
    }
    #[test]
    fn view_model_selects_exactly_one_profile_and_mode() {
        let view = TrayViewModel {
            active_profile_id: "mine".into(),
            active_profile_name: "Mine".into(),
            active_profile_kind: ProfileKind::Custom,
            custom_profiles: vec![("mine".into(), "Mine".into())],
            power_plans: vec![
                WindowsPowerPlanInfo {
                    guid: "plan-a".into(),
                    name: "Balanced".into(),
                    is_active: false,
                },
                WindowsPowerPlanInfo {
                    guid: "plan-b".into(),
                    name: "High Performance".into(),
                    is_active: true,
                },
            ],
            adaptive_enabled: true,
            osd_enabled: true,
            power_mode: WindowsPowerMode::BestPerformance,
            ..Default::default()
        };
        let menu = view.menu();
        assert!(matches!(&menu[0],MenuItem::Header(s) if s=="Current Profile: Mine"));
        let mut checked = Vec::new();
        for item in &menu {
            match item {
                MenuItem::Submenu(_, items) => {
                    for entry in items {
                        if let MenuItem::Radio(_, cmd, true) = entry {
                            checked.push(cmd.clone());
                        }
                    }
                }
                MenuItem::Toggle(_, cmd, true) | MenuItem::Radio(_, cmd, true) => {
                    checked.push(cmd.clone())
                }
                _ => {}
            }
        }
        assert_eq!(
            checked,
            [
                TrayCommand::SelectProfile("mine".into()),
                TrayCommand::SetWindowsPowerPlan("plan-b".into()),
                TrayCommand::SetWindowsPowerMode(view.power_mode),
                TrayCommand::ToggleAdaptive,
                TrayCommand::ToggleOsd
            ]
        );
        assert!(matches!(
            &menu.last(),
            Some(MenuItem::Action(_, TrayCommand::Exit))
        ));
    }
    #[test]
    fn preset_ids_and_unicode_tooltip() {
        let view = TrayViewModel {
            active_profile_id: "eco".into(),
            backend_summary: "🚀".repeat(150),
            ..Default::default()
        };
        let menu = view.menu();
        assert!(
            matches!(&menu[2],MenuItem::Radio(_,TrayCommand::SelectProfile(id),true) if id=="eco")
        );
        assert_eq!(
            menu.iter()
                .filter(|item| matches!(item, MenuItem::Radio(..)))
                .count(),
            4
        );
        let tip = view.tooltip();
        assert_eq!(tip[127], 0);
        assert!(String::from_utf16(&tip).is_ok());
    }
    #[test]
    fn windows_power_plan_submenu_falls_back_to_guid_and_updates_tooltip() {
        let view = TrayViewModel {
            active_profile_name: "Balanced".into(),
            power_plans: vec![
                WindowsPowerPlanInfo {
                    guid: "guid-active".into(),
                    name: "GameTurbo".into(),
                    is_active: true,
                },
                WindowsPowerPlanInfo {
                    guid: "guid-unnamed".into(),
                    name: "   ".into(),
                    is_active: false,
                },
            ],
            ..Default::default()
        };
        let menu = view.menu();
        let plans = menu
            .iter()
            .find_map(|item| match item {
                MenuItem::Submenu("Windows Power Plan", items) => Some(items),
                _ => None,
            })
            .expect("Windows Power Plan submenu");
        assert!(matches!(
            plans.as_slice(),
            [
                MenuItem::Radio(n1, TrayCommand::SetWindowsPowerPlan(g1), true),
                MenuItem::Radio(n2, TrayCommand::SetWindowsPowerPlan(g2), false),
            ] if n1 == "GameTurbo" && g1 == "guid-active" && n2 == "guid-unnamed" && g2 == "guid-unnamed"
        ));
        let tip_u16 = view.tooltip();
        let end = tip_u16
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(tip_u16.len());
        let tip = String::from_utf16(&tip_u16[..end]).unwrap();
        assert!(tip.contains("GameTurbo / Balanced"), "{tip}");
    }
    #[test]
    fn icons_are_distinct_and_have_transparency() {
        let mut icons = std::collections::HashSet::new();
        for kind in [
            ProfileKind::OemDefault,
            ProfileKind::Eco,
            ProfileKind::Balanced,
            ProfileKind::Performance,
            ProfileKind::Gaming,
            ProfileKind::Custom,
        ] {
            let pixels = icon_pixels(kind);
            assert!(pixels.contains(&0) && pixels.contains(&0xffffffff));
            assert!(icons.insert(pixels));
        }
    }
}
