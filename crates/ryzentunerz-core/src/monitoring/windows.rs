use super::{CpuTimes, compute_clock_stats};
use std::{
    collections::HashMap,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::FILETIME,
        System::{
            Performance::*,
            Power::{
                CallNtPowerInformation, GetSystemPowerStatus, ProcessorInformation,
                SYSTEM_POWER_STATUS,
            },
            Threading::GetSystemTimes,
        },
    },
    core::w,
};

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ProcessorPowerInfo {
    number: u32,
    max_mhz: u32,
    current_mhz: u32,
    mhz_limit: u32,
    max_idle_state: u32,
    current_idle_state: u32,
}

pub(super) fn processor_power_mhz() -> Option<(f32, f32, f32)> {
    let count = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .max(1);
    let mut buf = vec![ProcessorPowerInfo::default(); count];
    let bytes = u32::try_from(buf.len() * size_of::<ProcessorPowerInfo>()).ok()?;
    // SAFETY: Caller-allocated buffer matching Windows PROCESSOR_POWER_INFORMATION layout.
    let rc = unsafe {
        CallNtPowerInformation(
            ProcessorInformation,
            null(),
            0,
            buf.as_mut_ptr().cast(),
            bytes,
        )
    };
    if rc != 0 {
        return None;
    }
    let mut base_sum = 0.0_f32;
    let mut cur_sum = 0.0_f32;
    let mut cur_max = 0.0_f32;
    let mut cur_count = 0_usize;
    let mut base_count = 0_usize;
    for item in buf {
        if item.max_mhz > 0 {
            base_sum += item.max_mhz as f32;
            base_count += 1;
        }
        if item.current_mhz > 0 {
            let cur = item.current_mhz as f32;
            cur_sum += cur;
            cur_max = cur_max.max(cur);
            cur_count += 1;
        }
    }
    if base_count == 0 {
        return None;
    }
    let base_mhz = base_sum / base_count as f32;
    let avg_cur = if cur_count > 0 {
        cur_sum / cur_count as f32
    } else {
        0.0
    };
    Some((base_mhz, avg_cur, cur_max))
}

fn pdh_double_samples(query: PDH_HQUERY, counter: PDH_HCOUNTER) -> Option<Vec<(String, f64)>> {
    let mut bytes = 0;
    let mut count = 0;
    // PDH returns the item array followed by its UTF-16 instance names.
    // A process or instance may disappear between calls; retry only on the next sample.
    unsafe {
        if PdhCollectQueryData(query) != 0
            || PdhGetFormattedCounterArrayW(
                counter,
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
            counter,
            PDH_FMT_DOUBLE,
            &mut bytes,
            &mut count,
            items.as_mut_ptr(),
        ) != 0
        {
            return None;
        }
        let mut out = Vec::with_capacity(count as usize);
        for item in items.get(..count as usize)? {
            if item.szName.is_null()
                || !matches!(
                    item.FmtValue.CStatus,
                    PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA
                )
            {
                continue;
            }
            let value = item.FmtValue.Anonymous.doubleValue;
            if !value.is_finite() {
                continue;
            }
            let mut len = 0;
            while *item.szName.add(len) != 0 {
                len += 1;
            }
            let name = String::from_utf16_lossy(std::slice::from_raw_parts(item.szName, len));
            out.push((name, value));
        }
        Some(out)
    }
}

pub(super) struct CpuClockCounter {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
    base_mhz: f32,
}

// PDH queries are process handles, used exclusively via &mut self.
unsafe impl Send for CpuClockCounter {}
unsafe impl Sync for CpuClockCounter {}

impl Drop for CpuClockCounter {
    fn drop(&mut self) {
        unsafe {
            PdhCloseQuery(self.query);
        }
    }
}

impl CpuClockCounter {
    pub(super) fn new() -> Option<Self> {
        let base_mhz = processor_power_mhz()?.0;
        let mut query = null_mut();
        if unsafe { PdhOpenQueryW(null(), 0, &mut query) } != 0 {
            return None;
        }
        let mut clock = Self {
            query,
            counter: null_mut(),
            base_mhz,
        };
        let rc = unsafe {
            PdhAddEnglishCounterW(
                query,
                w!(r"\Processor Information(*)\% Processor Performance"),
                0,
                &mut clock.counter,
            )
        };
        if rc != 0 {
            return None;
        }
        unsafe {
            PdhCollectQueryData(clock.query);
        }
        Some(clock)
    }

    pub(super) fn sample(&mut self) -> Option<(f32, f32)> {
        if let Some(samples) = pdh_double_samples(self.query, self.counter)
            && let Some(clocks) = compute_clock_stats(
                samples.iter().map(|(name, v)| (name.as_str(), *v)),
                self.base_mhz,
            )
        {
            return Some(clocks);
        }
        processor_power_mhz().and_then(|(_, avg, peak)| (avg > 0.0).then_some((avg, peak)))
    }
}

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
        let samples = pdh_double_samples(self.query, self.counter)?;
        let mut engines = HashMap::<String, f64>::new();
        for (raw_name, usage) in samples {
            if usage < 0. {
                continue;
            }
            let name = raw_name.to_ascii_lowercase();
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
