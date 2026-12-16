use std::{
    ffi::c_void,
    io,
    mem::size_of,
    ptr::null,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    thread::{self, JoinHandle},
};

use windows_sys::{
    Win32::{
        Foundation::{ERROR_ACCESS_DENIED, ERROR_SUCCESS, SYSTEMTIME},
        System::{
            Diagnostics::Etw::{
                CONTROLTRACE_HANDLE, CloseTrace, ControlTraceW, EVENT_CONTROL_CODE_ENABLE_PROVIDER,
                EVENT_RECORD, EVENT_TRACE, EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_PROPERTIES,
                EVENT_TRACE_REAL_TIME_MODE, EnableTraceEx2, PEVENT_RECORD_CALLBACK,
                PROCESS_TRACE_MODE_EVENT_RECORD, PROCESS_TRACE_MODE_RAW_TIMESTAMP,
                PROCESS_TRACE_MODE_REAL_TIME, PROCESSTRACE_HANDLE, ProcessTrace, StartTraceW,
                TRACE_LEVEL_INFORMATION, WNODE_FLAG_TRACED_GUID, WNODE_HEADER,
            },
            Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
        },
        UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
    },
    core::GUID,
};

const CAPACITY: usize = 240;
const FPS_WINDOW_US: u64 = 1_000_000;
const STALE_US: u64 = 1_500_000;
const SESSION_NAME: &str = "RyzenTunerzOsdEtw";
const INVALID_PROCESSTRACE_HANDLE: u64 = u64::MAX;
const DXGI: GUID = GUID::from_u128(0xca11c036_0102_4a2d_a6ad_f03cfed5d3c9);
const D3D9: GUID = GUID::from_u128(0x783aca0a_790e_4d7f_8451_aa850511c6b9);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct FrameStats {
    pub fps: f32,
    pub frametime_ms: f32,
    pub low_1pct_fps: f32,
}

struct FrameStatsTracker {
    pid: u32,
    timestamps: [u64; CAPACITY],
    next: usize,
    len: usize,
}

impl Default for FrameStatsTracker {
    fn default() -> Self {
        Self {
            pid: 0,
            timestamps: [0; CAPACITY],
            next: 0,
            len: 0,
        }
    }
}

impl FrameStatsTracker {
    fn set_target(&mut self, pid: u32) {
        if self.pid != pid {
            self.pid = pid;
            self.len = 0;
            self.next = 0;
        }
    }

    fn recent(&self, offset: usize) -> u64 {
        self.timestamps[(self.next + CAPACITY - 1 - offset) % CAPACITY]
    }

    fn record(&mut self, pid: u32, timestamp: u64) {
        if pid == 0 || pid != self.pid {
            return;
        }
        if self.len != 0 {
            let previous = self.recent(0);
            if timestamp <= previous {
                return;
            }
            if timestamp - previous >= STALE_US {
                self.len = 0;
            }
        }
        self.timestamps[self.next] = timestamp;
        self.next = (self.next + 1) % CAPACITY;
        self.len = (self.len + 1).min(CAPACITY);
    }

    fn stats(&self, now: u64) -> Option<FrameStats> {
        if self.len < 2 {
            return None;
        }
        let latest = self.recent(0);
        if now.saturating_sub(latest) >= STALE_US {
            return None;
        }

        let cutoff = latest.saturating_sub(FPS_WINDOW_US);
        let mut window_intervals = 1;
        let count = (self.len - 1).div_ceil(100);
        let mut slowest = [0; (CAPACITY - 1).div_ceil(100)];
        let mut previous = latest;
        for offset in 1..self.len {
            let timestamp = self.recent(offset);
            if timestamp >= cutoff {
                window_intervals = offset;
            }
            let mut delta = previous - timestamp;
            for slow in &mut slowest[..count] {
                if delta > *slow {
                    std::mem::swap(slow, &mut delta);
                }
            }
            previous = timestamp;
        }

        let span = latest - self.recent(window_intervals);
        let slowest_total: f64 = slowest[..count].iter().map(|&delta| delta as f64).sum();
        Some(FrameStats {
            fps: (window_intervals as f64 * 1_000_000.0 / span as f64) as f32,
            frametime_ms: (latest - self.recent(1)) as f32 / 1000.0,
            low_1pct_fps: (count as f64 * 1_000_000.0 / slowest_total) as f32,
        })
    }
}

