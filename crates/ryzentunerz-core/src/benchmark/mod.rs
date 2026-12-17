mod etw_capture;
mod presentmon;

use crate::{config, events};
use ryzentunerz_common::{
    BenchmarkCaptureBackend, BenchmarkConfig, BenchmarkMetadata, BenchmarkMetrics, BenchmarkPhase,
    BenchmarkRecord, BenchmarkSessionState, TelemetrySnapshot,
};
use std::{
    fs,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::WAIT_TIMEOUT,
    System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
};

pub(crate) use presentmon::discover as discover_presentmon;
pub(crate) const MAX_FRAMES: usize = 1_000_000;
const MAX_HISTORY: usize = 50;
const SAMPLE_INTERVAL: Duration = Duration::from_millis(250);
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const MOCK_INTERVAL: Duration = Duration::from_millis(10);
const MOCK_TICKS: u32 = 4;

pub(crate) struct Target(OwnedHandle);

impl Target {
    pub(crate) fn open(pid: u32) -> Result<Self, String> {
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        if handle.is_null() {
            return Err(format!(
                "Cannot track process {pid}: {}",
                std::io::Error::last_os_error()
            ));
        }
        let target = Self(unsafe { OwnedHandle::from_raw_handle(handle) });
        if !target.alive() {
            return Err(format!("Process {pid} has exited"));
        }
        Ok(target)
    }

    pub(crate) fn alive(&self) -> bool {
        unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) == WAIT_TIMEOUT }
    }
}

pub(crate) fn resolve_target(cfg: &mut BenchmarkConfig, mock: bool) -> Result<(), String> {
    if mock {
        return Ok(());
    }
    let (pid, name) = if let Some(pid) = cfg.target_pid {
        let (name, _) =
            events::process_image(pid).ok_or_else(|| format!("Cannot identify process {pid}"))?;
        (pid, name)
    } else if cfg.target_exe.trim().is_empty() {
        return Err("Select a running benchmark target".into());
    } else {
        let requested = cfg.target_exe.trim();
        let basename = Path::new(requested)
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("Invalid benchmark executable name")?;
        let mut candidates = crate::process_opt::win32::process_snapshot()
            .into_iter()
            .filter(|(_, name)| name.eq_ignore_ascii_case(basename))
            .filter(|(pid, _)| {
                requested == basename
                    || events::process_image(*pid)
                        .is_some_and(|(_, path)| path.eq_ignore_ascii_case(requested))
            });
        let target = candidates.next().ok_or("Benchmark target is not running")?;
        if candidates.next().is_some() {
            return Err("Multiple matching processes are running. Select a PID.".into());
        }
        target
    };
    if pid == std::process::id() {
        return Err("Select a target outside the RyzenTunerz core process".into());
    }
    cfg.target_pid = Some(pid);
    cfg.target_exe = name;
    Ok(())
}

#[derive(Clone, Copy)]
struct Frame {
    ms: f32,
    gpu_busy_ms: Option<f32>,
}

impl Frame {
    fn new(ms: f32, gpu_busy_ms: Option<f32>) -> Option<Self> {
        (ms.is_finite() && ms >= 0.001).then_some(Self {
            ms,
            gpu_busy_ms: gpu_busy_ms.filter(|&busy| busy.is_finite() && busy >= 0.0),
        })
    }
}

#[derive(Default)]
struct Samples {
    sum: f64,
    peak: Option<f32>,
    count: u64,
}

impl Samples {
    fn push(&mut self, value: Option<f32>) {
        if let Some(value) = value.filter(|x| x.is_finite()) {
            self.sum += f64::from(value);
            self.peak = Some(self.peak.map_or(value, |peak| peak.max(value)));
            self.count += 1;
        }
    }

    fn avg(&self) -> Option<f32> {
        (self.count > 0).then(|| (self.sum / self.count as f64) as f32)
    }
}

#[derive(Default)]
struct Telemetry {
    power: Samples,
    cpu: Samples,
    gpu: Samples,
}

