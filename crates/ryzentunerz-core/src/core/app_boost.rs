use crate::process_opt::{self, ProcessChange};
use ryzentunerz_common::{AppBoostOptions, AppProcessPriority, CpuTopologyInfo};

#[cfg(test)]
mod tests;

type RestorePriority = Box<dyn FnOnce() -> Result<(), String> + Send>;

#[derive(Clone, Copy, Debug)]
enum PowerSource {
    Ac,
    Dc,
}

trait Platform: Send {
    fn is_foreground(&self, pid: u32) -> bool;
    fn boost_priority(
        &mut self,
        pid: u32,
        priority: AppProcessPriority,
    ) -> Result<RestorePriority, String>;
    fn process_policy(
        &mut self,
        pid: u32,
        exe: Option<&str>,
        options: &AppBoostOptions,
        topology: Option<&CpuTopologyInfo>,
    ) -> (Option<Box<dyn ProcessChange>>, Vec<String>);
    fn set_timer(&mut self, enabled: bool) -> Result<(), String>;
    fn active_plan(&mut self) -> Result<u128, String>;
    fn read_parking(&mut self, plan: u128, source: PowerSource) -> Result<u32, String>;
    fn write_parking(&mut self, plan: u128, source: PowerSource, value: u32) -> Result<(), String>;
    fn activate_plan(&mut self, plan: u128) -> Result<(), String>;
}

#[derive(Default)]
pub(super) struct BoostResult {
    pub changed: bool,
    pub warnings: Vec<String>,
}

struct Parking {
    plan: u128,
    ac: Option<u32>,
    dc: Option<u32>,
}

impl Parking {
    fn apply(platform: &mut dyn Platform, result: &mut BoostResult) -> Option<Self> {
        let mut parking = Self {
            plan: record(platform.active_plan(), result)?,
            ac: None,
            dc: None,
        };
        let ac = record(platform.read_parking(parking.plan, PowerSource::Ac), result)?;
        let dc = record(platform.read_parking(parking.plan, PowerSource::Dc), result)?;
        record(
            platform.write_parking(parking.plan, PowerSource::Ac, 100),
            result,
        )?;
        parking.ac = Some(ac);
        if record(
            platform.write_parking(parking.plan, PowerSource::Dc, 100),
            result,
        )
        .is_none()
        {
            parking.restore(platform, result);
            return None;
        }
        parking.dc = Some(dc);
        match record(platform.active_plan(), result) {
            Some(plan) if plan == parking.plan => {}
            plan => {
                if plan.is_some() {
                    result
                        .warnings
                        .push("Active power plan changed during boost".into());
                }
                parking.restore(platform, result);
                return None;
            }
        }
        if record(platform.activate_plan(parking.plan), result).is_none() {
            parking.restore(platform, result);
            return None;
        }
        Some(parking)
    }

    fn restore(self, platform: &mut dyn Platform, result: &mut BoostResult) {
        let mut wrote = false;
        for (source, original) in [(PowerSource::Ac, self.ac), (PowerSource::Dc, self.dc)] {
            if let Some(value) = original {
                wrote |= record(platform.write_parking(self.plan, source, value), result).is_some();
            }
        }
        // Refresh the restored settings without switching away from a plan the user selected.
        if wrote && record(platform.active_plan(), result) == Some(self.plan) {
            record(platform.activate_plan(self.plan), result);
        }
    }
}

fn record<T>(operation: Result<T, String>, result: &mut BoostResult) -> Option<T> {
    match operation {
        Ok(value) => Some(value),
        Err(warning) => {
            result.warnings.push(warning);
            None
        }
    }
}

#[derive(Default)]
pub(super) struct AppBoost {
    platform: Option<Box<dyn Platform>>,
    priority: Option<RestorePriority>,
    process_policy: Option<Box<dyn ProcessChange>>,
    timer: bool,
    parking: Option<Parking>,
}

impl AppBoost {
    #[cfg(windows)]
    pub(super) fn win32() -> Self {
        Self {
            platform: Some(Box::new(win32::Win32)),
            priority: None,
            process_policy: None,
            timer: false,
            parking: None,
        }
    }