#[derive(Default)]
struct CaptureState {
    tracker: FrameStatsTracker,
    target_since: u64,
}

pub(super) struct FrameCapture {
    target_pid: AtomicU32,
    own_pid: u32,
    qpc_frequency: u64,
    state: Mutex<CaptureState>,
}

impl FrameCapture {
    fn new() -> io::Result<Self> {
        let mut frequency = 0;
        if unsafe { QueryPerformanceFrequency(&mut frequency) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            target_pid: AtomicU32::new(0),
            own_pid: std::process::id(),
            qpc_frequency: frequency as u64,
            state: Mutex::default(),
        })
    }

    fn to_micros(&self, counter: i64) -> u64 {
        (counter.max(0) as u128 * 1_000_000 / u128::from(self.qpc_frequency)) as u64
    }

    pub(super) fn select_target(&self, foreground_pid: Option<u32>) {
        let pid = foreground_pid
            .filter(|&pid| pid != 0 && pid != self.own_pid)
            .unwrap_or_else(|| {
                let mut pid = 0;
                unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut pid) };
                if pid == self.own_pid { 0 } else { pid }
            });
        if pid == self.target_pid.load(Ordering::Relaxed) {
            return;
        }
        let mut state = self.state.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(now) = self.now_micros() {
            state.tracker.set_target(pid);
            // ProcessTrace can deliver buffered events that predate the foreground change.
            state.target_since = now;
            self.target_pid.store(pid, Ordering::Relaxed);
        }
    }

    pub(super) fn stats(&self) -> Option<FrameStats> {
        let now = self.now_micros()?;
        self.state
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .tracker
            .stats(now)
    }

    fn now_micros(&self) -> Option<u64> {
        let mut counter = 0;
        (unsafe { QueryPerformanceCounter(&mut counter) } != 0).then(|| self.to_micros(counter))
    }
}

unsafe extern "system" fn on_event(record: *mut EVENT_RECORD) {
    // OpenTraceW attaches this context to each record. The session keeps its Arc until
    // after CloseTrace and the ProcessTrace thread has exited.
    let record = unsafe { &*record };
    let capture = unsafe { &*record.UserContext.cast::<FrameCapture>() };
    let header = &record.EventHeader;
    let pid = header.ProcessId;
    if pid == 0 || pid != capture.target_pid.load(Ordering::Relaxed) {
        return;
    }
    let present_start = match header.EventDescriptor.Id {
        42 | 55 => same_provider(&header.ProviderId, &DXGI),
        1 => same_provider(&header.ProviderId, &D3D9),
        _ => false,
    };
    if present_start {
        let timestamp = capture.to_micros(header.TimeStamp);
        let mut state = capture.state.lock().unwrap_or_else(|err| err.into_inner());
        if timestamp >= state.target_since {
            state.tracker.record(pid, timestamp);
        }
    }
}

fn same_provider(left: &GUID, right: &GUID) -> bool {
    left.data1 == right.data1
        && left.data2 == right.data2
        && left.data3 == right.data3
        && left.data4 == right.data4
}

#[repr(C)]
struct TraceProperties {
    properties: EVENT_TRACE_PROPERTIES,
    logger_name: [u16; 32],
}

impl TraceProperties {
    fn new() -> Self {
        Self {
            properties: EVENT_TRACE_PROPERTIES {
                Wnode: WNODE_HEADER {
                    BufferSize: size_of::<Self>() as u32,
                    ClientContext: 1, // QPC, matching PROCESS_TRACE_MODE_RAW_TIMESTAMP.
                    Flags: WNODE_FLAG_TRACED_GUID,
                    ..Default::default()
                },
                BufferSize: 64,
                LogFileMode: EVENT_TRACE_REAL_TIME_MODE,
                FlushTimer: 1,
                LoggerNameOffset: size_of::<EVENT_TRACE_PROPERTIES>() as u32,
                ..Default::default()
            },
            logger_name: [0; 32],
        }
    }