impl Telemetry {
    fn sample(&mut self, snap: &TelemetrySnapshot) {
        self.power.push(
            snap.socket_power_w
                .or(snap.fast_value_w)
                .or(snap.slow_value_w)
                .or(snap.stapm_value_w),
        );
        self.cpu.push(snap.tctl_temp_c);
        self.gpu.push(snap.dgpu_temp_c.or(snap.igpu_temp_c));
    }
}

fn metrics(frames: &[Frame], telemetry: &Telemetry) -> Option<BenchmarkMetrics> {
    if frames.is_empty() {
        return None;
    }
    let mut sorted = frames.iter().map(|frame| frame.ms).collect::<Vec<_>>();
    sorted.sort_unstable_by(f32::total_cmp);
    let count = sorted.len();
    let average_ms = sorted.iter().map(|&ms| f64::from(ms)).sum::<f64>() / count as f64;
    let stddev = (sorted
        .iter()
        .map(|&ms| (f64::from(ms) - average_ms).powi(2))
        .sum::<f64>()
        / count as f64)
        .sqrt();
    // Linear interpolation between the adjacent order statistics.
    let percentile = |percentile: f64| {
        let index = (count - 1) as f64 * percentile;
        let lo = sorted[index.floor() as usize];
        let hi = sorted[index.ceil() as usize];
        lo + (hi - lo) * index.fract() as f32
    };
    let low_fps = |divisor: usize| {
        let n = count.div_ceil(divisor);
        let total_ms = sorted[count - n..]
            .iter()
            .map(|&ms| f64::from(ms))
            .sum::<f64>();
        (1_000.0 * n as f64 / total_ms) as f32
    };
    let median = percentile(0.50);
    let threshold = (median * 2.).max(median + 12.);
    let avg_fps = (1_000.0 / average_ms) as f32;
    let avg_power_w = telemetry.power.avg();
    let sample_count = count.min(600);
    let frametime_samples_ms = (0..sample_count)
        .map(|i| frames[i * (count - 1) / (sample_count - 1).max(1)].ms)
        .collect();
    let mut busy = Samples::default();
    for frame in frames {
        busy.push(frame.gpu_busy_ms);
    }
    Some(BenchmarkMetrics {
        frame_count: count as u64,
        avg_fps,
        low_1pct_fps: low_fps(100),
        low_0_1pct_fps: (count >= 1_000).then(|| low_fps(1_000)),
        frametime_p50_ms: median,
        frametime_p95_ms: percentile(0.95),
        frametime_p99_ms: percentile(0.99),
        frametime_stddev_ms: stddev as f32,
        stutter_count: sorted.iter().filter(|&&ms| ms > threshold).count() as u32,
        stutter_definition: "frametime_ms > max(2.0 * p50_ms, p50_ms + 12.0)".into(),
        avg_power_w,
        peak_power_w: telemetry.power.peak,
        avg_cpu_temp_c: telemetry.cpu.avg(),
        peak_cpu_temp_c: telemetry.cpu.peak,
        avg_gpu_temp_c: telemetry.gpu.avg(),
        peak_gpu_temp_c: telemetry.gpu.peak,
        fps_per_watt: avg_power_w.filter(|&w| w > 0.0).map(|w| avg_fps / w),
        avg_gpu_busy_ms: busy.avg(),
        frametime_samples_ms,
    })
}

enum Capture {
    PresentMon(presentmon::Capture),
    Etw(etw_capture::Capture),
    Mock { ticks: u32, frame_time_scale: f32 },
}

impl Capture {
    fn backend(&self) -> BenchmarkCaptureBackend {
        match self {
            Self::PresentMon(_) => BenchmarkCaptureBackend::PresentMon,
            Self::Etw(_) => BenchmarkCaptureBackend::NativeEtw,
            Self::Mock { .. } => BenchmarkCaptureBackend::Mock,
        }
    }
}

struct Session {
    target: Option<Target>,
    capture: Capture,
    metadata: BenchmarkMetadata,
    started: Instant,
    end: Instant,
    next_poll: Instant,
    next_sample: Instant,
    frames: Vec<Frame>,
    telemetry: Telemetry,
    etw_flushed: bool,
}

