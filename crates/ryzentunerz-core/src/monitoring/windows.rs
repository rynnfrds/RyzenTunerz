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
            SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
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

struct PdhCounter {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
}

// Queries have no thread affinity and sampling requires exclusive access.
unsafe impl Send for PdhCounter {}
unsafe impl Sync for PdhCounter {}

impl Drop for PdhCounter {
    fn drop(&mut self) {
        unsafe { PdhCloseQuery(self.query) };
    }
}

impl PdhCounter {
    fn new(path: windows_sys::core::PCWSTR) -> Option<Self> {
        let mut query = null_mut();
        if unsafe { PdhOpenQueryW(null(), 0, &mut query) } != 0 {
            return None;
        }
        let mut handle = Self {
            query,
            counter: null_mut(),
        };
        if unsafe { PdhAddEnglishCounterW(query, path, 0, &mut handle.counter) } != 0 {
            return None;
        }
        unsafe { PdhCollectQueryData(query) };
        Some(handle)
    }

    fn sample(&mut self) -> Option<Vec<(String, f64)>> {
        pdh_double_samples(self.query, self.counter)
    }
}

pub(super) struct CpuClockCounter {
    counter: PdhCounter,
    base_mhz: f32,
}

impl CpuClockCounter {
    pub(super) fn new() -> Option<Self> {
        Some(Self {
            base_mhz: processor_power_mhz()?.0,
            counter: PdhCounter::new(w!(r"\Processor Information(*)\% Processor Performance"))?,
        })
    }

    pub(super) fn sample(&mut self) -> Option<(f32, f32)> {
        if let Some(samples) = self.counter.sample()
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

pub(super) struct CpuUtilCounter(PdhCounter);

impl CpuUtilCounter {
    pub(super) fn new() -> Option<Self> {
        PdhCounter::new(w!(r"\Processor Information(*)\% Processor Utility"))
            .or_else(|| PdhCounter::new(w!(r"\Processor(*)\% Processor Time")))
            .map(Self)
    }

    pub(super) fn sample(&mut self) -> Vec<f32> {
        let Some(samples) = self.0.sample() else {
            return Vec::new();
        };
        let mut cores = samples
            .into_iter()
            .filter_map(|(name, usage)| {
                let (group, core) = name.split_once(',').unwrap_or(("0", &name));
                let id = (group.parse::<u32>().ok()?, core.parse::<u32>().ok()?);
                (usage >= 0.).then_some((id, usage.min(100.) as f32))
            })
            .collect::<Vec<_>>();
        cores.sort_unstable_by_key(|&(id, _)| id);
        cores.into_iter().map(|(_, usage)| usage).collect()
    }
}

pub(super) fn memory_status() -> Option<(u64, u64, f32)> {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
        return None;
    }
    let used = status.ullTotalPhys.checked_sub(status.ullAvailPhys)?;
    Some((
        used / 1_048_576,
        status.ullAvailPhys / 1_048_576,
        status.dwMemoryLoad as f32,
    ))
}

pub(super) struct GpuCounter {
    counter: PdhCounter,
    igpu_luids: Vec<String>,
    dgpu_luids: Vec<String>,
}

impl GpuCounter {
    pub(super) fn new() -> Option<Self> {
        let igpu_luids = crate::hardware::integrated_luids();
        let dgpu_luids = crate::hardware::discrete_luids();
        if igpu_luids.is_empty() && dgpu_luids.is_empty() {
            return None;
        }
        Some(Self {
            counter: PdhCounter::new(w!(r"\GPU Engine(*)\Utilization Percentage"))?,
            igpu_luids,
            dgpu_luids,
        })
    }

    pub(super) fn sample(&mut self) -> (Option<f32>, Option<f32>) {
        let Some(samples) = self.counter.sample() else {
            return (None, None);
        };
        let mut integrated = HashMap::<String, f64>::new();
        let mut discrete = HashMap::<String, f64>::new();
        for (raw_name, usage) in samples {
            if usage < 0. {
                continue;
            }
            let name = raw_name.to_ascii_lowercase();
            let Some((_, engine)) = name.split_once("_luid_") else {
                continue;
            };
            let counters = if self.igpu_luids.iter().any(|id| name.contains(id)) {
                &mut integrated
            } else if self.dgpu_luids.iter().any(|id| name.contains(id)) {
                &mut discrete
            } else {
                continue;
            };
            *counters.entry(engine.to_owned()).or_default() += usage;
        }
        // Sum per-process utilization for each engine, then take the busiest engine.
        let busiest = |engines: HashMap<String, f64>| {
            engines
                .into_values()
                .reduce(f64::max)
                .map(|v| v.min(100.) as f32)
        };
        (busiest(integrated), busiest(discrete))
    }
}
