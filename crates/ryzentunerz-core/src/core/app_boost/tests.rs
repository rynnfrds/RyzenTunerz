use super::*;
use crate::events::SystemEvent;
use ryzentunerz_common::{AppRule, IpcRequest};
use std::sync::{Arc, Mutex};

#[derive(Debug, PartialEq, Eq)]
struct State {
    foreground: Option<u32>,
    priority: Option<(u32, AppProcessPriority)>,
    timer_calls: Vec<bool>,
    qos: ryzentunerz_common::ProcessQosMode,
    affinity: Option<u64>,
    active_plan: u128,
    parking: [u32; 2],
    activations: usize,
    fail_dc_write: bool,
    fail_reads: bool,
    fail_priority: bool,
    fail_activate_once: bool,
}

const GAME_PID: u32 = u32::MAX;

#[derive(Clone)]
struct Fake(Arc<Mutex<State>>);

impl Fake {
    fn new() -> (Self, AppBoost) {
        let fake = Self(Arc::new(Mutex::new(State {
            foreground: Some(GAME_PID),
            priority: None,
            timer_calls: Vec::new(),
            qos: ryzentunerz_common::ProcessQosMode::Unchanged,
            affinity: None,
            active_plan: 1,
            parking: [20, 35],
            activations: 0,
            fail_dc_write: false,
            fail_reads: false,
            fail_priority: false,
            fail_activate_once: false,
        })));
        let boost = AppBoost {
            platform: Some(Box::new(fake.clone())),
            priority: None,
            process_policy: None,
            timer: false,
            parking: None,
        };
        (fake, boost)
    }
}

impl Platform for Fake {
    fn is_foreground(&self, pid: u32) -> bool {
        self.0.lock().unwrap().foreground == Some(pid)
    }

    fn boost_priority(
        &mut self,
        pid: u32,
        priority: AppProcessPriority,
    ) -> Result<RestorePriority, String> {
        let mut state = self.0.lock().unwrap();
        if state.fail_priority {
            return Err("priority access denied".into());
        }
        let original = state.priority.replace((pid, priority));
        let state = Arc::clone(&self.0);
        Ok(Box::new(move || {
            state.lock().unwrap().priority = original;
            Ok(())
        }))
    }

    fn process_policy(
        &mut self,
        _pid: u32,
        _exe: Option<&str>,
        options: &AppBoostOptions,
        topology: Option<&CpuTopologyInfo>,
    ) -> (Option<Box<dyn ProcessChange>>, Vec<String>) {
        let mut state = self.0.lock().unwrap();
        let change = FakeProcessChange {
            state: self.clone(),
            qos: state.qos,
            affinity: state.affinity,
        };
        state.qos = options.qos_mode;
        state.affinity = process_opt::affinity_mask(options, topology, 0, 0xff);
        (Some(Box::new(change)), Vec::new())
    }

    fn set_timer(&mut self, enabled: bool) -> Result<(), String> {
        self.0.lock().unwrap().timer_calls.push(enabled);
        Ok(())
    }

    fn active_plan(&mut self) -> Result<u128, String> {
        Ok(self.0.lock().unwrap().active_plan)
    }

    fn read_parking(&mut self, plan: u128, source: PowerSource) -> Result<u32, String> {
        assert_eq!(plan, 1);
        let state = self.0.lock().unwrap();
        if state.fail_reads {
            return Err("parking read failed".into());
        }
        Ok(state.parking[usize::from(matches!(source, PowerSource::Dc))])
    }

    fn write_parking(&mut self, plan: u128, source: PowerSource, value: u32) -> Result<(), String> {
        assert_eq!(plan, 1);
        let mut state = self.0.lock().unwrap();
        let dc = matches!(source, PowerSource::Dc);
        if dc && state.fail_dc_write {
            return Err("DC parking write failed".into());
        }
        state.parking[usize::from(dc)] = value;
        Ok(())
    }

    fn activate_plan(&mut self, plan: u128) -> Result<(), String> {
        let mut state = self.0.lock().unwrap();
        if std::mem::take(&mut state.fail_activate_once) {
            return Err("activation failed".into());
        }
        state.active_plan = plan;
        state.activations += 1;
        Ok(())
    }
}

fn all_options() -> AppBoostOptions {
    AppBoostOptions {
        process_priority: AppProcessPriority::High,
        disable_core_parking: true,
        high_precision_timer: true,
        ..Default::default()
    }
}

