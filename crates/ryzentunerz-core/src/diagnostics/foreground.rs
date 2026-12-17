use super::percent;
use std::time::Instant;
use windows_sys::Win32::{
    Foundation::{CloseHandle, FILETIME},
    System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
};

#[derive(Default)]
pub(crate) struct ForegroundCpuSampler(Option<ProcessTimes>);

struct ProcessTimes {
    pid: u32,
    created: u64,
    cpu_ticks: u64,
    sampled_at: Instant,
}

impl ForegroundCpuSampler {
    pub fn sample(&mut self, pid: Option<u32>, logical_cores: u32) -> Option<f32> {
        let current = pid.and_then(process_times);
        let previous = std::mem::replace(&mut self.0, current);
        let (current, previous) = (self.0.as_ref()?, previous?);
        if (current.pid, current.created) != (previous.pid, previous.created) || logical_cores == 0
        {
            return None;
        }
        let elapsed = current.sampled_at.duration_since(previous.sampled_at);
        if elapsed < std::time::Duration::from_millis(50) {
            self.0 = Some(previous);
            return None;
        }
        let seconds = current.cpu_ticks.checked_sub(previous.cpu_ticks)? as f32 / 10_000_000.;
        percent(100. * seconds / elapsed.as_secs_f32() / logical_cores as f32)
    }
}

fn process_times(pid: u32) -> Option<ProcessTimes> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return None;
    }
    let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
    let success =
        unsafe { GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) } != 0;
    unsafe { CloseHandle(process) };
    let ticks =
        |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    success.then(|| ProcessTimes {
        pid,
        created: ticks(created),
        cpu_ticks: ticks(kernel) + ticks(user),
        sampled_at: Instant::now(),
    })
}