    fn active(&self) -> bool {
        self.priority.is_some()
            || self.process_policy.is_some()
            || self.timer
            || self.parking.is_some()
    }

    #[cfg(test)]
    pub(super) fn apply(&mut self, pid: u32, options: &AppBoostOptions) -> BoostResult {
        self.apply_target(pid, None, options, None)
    }

    pub(super) fn apply_target(
        &mut self,
        pid: u32,
        exe: Option<&str>,
        options: &AppBoostOptions,
        topology: Option<&CpuTopologyInfo>,
    ) -> BoostResult {
        let mut result = BoostResult::default();
        if self.active()
            || process_opt::protected(pid, exe.unwrap_or_default())
            || !(options.any_enabled() || process_opt::wants_process_policy(options))
        {
            return result;
        }
        let Some(platform) = self.platform.as_deref_mut() else {
            return result;
        };
        if !platform.is_foreground(pid) {
            return result;
        }
        if options.process_priority != AppProcessPriority::Unchanged {
            self.priority = record(
                platform.boost_priority(pid, options.process_priority),
                &mut result,
            );
        }
        if process_opt::wants_process_policy(options) {
            let (change, warnings) = platform.process_policy(pid, exe, options, topology);
            self.process_policy = change;
            result.warnings.extend(warnings);
        }
        // timeBeginPeriod requests a resolution for the daemon on Windows 11.
        if options.high_precision_timer {
            self.timer = record(platform.set_timer(true), &mut result).is_some();
        }
        if options.disable_core_parking {
            self.parking = Parking::apply(platform, &mut result);
        }
        result.changed = self.active();
        result
    }

    pub(super) fn release(&mut self) -> BoostResult {
        let mut result = BoostResult {
            changed: self.active(),
            ..BoostResult::default()
        };
        if let Some(mut change) = self.process_policy.take() {
            result.warnings.extend(change.restore());
        }
        if let Some(restore) = self.priority.take() {
            record(restore(), &mut result);
        }
        if let Some(platform) = self.platform.as_deref_mut() {
            if std::mem::take(&mut self.timer) {
                record(platform.set_timer(false), &mut result);
            }
            if let Some(parking) = self.parking.take() {
                parking.restore(platform, &mut result);
            }
        }
        result
    }
}

impl Drop for AppBoost {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(windows)]
mod win32 {
    use super::*;
    use std::{io, ptr::null_mut};
    use windows_sys::{
        Win32::{
            Foundation::{LocalFree, STILL_ACTIVE},
            Media::{timeBeginPeriod, timeEndPeriod},
            System::{
                Power::{
                    PowerGetActiveScheme, PowerReadACValueIndex, PowerReadDCValueIndex,
                    PowerSetActiveScheme, PowerWriteACValueIndex, PowerWriteDCValueIndex,
                },
                Threading::{
                    ABOVE_NORMAL_PRIORITY_CLASS, GetExitCodeProcess, GetPriorityClass,
                    HIGH_PRIORITY_CLASS, PROCESS_SET_INFORMATION, SetPriorityClass,
                },
            },
        },
        core::GUID,
    };

    const PROCESSOR: GUID = GUID::from_u128(0x54533251_82be_4824_96c1_47b60b740d00);
    const CPMINCORES: GUID = GUID::from_u128(0x0cc5b647_c1df_4637_891a_dec35c318583);

    pub(super) struct Win32;

    struct Process {
        handle: process_opt::win32::Handle,
    }

    impl Process {
        fn set_priority(&self, class: u32) -> Result<(), String> {
            if unsafe { SetPriorityClass(self.handle.0, class) } == 0 {
                return Err(last_error("SetPriorityClass"));
            }
            Ok(())
        }

        fn restore_priority(&self, class: u32) -> Result<(), String> {
            let mut exit_code = 0;
            if unsafe { GetExitCodeProcess(self.handle.0, &mut exit_code) } != 0
                && exit_code != STILL_ACTIVE as u32
            {
                return Ok(());
            }
            self.set_priority(class)
        }
    }

    fn last_error(operation: &str) -> String {
        format!("{operation} failed: {}", io::Error::last_os_error())
    }