#[derive(Default)]
pub(crate) struct Benchmarks {
    active: Option<Session>,
    pub(crate) state: BenchmarkSessionState,
    pub(crate) history: Vec<BenchmarkRecord>,
    path: Option<PathBuf>,
    sequence: u64,
}

impl Benchmarks {
    pub(crate) fn load(path: Option<&Path>) -> (Self, Option<String>) {
        let mut store = Self {
            path: path.map(|p| p.with_file_name("benchmarks.json")),
            ..Self::default()
        };
        let warning = store.path.as_ref().and_then(|path| {
            let content = match fs::read(path) {
                Ok(content) => content,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
                Err(err) => return Some(format!("Cannot read benchmark history: {err}")),
            };
            match serde_json::from_slice::<Vec<BenchmarkRecord>>(&content) {
                Ok(mut history) => {
                    history.truncate(MAX_HISTORY);
                    store.history = history;
                    None
                }
                Err(err) => Some(format!("Cannot decode benchmark history: {err}")),
            }
        });
        (store, warning)
    }

    pub(crate) fn running(&self) -> bool {
        self.active.is_some()
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.active.as_ref().map(|session| session.next_poll)
    }

    pub(crate) fn needs_sample(&self, now: Instant) -> bool {
        self.active
            .as_ref()
            .is_some_and(|session| session.next_sample <= now && now <= session.end)
    }

    pub(crate) fn start(
        &mut self,
        cfg: BenchmarkConfig,
        mut metadata: BenchmarkMetadata,
        presentmon_path: Option<&Path>,
        mock_scale: Option<f32>,
        now: Instant,
    ) -> Result<(), String> {
        if self.running() {
            return Err("A benchmark is already running".into());
        }
        if !(1..=3600).contains(&cfg.duration_s) {
            return Err("Benchmark duration must be between 1 and 3600 seconds".into());
        }
        let mut status_message = "Capturing frames".to_string();
        let (capture, target) = if let Some(frame_time_scale) = mock_scale {
            (
                Capture::Mock {
                    ticks: 0,
                    frame_time_scale,
                },
                None,
            )
        } else {
            let pid = cfg.target_pid.ok_or("Select a running benchmark target")?;
            let target = Target::open(pid)?;
            let capture = if cfg.prefer_presentmon {
                presentmon_path.map(|path| presentmon::Capture::start(path, pid, cfg.duration_s))
            } else {
                None
            };
            let capture = match capture {
                Some(Ok(capture)) => Capture::PresentMon(capture),
                failed => {
                    if cfg.prefer_presentmon {
                        status_message = match failed {
                            Some(Err(err)) => format!("{err}; capturing with native ETW"),
                            _ => "PresentMon unavailable; capturing with native ETW".into(),
                        };
                    }
                    Capture::Etw(etw_capture::Capture::start(pid, cfg.duration_s)?)
                }
            };
            (capture, Some(target))
        };
        metadata.capture_backend = capture.backend();
        metadata.target_exe.clone_from(&cfg.target_exe);
        metadata.duration_s = cfg.duration_s;
        metadata.notes.clone_from(&cfg.notes);
        let end = now + Duration::from_secs(u64::from(cfg.duration_s));
        self.active = Some(Session {
            target,
            capture,
            metadata,
            started: now,
            end,
            next_poll: now,
            next_sample: now,
            frames: Vec::new(),
            telemetry: Telemetry::default(),
            etw_flushed: false,
        });
        self.state = BenchmarkSessionState {
            phase: BenchmarkPhase::Running,
            config: Some(cfg),
            status_message,
            ..Default::default()
        };
        Ok(())
    }

    pub(crate) fn cancel(&mut self) {
        if self.active.take().is_some() {
            self.state.phase = BenchmarkPhase::Cancelled;
            self.state.status_message = "Benchmark cancelled".into();
        }
    }

    fn fail(&mut self, error: String) {
        self.active.take();
        self.state.phase = BenchmarkPhase::Failed;
        self.state.status_message = "Benchmark failed".into();
        self.state.error = Some(error);
    }

