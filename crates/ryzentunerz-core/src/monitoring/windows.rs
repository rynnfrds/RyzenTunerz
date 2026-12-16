use super::CpuTimes;
use std::{
    collections::HashMap,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::FILETIME,
        System::{
            Performance::*,
            Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS},
            Threading::GetSystemTimes,
        },
    },
    core::w,
};

pub(super) fn cpu_times() -> Option<CpuTimes> {
    let [mut idle, mut kernel, mut user] = [FILETIME::default(); 3];
    let ticks = |v: FILETIME| (u64::from(v.dwHighDateTime) << 32) | u64::from(v.dwLowDateTime);
    (unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } != 0).then(|| CpuTimes {
        idle: ticks(idle),
        kernel: ticks(kernel),
        user: ticks(user),
    })
}

pub(super) fn power() -> Option<(bool, Option<u8>)> {
    let mut status = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
        return None;
    }
    let percent = status.BatteryLifePercent;
    Some((
        status.ACLineStatus == 1,
        (percent <= 100 && status.BatteryFlag & 128 == 0).then_some(percent),
    ))
}

pub(super) struct GpuCounter {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
    luids: Vec<String>,
}

// PDH queries are process handles, used exclusively via &mut self.
unsafe impl Send for GpuCounter {}
unsafe impl Sync for GpuCounter {}

impl Drop for GpuCounter {
    fn drop(&mut self) {
        unsafe {
            PdhCloseQuery(self.query);
        }
    }
}

impl GpuCounter {
    pub(super) fn new() -> Option<Self> {
        let luids = crate::hardware::discrete_luids();
        if luids.is_empty() {
            return None;
        }
        let mut query = null_mut();
        if unsafe { PdhOpenQueryW(null(), 0, &mut query) } != 0 {
            return None;
        }
        let mut gpu = Self {
            query,
            counter: null_mut(),
            luids,
        };
        let rc = unsafe {
            PdhAddEnglishCounterW(
                query,
                w!(r"\GPU Engine(*)\Utilization Percentage"),
                0,
                &mut gpu.counter,
            )
        };
        (rc == 0).then_some(gpu)
    }

    pub(super) fn sample(&mut self) -> Option<f32> {
        let mut bytes = 0;
        let mut count = 0;
        // PDH returns the item array followed by its UTF-16 instance names.
        // A process may disappear between calls. Retry only on the next sample.
        unsafe {
            if PdhCollectQueryData(self.query) != 0
                || PdhGetFormattedCounterArrayW(
                    self.counter,
                    PDH_FMT_DOUBLE,
                    &mut bytes,
                    &mut count,
                    null_mut(),
                ) != PDH_MORE_DATA
                || bytes == 0
                || bytes > 16 * 1024 * 1024
            {
                return None;
            }
            let mut items = vec![
                PDH_FMT_COUNTERVALUE_ITEM_W::default();
                (bytes as usize).div_ceil(size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>())
            ];
            if PdhGetFormattedCounterArrayW(
                self.counter,
                PDH_FMT_DOUBLE,
                &mut bytes,
                &mut count,
                items.as_mut_ptr(),
            ) != 0
            {
                return None;
            }
            let mut engines = HashMap::<String, f64>::new();
            for item in items.get(..count as usize)? {
                if item.szName.is_null()
                    || !matches!(
                        item.FmtValue.CStatus,
                        PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA
                    )
                {
                    continue;
                }
                let usage = item.FmtValue.Anonymous.doubleValue;
                if !usage.is_finite() || usage < 0. {
                    continue;
                }
                let mut len = 0;
                while *item.szName.add(len) != 0 {
                    len += 1;
                }
                let name = String::from_utf16_lossy(std::slice::from_raw_parts(item.szName, len))
                    .to_ascii_lowercase();
                let Some((_, engine)) = name.split_once("_luid_") else {
                    continue;
                };
                if self.luids.iter().any(|id| name.contains(id)) {
                    *engines.entry(engine.to_owned()).or_default() += usage;
                }
            }
            // Sum processes sharing an engine, then use the busiest dGPU engine.
            engines
                .into_values()
                .reduce(f64::max)
                .map(|v| v.min(100.) as f32)
        }
    }
}