#[test]
fn restores_all_options_and_balances_timer_once() {
    let (fake, mut boost) = Fake::new();
    let original = Some((GAME_PID, AppProcessPriority::AboveNormal));
    fake.0.lock().unwrap().priority = original;
    let result = boost.apply(GAME_PID, &all_options());
    assert!(result.changed && result.warnings.is_empty());
    assert!(!boost.apply(GAME_PID, &all_options()).changed);
    {
        let state = fake.0.lock().unwrap();
        assert_eq!(state.priority, Some((GAME_PID, AppProcessPriority::High)));
        assert_eq!(state.timer_calls, [true]);
        assert_eq!(state.parking, [100, 100]);
    }
    let result = boost.release();
    assert!(result.changed && result.warnings.is_empty());
    assert!(!boost.release().changed);
    let state = fake.0.lock().unwrap();
    assert_eq!(state.priority, original);
    assert_eq!(state.timer_calls, [true, false]);
    assert_eq!(state.parking, [20, 35]);
    assert_eq!(state.activations, 2);
}

#[test]
fn only_requested_options_run_and_drop_restores_them() {
    let (fake, mut boost) = Fake::new();
    assert!(
        boost
            .apply(
                GAME_PID,
                &AppBoostOptions {
                    high_precision_timer: true,
                    ..Default::default()
                }
            )
            .changed
    );
    drop(boost);
    let state = fake.0.lock().unwrap();
    assert_eq!(state.priority, None);
    assert_eq!(state.parking, [20, 35]);
    assert_eq!(state.activations, 0);
    assert_eq!(state.timer_calls, [true, false]);
}

#[test]
fn failed_dc_write_rolls_back_ac_and_other_options_release() {
    let (fake, mut boost) = Fake::new();
    fake.0.lock().unwrap().fail_dc_write = true;
    let result = boost.apply(GAME_PID, &all_options());
    assert!(result.changed);
    assert_eq!(result.warnings, ["DC parking write failed"]);
    assert_eq!(fake.0.lock().unwrap().parking, [20, 35]);
    assert!(boost.release().warnings.is_empty());
    let state = fake.0.lock().unwrap();
    assert_eq!(state.priority, None);
    assert_eq!(state.timer_calls, [true, false]);
}

#[test]
fn parking_activation_failure_restores_both_values() {
    let (fake, mut boost) = Fake::new();
    fake.0.lock().unwrap().fail_activate_once = true;
    let result = boost.apply(
        GAME_PID,
        &AppBoostOptions {
            disable_core_parking: true,
            ..Default::default()
        },
    );
    assert!(!result.changed);
    assert_eq!(result.warnings, ["activation failed"]);
    assert_eq!(fake.0.lock().unwrap().parking, [20, 35]);
    assert!(!boost.release().changed);
}

#[test]
fn unreadable_parking_and_denied_priority_leave_only_timer_active() {
    let (fake, mut boost) = Fake::new();
    {
        let mut state = fake.0.lock().unwrap();
        state.fail_reads = true;
        state.fail_priority = true;
    }
    let result = boost.apply(GAME_PID, &all_options());
    assert!(result.changed);
    assert_eq!(
        result.warnings,
        ["priority access denied", "parking read failed"]
    );
    boost.release();
    let state = fake.0.lock().unwrap();
    assert_eq!(state.priority, None);
    assert_eq!(state.parking, [20, 35]);
    assert_eq!(state.activations, 0);
    assert_eq!(state.timer_calls, [true, false]);
}

#[test]
fn restoring_parking_preserves_the_new_active_plan() {
    let (fake, mut boost) = Fake::new();
    assert!(boost.apply(GAME_PID, &all_options()).changed);
    fake.0.lock().unwrap().active_plan = 2;
    assert!(boost.release().warnings.is_empty());
    let state = fake.0.lock().unwrap();
    assert_eq!(state.parking, [20, 35]);
    assert_eq!(state.active_plan, 2);
    assert_eq!(state.activations, 1);
}

#[test]
fn ignores_zero_own_pid_and_stale_focus() {
    let (fake, mut boost) = Fake::new();
    for pid in [0, std::process::id(), GAME_PID - 1] {
        assert!(!boost.apply(pid, &all_options()).changed);
    }
    let state = fake.0.lock().unwrap();
    assert!(state.timer_calls.is_empty());
    assert_eq!(state.priority, None);
    assert_eq!(state.parking, [20, 35]);
}