    fn status(operation: &str, code: u32) -> Result<(), String> {
        if code != 0 {
            return Err(format!("{operation} failed with code {code}"));
        }
        Ok(())
    }

    impl Platform for Win32 {
        fn is_foreground(&self, pid: u32) -> bool {
            crate::events::foreground_pid() == Some(pid)
        }

        fn boost_priority(
            &mut self,
            pid: u32,
            priority: AppProcessPriority,
        ) -> Result<RestorePriority, String> {
            let class = match priority {
                AppProcessPriority::AboveNormal => ABOVE_NORMAL_PRIORITY_CLASS,
                AppProcessPriority::High => HIGH_PRIORITY_CLASS,
                AppProcessPriority::Unchanged => unreachable!("priority boost is disabled"),
            };
            let handle = process_opt::win32::open_target(pid, None, true, PROCESS_SET_INFORMATION)?;
            let process = Process { handle };
            let original = unsafe { GetPriorityClass(process.handle.0) };
            if original == 0 {
                return Err(last_error("GetPriorityClass"));
            }
            // Some Windows jobs silently ignore SetPriorityClass. Verify the applied class.
            process.set_priority(class)?;
            let actual = unsafe { GetPriorityClass(process.handle.0) };
            if actual != class {
                let mut warning = if actual == 0 {
                    last_error("GetPriorityClass")
                } else {
                    format!("Windows kept priority class {actual:#x} after requesting {class:#x}")
                };
                if actual != original
                    && let Err(err) = process.set_priority(original)
                {
                    warning.push_str(&format!(". Priority rollback failed: {err}"));
                }
                return Err(warning);
            }
            Ok(Box::new(move || process.restore_priority(original)))
        }

        fn process_policy(
            &mut self,
            pid: u32,
            exe: Option<&str>,
            options: &AppBoostOptions,
            topology: Option<&CpuTopologyInfo>,
        ) -> (Option<Box<dyn ProcessChange>>, Vec<String>) {
            process_opt::win32::foreground_policy(pid, exe, options, topology)
        }

        fn set_timer(&mut self, enabled: bool) -> Result<(), String> {
            if enabled {
                status("timeBeginPeriod", unsafe { timeBeginPeriod(1) })
            } else {
                status("timeEndPeriod", unsafe { timeEndPeriod(1) })
            }
        }

        fn active_plan(&mut self) -> Result<u128, String> {
            let mut plan = null_mut();
            status("PowerGetActiveScheme", unsafe {
                PowerGetActiveScheme(null_mut(), &mut plan)
            })?;
            if plan.is_null() {
                return Err("PowerGetActiveScheme returned no plan".into());
            }
            let guid = unsafe { *plan };
            unsafe { LocalFree(plan.cast()) };
            Ok((u128::from(guid.data1) << 96)
                | (u128::from(guid.data2) << 80)
                | (u128::from(guid.data3) << 64)
                | u128::from(u64::from_be_bytes(guid.data4)))
        }

        fn read_parking(&mut self, plan: u128, source: PowerSource) -> Result<u32, String> {
            let mut value = 0;
            let read = match source {
                PowerSource::Ac => PowerReadACValueIndex,
                PowerSource::Dc => PowerReadDCValueIndex,
            };
            status(&format!("Read {source:?} core parking"), unsafe {
                read(
                    null_mut(),
                    &GUID::from_u128(plan),
                    &PROCESSOR,
                    &CPMINCORES,
                    &mut value,
                )
            })?;
            Ok(value)
        }

        fn write_parking(
            &mut self,
            plan: u128,
            source: PowerSource,
            value: u32,
        ) -> Result<(), String> {
            let write = match source {
                PowerSource::Ac => PowerWriteACValueIndex,
                PowerSource::Dc => PowerWriteDCValueIndex,
            };
            status(&format!("Write {source:?} core parking"), unsafe {
                write(
                    null_mut(),
                    &GUID::from_u128(plan),
                    &PROCESSOR,
                    &CPMINCORES,
                    value,
                )
            })
        }

        fn activate_plan(&mut self, plan: u128) -> Result<(), String> {
            status("PowerSetActiveScheme", unsafe {
                PowerSetActiveScheme(null_mut(), &GUID::from_u128(plan))
            })
        }
    }
}