    pub(crate) fn poll(
        &mut self,
        now: Instant,
        telemetry: Option<&TelemetrySnapshot>,
    ) -> Option<BenchmarkRecord> {
        let session = self.active.as_mut()?;
        if session.next_poll > now {
            return None;
        }
        if session
            .target
            .as_ref()
            .is_some_and(|target| !target.alive())
        {
            self.fail("Benchmark target exited".into());
            return None;
        }
        if let Some(sample) = telemetry {
            session.telemetry.sample(sample);
            session.next_sample = now + SAMPLE_INTERVAL;
        }
        let ending = now >= session.end;
        let interval = if matches!(session.capture, Capture::Mock { .. }) {
            MOCK_INTERVAL
        } else {
            POLL_INTERVAL
        };
        session.next_poll = now + interval;
        let polled = match &mut session.capture {
            Capture::PresentMon(capture) => capture
                .poll(now + POLL_INTERVAL >= session.end)
                .and_then(|(frames, finished)| {
                    if finished && frames.is_empty() && session.frames.is_empty() {
                        return Err("PresentMon returned no usable frame intervals".into());
                    }
                    if !finished && now >= session.end + Duration::from_secs(2) {
                        return Err("PresentMon did not finish its timed capture".into());
                    }
                    Ok((
                        frames,
                        finished,
                        now.duration_since(session.started).as_secs_f32(),
                    ))
                }),
            Capture::Etw(capture) => {
                capture.flush();
                let finished = ending
                    && session.etw_flushed
                    && now >= session.end + Duration::from_millis(500);
                session.etw_flushed |= ending;
                capture.poll(finished).map(|frames| {
                    (
                        frames,
                        finished,
                        now.duration_since(session.started).as_secs_f32(),
                    )
                })
            }
            Capture::Mock {
                ticks,
                frame_time_scale,
            } => {
                let frames = (0..300)
                    .map(|i| {
                        let ms = if i % 137 == 0 {
                            31.
                        } else {
                            10. + (i % 13) as f32 * 0.24
                        };
                        Frame {
                            ms: ms * *frame_time_scale,
                            gpu_busy_ms: Some(ms * 0.67),
                        }
                    })
                    .collect();
                *ticks += 1;
                Ok((
                    frames,
                    *ticks >= MOCK_TICKS,
                    session.metadata.duration_s as f32 * *ticks as f32 / MOCK_TICKS as f32,
                ))
            }
        };
        let (frames, finished, elapsed) = match polled {
            Ok(result) => result,
            Err(error) => {
                if session.frames.is_empty() && matches!(session.capture, Capture::PresentMon(_)) {
                    let pid = self.state.config.as_ref()?.target_pid?;
                    match etw_capture::Capture::start(pid, session.metadata.duration_s) {
                        Ok(capture) => {
                            self.state.status_message =
                                format!("{error}; capturing with native ETW");
                            session.capture = Capture::Etw(capture);
                            session.metadata.capture_backend = session.capture.backend();
                            session.started = now;
                            session.end =
                                now + Duration::from_secs(u64::from(session.metadata.duration_s));
                            session.telemetry = Telemetry::default();
                            session.next_sample = now;
                            return None;
                        }
                        Err(fallback) => {
                            self.fail(format!("{error}; {fallback}"));
                            return None;
                        }
                    }
                }
                self.fail(error);
                return None;
            }
        };
        if session.frames.len() + frames.len() > MAX_FRAMES {
            self.fail("Benchmark frame capacity exceeded".into());
            return None;
        }
        if !frames.is_empty() {
            self.state.live_fps = Some(
                (1000. * frames.len() as f64
                    / frames.iter().map(|frame| f64::from(frame.ms)).sum::<f64>())
                    as f32,
            );
        }
        session.frames.extend(frames);
        self.state.frames_captured = session.frames.len() as u64;
        self.state.elapsed_s = elapsed.min(session.metadata.duration_s as f32);
        if !finished {
            return None;
        }
        let session = self.active.take()?;
        let Some(metrics) = metrics(&session.frames, &session.telemetry) else {
            self.fail("No frame intervals were captured for the target".into());
            return None;
        };
        self.state.phase = BenchmarkPhase::Completed;
        self.state.status_message = "Benchmark completed".into();
        self.sequence += 1;
        Some(BenchmarkRecord {
            id: format!("{}-{}", session.metadata.recorded_at_unix_ms, self.sequence),
            label: if session.metadata.target_exe.is_empty() {
                "Benchmark".into()
            } else {
                session.metadata.target_exe.clone()
            },
            metadata: session.metadata,
            metrics,
            is_baseline: false,
        })
    }