#[test]
fn core_transfers_boost_between_pids_for_same_rule_and_releases_on_focus_loss() {
    let (fake, boost) = Fake::new();
    let mut app = super::super::CoreApp::new(true, None).unwrap();
    app.app_boost = boost;
    app.config.app_rules.push(AppRule {
        id: "game".into(),
        exe_pattern: "game.exe".into(),
        profile_id: "balanced".into(),
        boost: all_options(),
        ..Default::default()
    });
    for pid in [GAME_PID, GAME_PID, GAME_PID - 1] {
        fake.0.lock().unwrap().foreground = Some(pid);
        app.handle_system_event(SystemEvent::ForegroundAppChanged {
            pid,
            exe_name: "game.exe".into(),
            full_path: r"C:\Games\game.exe".into(),
        });
        assert!(app.active_app_override().unwrap().boost_applied);
        assert_eq!(
            fake.0.lock().unwrap().priority,
            Some((pid, AppProcessPriority::High))
        );
    }
    app.handle_foreground_app_changed(0, "", "");
    assert!(app.active_app_override().is_none());
    assert_eq!(
        fake.0.lock().unwrap().timer_calls,
        [true, false, true, false]
    );
}

#[test]
fn core_releases_boost_on_update_delete_oem_restore_and_drop() {
    let (fake, boost) = Fake::new();
    let mut app = super::super::CoreApp::new(true, None).unwrap();
    app.app_boost = boost;
    let mut rule = AppRule {
        id: "game".into(),
        exe_pattern: "game.exe".into(),
        profile_id: "balanced".into(),
        boost: all_options(),
        ..Default::default()
    };
    let focus = |app: &mut super::super::CoreApp| {
        app.handle_foreground_app_changed(GAME_PID, "game.exe", r"C:\Games\game.exe");
        assert!(app.active_app_override().unwrap().boost_applied);
    };
    app.config.app_rules.push(rule.clone());
    focus(&mut app);
    rule.boost = AppBoostOptions::default();
    app.handle_ipc_request(IpcRequest::UpsertAppRule { rule: rule.clone() });
    assert!(!app.active_app_override().unwrap().boost_applied);
    rule.boost = all_options();
    app.handle_ipc_request(IpcRequest::UpsertAppRule { rule: rule.clone() });
    assert!(app.active_app_override().unwrap().boost_applied);
    app.handle_ipc_request(IpcRequest::DeleteAppRule {
        rule_id: rule.id.clone(),
    });
    assert!(app.active_app_override().is_none());
    app.config.app_rules.push(rule);
    focus(&mut app);
    app.restore_oem_internal().unwrap();
    assert!(app.active_app_override().is_none());
    focus(&mut app);
    drop(app);
    assert_eq!(
        fake.0.lock().unwrap().timer_calls,
        [true, false, true, false, true, false, true, false]
    );
}

struct FakeProcessChange {
    state: Fake,
    qos: ryzentunerz_common::ProcessQosMode,
    affinity: Option<u64>,
}

impl ProcessChange for FakeProcessChange {
    fn alive(&self) -> bool {
        true
    }

    fn restore(&mut self) -> Vec<String> {
        let mut state = self.state.0.lock().unwrap();
        state.qos = self.qos;
        state.affinity = self.affinity;
        Vec::new()
    }
}

#[test]
fn foreground_qos_and_physical_affinity_restore_on_release() {
    use ryzentunerz_common::{CpuAffinityPolicy, ProcessQosMode};
    let (fake, mut boost) = Fake::new();
    let options = AppBoostOptions {
        qos_mode: ProcessQosMode::HighQos,
        affinity_policy: CpuAffinityPolicy::PreferPhysicalCores,
        use_cpu_sets: true,
        ..Default::default()
    };
    let topology = CpuTopologyInfo {
        primary_core_logical_ids: vec![0, 2, 4, 6],
        ..Default::default()
    };
    assert!(
        !boost
            .apply_target(GAME_PID, Some("dwm.exe"), &options, Some(&topology))
            .changed
    );
    assert!(
        boost
            .apply_target(GAME_PID, Some("game.exe"), &options, Some(&topology))
            .changed
    );
    {
        let state = fake.0.lock().unwrap();
        assert_eq!(state.qos, ProcessQosMode::HighQos);
        assert_eq!(state.affinity, Some(0b01010101));
    }
    assert!(boost.release().warnings.is_empty());
    let state = fake.0.lock().unwrap();
    assert_eq!(state.qos, ProcessQosMode::Unchanged);
    assert_eq!(state.affinity, None);
}