    fn as_mut_ptr(&mut self) -> *mut EVENT_TRACE_PROPERTIES {
        // ETW can write the logger name into the storage after the properties header.
        (self as *mut Self).cast()
    }
}

// windows-sys gates OpenTraceW and these layouts behind Win32_System_Time.
// Mirror the ABI here while keeping the crate's existing feature set.
#[repr(C)]
struct TimeZoneInformation {
    bias: i32,
    standard_name: [u16; 32],
    standard_date: SYSTEMTIME,
    standard_bias: i32,
    daylight_name: [u16; 32],
    daylight_date: SYSTEMTIME,
    daylight_bias: i32,
}

#[repr(C)]
struct TraceLogfileHeader {
    buffer_size: u32,
    version: u32,
    provider_version: u32,
    number_of_processors: u32,
    end_time: i64,
    timer_resolution: u32,
    maximum_file_size: u32,
    log_file_mode: u32,
    buffers_written: u32,
    log_instance_guid: GUID,
    logger_name: *mut u16,
    logfile_name: *mut u16,
    time_zone: TimeZoneInformation,
    boot_time: i64,
    perf_freq: i64,
    start_time: i64,
    reserved_flags: u32,
    buffers_lost: u32,
}

#[repr(C)]
struct EventTraceLogfile {
    logfile_name: *mut u16,
    logger_name: *mut u16,
    current_time: i64,
    buffers_read: u32,
    process_trace_mode: u32,
    current_event: EVENT_TRACE,
    logfile_header: TraceLogfileHeader,
    buffer_callback: Option<unsafe extern "system" fn(*mut Self) -> u32>,
    buffer_size: u32,
    filled: u32,
    events_lost: u32,
    event_record_callback: PEVENT_RECORD_CALLBACK,
    is_kernel_trace: u32,
    context: *mut c_void,
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenTraceW(logfile: *mut EventTraceLogfile) -> PROCESSTRACE_HANDLE;
}

pub(super) struct EtwFpsSession {
    controller: CONTROLTRACE_HANDLE,
    trace: Option<PROCESSTRACE_HANDLE>,
    worker: Option<JoinHandle<()>>,
    capture: Arc<FrameCapture>,
}

impl EtwFpsSession {
    pub(super) fn start() -> Result<Self, String> {
        Self::open().map_err(|err| {
            if err.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) {
                "Run as Administrator for live ETW FPS capture".into()
            } else {
                format!("Live ETW FPS capture unavailable: {err}")
            }
        })
    }

    fn open() -> io::Result<Self> {
        let capture = Arc::new(FrameCapture::new()?);
        let mut logger_name: Vec<u16> = SESSION_NAME.encode_utf16().chain([0]).collect();
        unsafe {
            ControlTraceW(
                CONTROLTRACE_HANDLE { Value: 0 },
                logger_name.as_ptr(),
                TraceProperties::new().as_mut_ptr(),
                EVENT_TRACE_CONTROL_STOP,
            );
        }
        let mut controller = CONTROLTRACE_HANDLE { Value: 0 };
        let error = unsafe {
            StartTraceW(
                &mut controller,
                logger_name.as_ptr(),
                TraceProperties::new().as_mut_ptr(),
            )
        };
        check(error)?;
        let mut session = Self {
            controller,
            trace: None,
            worker: None,
            capture,
        };

        // The native layout is zero-initializable and OpenTrace fills the output fields.
        let mut logfile: EventTraceLogfile = unsafe { std::mem::zeroed() };
        logfile.logger_name = logger_name.as_mut_ptr();
        logfile.process_trace_mode = PROCESS_TRACE_MODE_REAL_TIME
            | PROCESS_TRACE_MODE_EVENT_RECORD
            | PROCESS_TRACE_MODE_RAW_TIMESTAMP;
        logfile.event_record_callback = Some(on_event);
        logfile.context = Arc::as_ptr(&session.capture).cast_mut().cast();
        let trace = unsafe { OpenTraceW(&mut logfile) };
        if trace.Value == INVALID_PROCESSTRACE_HANDLE {
            return Err(io::Error::last_os_error());
        }
        session.trace = Some(trace);

        for provider in [DXGI, D3D9] {
            let error = unsafe {
                EnableTraceEx2(
                    controller,
                    &provider,
                    EVENT_CONTROL_CODE_ENABLE_PROVIDER,
                    TRACE_LEVEL_INFORMATION as u8,
                    0,
                    0,
                    0,
                    null(),
                )
            };
            check(error)?;
        }

        session.worker = Some(
            thread::Builder::new()
                .name("ryzentunerz-osd-etw".into())
                .spawn(move || unsafe {
                    ProcessTrace(&trace, 1, null(), null());
                })?,
        );
        Ok(session)
    }

    pub(super) fn is_running(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
    }

    pub(super) fn capture(&self) -> Arc<FrameCapture> {
        Arc::clone(&self.capture)
    }
}