    fn update_history(
        &mut self,
        edit: impl FnOnce(&mut Vec<BenchmarkRecord>) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut next = self.history.clone();
        edit(&mut next)?;
        if let Some(path) = &self.path {
            let data = serde_json::to_vec(&next).map_err(|err| err.to_string())?;
            config::write_atomic(path, &data)
                .map_err(|err| format!("Cannot save benchmark history: {err}"))?;
        }
        self.history = next;
        Ok(())
    }

    pub(crate) fn record(&mut self, record: BenchmarkRecord) -> Result<(), String> {
        self.update_history(|history| {
            history.insert(0, record);
            history.truncate(MAX_HISTORY);
            Ok(())
        })
    }

    pub(crate) fn delete(&mut self, id: &str) -> Result<(), String> {
        self.update_history(|history| {
            let index = history
                .iter()
                .position(|record| record.id == id)
                .ok_or("Benchmark record not found")?;
            history.remove(index);
            Ok(())
        })
    }

    pub(crate) fn set_baseline(&mut self, id: &str) -> Result<(), String> {
        self.update_history(|history| {
            if !history.iter().any(|record| record.id == id) {
                return Err("Benchmark record not found".into());
            }
            for record in history {
                record.is_baseline = record.id == id;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_bounded_history_and_baseline_beside_config() {
        let dir =
            std::env::temp_dir().join(format!("ryzentunerz-bench-history-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let config = dir.join("config.toml");
        let (mut store, warning) = Benchmarks::load(Some(&config));
        assert!(warning.is_none());
        for i in 0..=MAX_HISTORY {
            store
                .record(BenchmarkRecord {
                    id: i.to_string(),
                    ..Default::default()
                })
                .unwrap();
        }
        store.set_baseline("2").unwrap();
        store.delete("1").unwrap();
        let (restored, warning) = Benchmarks::load(Some(&config));
        fs::remove_file(dir.join("benchmarks.json")).unwrap();
        fs::remove_dir(dir).unwrap();
        assert!(warning.is_none());
        assert_eq!(restored.history, store.history);
        assert_eq!(restored.history.len(), MAX_HISTORY - 1);
        assert!(
            restored
                .history
                .iter()
                .find(|record| record.is_baseline)
                .is_some_and(|record| record.id == "2")
        );
        assert!(
            restored
                .history
                .iter()
                .all(|record| record.id != "0" && record.id != "1")
        );
    }

    #[test]
    fn calculates_percentiles_deviation_lows_and_stutters() {
        let mut frames = vec![Frame::new(10., Some(7.)).unwrap(); 998];
        frames.push(Frame::new(30., None).unwrap());
        let m = metrics(&frames, &Telemetry::default()).unwrap();
        assert_eq!(m.low_0_1pct_fps, None);
        assert_eq!(m.stutter_count, 1);
        frames.push(Frame::new(50., None).unwrap());
        let m = metrics(&frames, &Telemetry::default()).unwrap();
        assert_eq!(m.frame_count, 1000);
        assert_eq!(m.low_0_1pct_fps, Some(20.));
        assert_eq!(m.low_1pct_fps, 62.5);
        assert_eq!(m.stutter_count, 2);
        assert_eq!(m.avg_gpu_busy_ms, Some(7.));
        assert_eq!(m.frametime_samples_ms.len(), 600);
        assert!((m.frametime_stddev_ms - 1.41294).abs() < 0.001);
        let varied = (1..=101)
            .map(|x| Frame::new(x as f32, None).unwrap())
            .collect::<Vec<_>>();
        let m = metrics(&varied, &Telemetry::default()).unwrap();
        assert_eq!(
            (m.frametime_p50_ms, m.frametime_p95_ms, m.frametime_p99_ms),
            (51., 96., 100.)
        );
    }
}
