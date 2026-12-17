use super::Frame;
use std::{
    env,
    io::{BufRead, BufReader},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TrySendError},
    },
    thread::{self, JoinHandle},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

pub(crate) fn discover(configured: Option<&str>, elevated: bool) -> Option<PathBuf> {
    const NAME: &str = "PresentMon.exe";
    let installed = PathBuf::from(r"C:\Program Files\Intel\PresentMon");
    let exe = env::current_exe().ok();
    let exe_dir = exe.as_deref().and_then(Path::parent);
    let bundled = exe_dir.map(|dir| dir.join("libs").join("presentmon").join(NAME));
    let installed_base = elevated.then(|| installed.canonicalize().ok()).flatten();
    let find = |path: PathBuf| {
        let path = path.to_str()?;
        if let Ok(candidate) =
            crate::hardware::validate_backend_binary_path(path, NAME, elevated, exe_dir)
        {
            return Some(candidate);
        }
        let base = installed_base.as_ref()?;
        crate::hardware::validate_backend_binary_path(path, NAME, false, None)
            .ok()
            .filter(|candidate| candidate.starts_with(base))
    };
    configured
        .map(PathBuf::from)
        .into_iter()
        .chain(bundled)
        .chain([installed.join(NAME)])
        .find_map(find)
        .or_else(|| {
            env::split_paths(&env::var_os("PATH")?)
                .filter(|dir| dir.is_absolute())
                .map(|dir| dir.join(NAME))
                .find_map(find)
        })
}

#[derive(Default)]
struct Csv {
    columns: Option<(usize, Option<usize>)>,
}

impl Csv {
    fn parse(&mut self, line: &str) -> Option<Frame> {
        let fields = || {
            line.trim_start_matches('\u{feff}')
                .split(',')
                .map(|field| field.trim().trim_matches('"'))
        };
        let frame_column = fields().position(|name| {
            name.eq_ignore_ascii_case("MsBetweenPresents") || name.eq_ignore_ascii_case("FrameTime")
        });
        if let Some(frame) = frame_column {
            let busy = fields().position(|name| {
                ["GPUBusy", "MsGPUBusy", "GPU_BUSY"]
                    .iter()
                    .any(|alias| name.eq_ignore_ascii_case(alias))
            });
            self.columns = Some((frame, busy));
            return None;
        }
        let (time, busy) = self.columns?;
        // Treat commas inside quoted fields as part of that column.
        let mut quoted = false;
        let data = line
            .split(move |ch| {
                if ch == '"' {
                    quoted = !quoted;
                }
                ch == ',' && !quoted
            })
            .map(|field| field.trim().trim_matches('"'));
        let read = |column| data.clone().nth(column)?.parse::<f32>().ok();
        Frame::new(read(time)?, busy.and_then(read))
    }
}

pub(super) struct Capture {
    child: Child,
    session_name: String,
    frames: Receiver<Frame>,
    reader: Option<JoinHandle<()>>,
    failed: Arc<AtomicBool>,
}

impl Capture {
    pub(super) fn start(path: &Path, pid: u32, duration_s: u32) -> Result<Self, String> {
        let session_name = format!("RyzenTunerzPm{}", std::process::id());
        let mut child = Command::new(path)
            .args([
                "--process_id",
                &pid.to_string(),
                "--output_stdout",
                "--no_console_stats",
                "--session_name",
                &session_name,
                "--stop_existing_session",
                "--timed",
                &duration_s.to_string(),
                "--terminate_after_timed",
            ])
            .current_dir(path.parent().expect("absolute PresentMon path"))
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .stdin(Stdio::null())
            .spawn()
            .map_err(|err| format!("Cannot start PresentMon: {err}"))?;
        let stdout = child.stdout.take().expect("piped stdout");
        let (tx, frames) = mpsc::sync_channel(8192);
        let failed = Arc::new(AtomicBool::new(false));
        let reader_failed = Arc::clone(&failed);
        let reader = thread::Builder::new()
            .name("ryzentunerz-presentmon".into())
            .spawn(move || {
                let mut csv = Csv::default();
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else {
                        reader_failed.store(true, Ordering::Relaxed);
                        return;
                    };
                    if let Some(frame) = csv.parse(&line) {
                        match tx.try_send(frame) {
                            Ok(()) => {}
                            Err(TrySendError::Disconnected(_)) => return,
                            Err(TrySendError::Full(_)) => {
                                reader_failed.store(true, Ordering::Relaxed);
                                return;
                            }
                        }
                    }
                }
            });
        match reader {
            Ok(reader) => Ok(Self {
                child,
                session_name,
                frames,
                reader: Some(reader),
                failed,
            }),
            Err(err) => {
                stop(&mut child, &session_name);
                Err(format!("Cannot read PresentMon output: {err}"))
            }
        }
    }

    pub(super) fn poll(&mut self, ending: bool) -> Result<(Vec<Frame>, bool), String> {
        if self.failed.load(Ordering::Relaxed) {
            return Err(
                "PresentMon output could not be read or its frame buffer overflowed".into(),
            );
        }
        let exit = self.child.try_wait().map_err(|err| err.to_string())?;
        if let Some(status) = exit
            && (!status.success() || !ending)
        {
            return Err(format!("PresentMon exited early or failed ({status})"));
        }
        let finished = exit.is_some()
            && self
                .reader
                .as_ref()
                .is_none_or(|reader| reader.is_finished());
        Ok((self.frames.try_iter().take(8192).collect(), finished))
    }
}

fn stop(child: &mut Child, session_name: &str) {
    let _ = child.kill();
    let _ = child.wait();
    // A forced process exit can leave the realtime ETW controller alive.
    crate::osd::etw::stop_named_trace(session_name);
}

impl Drop for Capture {
    fn drop(&mut self) {
        stop(&mut self.child, &self.session_name);
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_presentmon_versions_and_missing_gpu_busy() {
        let mut csv = Csv::default();
        assert!(
            csv.parse("Application,ProcessID,MsBetweenPresents,MsGPUBusy")
                .is_none()
        );
        let frame = csv.parse("\"game, test.exe\",123,16.5,10.2").unwrap();
        assert_eq!((frame.ms, frame.gpu_busy_ms), (16.5, Some(10.2)));
        assert!(csv.parse("Application,FrameTime,GPUBusy").is_none());
        let frame = csv.parse("game.exe,10.25,NA").unwrap();
        assert_eq!((frame.ms, frame.gpu_busy_ms), (10.25, None));
        assert!(csv.parse("game.exe,NaN,12").is_none());
        assert!(csv.parse("game.exe,0,0").is_none());
    }
}