impl Drop for EtwFpsSession {
    fn drop(&mut self) {
        unsafe {
            ControlTraceW(
                self.controller,
                null(),
                TraceProperties::new().as_mut_ptr(),
                EVENT_TRACE_CONTROL_STOP,
            );
            if let Some(trace) = self.trace {
                CloseTrace(trace);
            }
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn check(error: u32) -> io::Result<()> {
    if error == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(error as i32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(value: f32, expected: f32) {
        assert!((value - expected).abs() < 0.001, "{value} != {expected}");
    }

    #[test]
    fn counts_intervals_in_the_latest_second_and_keeps_the_latest_frametime() {
        let mut tracker = FrameStatsTracker::default();
        tracker.set_target(1);
        for timestamp in [0, 100_000, 800_000, 1_200_000, 1_650_000, 1_800_000] {
            tracker.record(1, timestamp);
        }
        let stats = tracker.stats(1_800_000).unwrap();
        assert_close(stats.fps, 3.0);
        assert_close(stats.frametime_ms, 150.0);
        assert_close(stats.low_1pct_fps, 1.0 / 0.7);
    }

    #[test]
    fn ring_evicts_old_frames_and_averages_the_slowest_one_percent() {
        let mut tracker = FrameStatsTracker::default();
        tracker.set_target(1);
        tracker.record(1, 0);
        let mut timestamp = 90_000;
        tracker.record(1, timestamp);
        for index in 0..CAPACITY - 1 {
            timestamp += match index {
                5 => 30_000,
                8 => 40_000,
                10 => 50_000,
                _ => 10_000,
            };
            tracker.record(1, timestamp);
        }
        assert_eq!(tracker.len, CAPACITY);
        let stats = tracker.stats(timestamp).unwrap();
        assert_close(stats.fps, 100.0);
        assert_close(stats.frametime_ms, 10.0);
        assert_close(stats.low_1pct_fps, 25.0);
    }

    #[test]
    fn ignores_other_processes_and_resets_for_new_targets_or_long_gaps() {
        let mut tracker = FrameStatsTracker::default();
        assert_eq!(tracker.stats(0), None);
        tracker.record(0, 1);
        assert_eq!(tracker.len, 0);
        tracker.set_target(7);
        tracker.record(7, 10_000);
        tracker.record(7, 10_000);
        tracker.record(7, 5_000);
        tracker.record(8, 15_000);
        assert_eq!(tracker.stats(15_000), None);
        tracker.record(7, 20_000);
        assert!(tracker.stats(20_000 + STALE_US - 1).is_some());
        assert_eq!(tracker.stats(20_000 + STALE_US), None);
        tracker.record(7, 20_000 + STALE_US);
        assert_eq!(tracker.stats(20_000 + STALE_US), None);
        tracker.record(7, 30_000 + STALE_US);
        tracker.set_target(7);
        assert_close(tracker.stats(30_000 + STALE_US).unwrap().fps, 100.0);
        tracker.set_target(8);
        tracker.record(7, 40_000 + STALE_US);
        tracker.record(8, 40_000 + STALE_US);
        assert_eq!(tracker.stats(40_000 + STALE_US), None);
        tracker.record(8, 60_000 + STALE_US);
        assert_close(tracker.stats(60_000 + STALE_US).unwrap().fps, 50.0);
    }
}
