use ryzentunerz_common::AppRule;
use std::{io, path::Path};
use thiserror::Error;

#[cfg(windows)]
mod win32;
#[cfg(windows)]
pub use win32::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SystemEvent {
    AcPowerChanged {
        ac_online: bool,
    },
    BatteryPercentageChanged {
        percent: u8,
    },
    Suspend,
    Resume,
    PowerModeChanged,
    ForegroundAppChanged {
        pid: u32,
        exe_name: String,
        full_path: String,
    },
}

/// Higher priority wins. On ties keep the first rule in configuration order.
pub fn match_app_rule<'a>(
    rules: &'a [AppRule],
    exe_name: &str,
    full_path: &str,
) -> Option<&'a AppRule> {
    let exe = exe_name.to_lowercase();
    let path = full_path.to_lowercase();
    rules
        .iter()
        .filter(|r| {
            let pattern = r.exe_pattern.trim();
            let target = if r.match_full_path { &path } else { &exe };
            r.enabled && !pattern.is_empty() && pattern.to_lowercase() == *target
        })
        .min_by_key(|r| std::cmp::Reverse(r.priority))
}

#[derive(Debug, Error)]
pub enum EventError {
    #[error("Cannot run Task Scheduler: {0}")]
    Io(#[from] io::Error),
    #[error("Task Scheduler failed: {0}")]
    Task(String),
}

pub fn build_schtasks_create_args(task_name: &str, exe_path: &Path, elevated: bool) -> Vec<String> {
    vec![
        "/Create".into(),
        "/TN".into(),
        task_name.into(),
        "/SC".into(),
        "ONLOGON".into(),
        "/TR".into(),
        format!("\"{}\"", exe_path.display()),
        "/RL".into(),
        if elevated { "HIGHEST" } else { "LIMITED" }.into(),
        "/IT".into(),
        "/F".into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn priority_ties_and_path_matching() {
        let exe = AppRule {
            id: "first".into(),
            exe_pattern: "Game.exe".into(),
            ..Default::default()
        };
        let path = AppRule {
            id: "path".into(),
            exe_pattern: r"C:\Games\Game.exe".into(),
            match_full_path: true,
            priority: i32::MAX,
            ..Default::default()
        };
        let mut rules = [exe.clone(), exe, path];
        assert_eq!(
            match_app_rule(&rules, "game.exe", r"c:\games\game.EXE"),
            Some(&rules[2])
        );
        rules[2].enabled = false;
        rules[1].id = "second".into();
        assert_eq!(
            match_app_rule(&rules, "GAME.EXE", r"c:\games\game.exe"),
            Some(&rules[0])
        );
        assert!(match_app_rule(&rules, "other.exe", "").is_none());
    }
    #[test]
    fn task_action_quotes_executable_and_sets_run_level() {
        for (elevated, level) in [(false, "LIMITED"), (true, "HIGHEST")] {
            let args = build_schtasks_create_args(
                "RyzenTunerz",
                Path::new(r"C:\Program Files\RyzenTunerz.exe"),
                elevated,
            );
            assert_eq!(
                args,
                [
                    "/Create",
                    "/TN",
                    "RyzenTunerz",
                    "/SC",
                    "ONLOGON",
                    "/TR",
                    r#""C:\Program Files\RyzenTunerz.exe""#,
                    "/RL",
                    level,
                    "/IT",
                    "/F"
                ]
            );
        }
    }
}
