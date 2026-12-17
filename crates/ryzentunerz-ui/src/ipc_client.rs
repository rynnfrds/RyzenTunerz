use std::{
    ffi::c_void,
    io,
    os::windows::process::CommandExt,
    process::Command,
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread,
    time::{Duration, Instant},
};

use ryzentunerz_common::{
    BenchmarkPhase, IpcRequest, IpcResponse, MAX_IPC_FRAME_BYTES, PIPE_NAME, decode_json_line,
    encode_json_line, shutdown_event_name,
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    },
    Storage::FileSystem::{
        OPEN_EXISTING, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, SYNCHRONIZE,
    },
    System::{
        Pipes::{PeekNamedPipe, WaitNamedPipeW},
        Threading::{CREATE_NO_WINDOW, OpenEventW, WaitForSingleObject},
    },
};

use crate::mock::MockUiBackend;
#[cfg(test)]
mod tests;

// The UI manifest omits Win32_Security and Win32_System_IO. Only the null
// security attributes and synchronous (null OVERLAPPED) variants are used.
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        security: *const c_void,
        creation: u32,
        flags: u32,
        template: HANDLE,
    ) -> HANDLE;
    fn WriteFile(
        handle: HANDLE,
        data: *const u8,
        size: u32,
        written: *mut u32,
        overlapped: *mut c_void,
    ) -> i32;
    fn ReadFile(
        handle: HANDLE,
        data: *mut u8,
        size: u32,
        read: *mut u32,
        overlapped: *mut c_void,
    ) -> i32;
}

struct Pipe(HANDLE);

impl Drop for Pipe {
    fn drop(&mut self) {
        // SAFETY: each successful CreateFileW is owned by exactly one Pipe.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

struct ShutdownEvent(HANDLE);

impl ShutdownEvent {
    fn open(endpoint: &str) -> Option<Self> {
        let name = pipe_name(&shutdown_event_name(endpoint));
        // SAFETY: the name is NUL-terminated and valid for the duration of the call.
        let handle = unsafe { OpenEventW(SYNCHRONIZE, 0, name.as_ptr()) };
        if handle.is_null() {
            None
        } else {
            Some(Self(handle))
        }
    }

    fn signaled(&self) -> bool {
        // SAFETY: this guard owns a live event handle and the wait never blocks.
        (unsafe { WaitForSingleObject(self.0, 0) }) == WAIT_OBJECT_0
    }
}

impl Drop for ShutdownEvent {
    fn drop(&mut self) {
        // SAFETY: the guard owns the handle obtained from OpenEventW.
        unsafe { CloseHandle(self.0) };
    }
}

const RESPONSE_TOO_LARGE: &str = "IPC response exceeds maximum frame size";

fn pipe_name(name: &str) -> Vec<u16> {
    name.encode_utf16().chain([0]).collect()
}

fn request(endpoint: &str, req: IpcRequest) -> Result<IpcResponse, String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let line = encode_json_line(&req).map_err(|e| e.to_string())?;
    if line.len() > MAX_IPC_FRAME_BYTES {
        return Err("IPC request exceeds maximum frame size".into());
    }
    let name = pipe_name(endpoint);
    // SAFETY: name is NUL terminated. No pointers outlive the synchronous calls.
    let handle = unsafe {
        WaitNamedPipeW(name.as_ptr(), 300);
        if Instant::now() >= deadline {
            return Err("Core connection timed out".into());
        }
        CreateFileW(
            name.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            0,
            null(),
            OPEN_EXISTING,
            SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error().to_string());
    }
    let pipe = Pipe(handle);
    if Instant::now() >= deadline {
        return Err("Core connection timed out".into());
    }
    let mut written = 0;
    let size = u32::try_from(line.len()).map_err(|_| "IPC message too large")?;
    // SAFETY: line contains size bytes and written points to a valid u32.
    if unsafe { WriteFile(pipe.0, line.as_ptr(), size, &mut written, null_mut()) } == 0 {
        return Err(io::Error::last_os_error().to_string());
    }
    if written != size {
        return Err("Incomplete IPC write".into());
    }
    let mut bytes = Vec::new();
    loop {
        if Instant::now() >= deadline {
            return Err("Core response timed out".into());
        }
        let mut available = 0;
        // SAFETY: only the byte count is queried on the live pipe.
        if unsafe {
            PeekNamedPipe(
                pipe.0,
                null_mut(),
                0,
                null_mut(),
                &mut available,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error().to_string());
        }
        if available == 0 {
            thread::sleep(Duration::from_millis(8));
            continue;
        }
        let mut chunk = [0u8; 8192];
        let mut read = 0;
        let remaining = MAX_IPC_FRAME_BYTES.saturating_sub(bytes.len()) + 1;
        let len = (available as usize).min(chunk.len()).min(remaining) as u32;
        // SAFETY: len is bounded by the writable buffer and this is the sole reader.
        if unsafe { ReadFile(pipe.0, chunk.as_mut_ptr(), len, &mut read, null_mut()) } == 0 {
            return Err(io::Error::last_os_error().to_string());
        }
        let chunk = &chunk[..read as usize];
        let scan_end = chunk
            .len()
            .min(MAX_IPC_FRAME_BYTES.saturating_sub(bytes.len()) + 1);
        if let Some(end) = chunk[..scan_end].iter().position(|&b| b == b'\n') {
            if bytes.len() + end >= MAX_IPC_FRAME_BYTES {
                return Err(RESPONSE_TOO_LARGE.into());
            }
            bytes.extend_from_slice(&chunk[..end]);
            let json = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
            return decode_json_line(json).map_err(|e| e.to_string());
        }
        bytes.extend_from_slice(chunk);
        if bytes.len() >= MAX_IPC_FRAME_BYTES {
            return Err(RESPONSE_TOO_LARGE.into());
        }
        if read == 0 {
            return Err("Incomplete IPC response".into());
        }
    }
}

fn start_core() -> Result<(), String> {
    let name = pipe_name(PIPE_NAME);
    // SAFETY: name is a NUL terminated UTF-16 string. A busy pipe also means a running core.
    if unsafe { WaitNamedPipeW(name.as_ptr(), 250) } != 0
        || io::Error::last_os_error().kind() != io::ErrorKind::NotFound
    {
        return Ok(());
    }
    let exe = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .with_file_name("ryzentunerz.exe");
    let mut child = Command::new(exe)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Could not start ryzentunerz.exe ({e})"))?;
    for _ in 0..60 {
        // SAFETY: name remains valid throughout this loop.
        if unsafe { WaitNamedPipeW(name.as_ptr(), 100) } != 0 {
            return Ok(());
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!("Core exited with {status}"));
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err("Core started but the pipe is not ready. Retry when it is available.".into())
}

#[derive(Clone, Copy, PartialEq)]
pub enum Connect {
    Live,
    Launch,
    Mock,
}

type Reply = Result<IpcResponse, String>;

pub struct Client {
    tx: Option<Sender<IpcRequest>>,
    pub replies: Receiver<Reply>,
    stopped: Receiver<()>,
}

impl Client {
    #[cfg(test)]
    pub(crate) fn with_test_response(response: IpcResponse) -> Self {
        let (sender, replies) = mpsc::channel();
        sender.send(Ok(response)).unwrap();
        let (_, stopped) = mpsc::channel();
        Self {
            tx: None,
            replies,
            stopped,
        }
    }

    pub fn connect_to(ctx: egui::Context, mode: Connect, endpoint: String) -> Self {
        let (tx, rx) = mpsc::channel();
        let (out, replies) = mpsc::channel();
        let (done, stopped) = mpsc::channel();
        thread::spawn(move || {
            let publish = |result| {
                let _ = out.send(result);
                ctx.request_repaint();
            };
            if mode == Connect::Launch
                && let Err(e) = start_core()
            {
                publish(Err(e));
                return;
            }
            let mut mock = (mode == Connect::Mock).then(MockUiBackend::default);
            let mut call = |req| match &mut mock {
                Some(backend) => Ok(backend.handle(req)),
                None => request(&endpoint, req),
            };
            let subscription = |active| IpcRequest::SetTelemetrySubscription { active };
            let subscribed = match call(subscription(true)) {
                Err(e) => {
                    publish(Err(e));
                    return;
                }
                Ok(error @ IpcResponse::Error { .. }) => {
                    publish(Ok(error));
                    false
                }
                Ok(IpcResponse::Ok { .. }) => true,
                Ok(_) => false,
            };
            let event = if subscribed && mode != Connect::Mock {
                ShutdownEvent::open(&endpoint)
            } else {
                None
            };
            let shutdown = || event.as_ref().is_some_and(ShutdownEvent::signaled);
            let mut last_status = None;
            let closing = 'worker: loop {
                if shutdown() {
                    break true;
                }
                match call(IpcRequest::GetStatus {
                    include_telemetry: true,
                }) {
                    Ok(IpcResponse::Status(status)) => {
                        if last_status.as_ref() != Some(&status) {
                            last_status = Some(status.clone());
                            publish(Ok(IpcResponse::Status(status)));
                        }
                    }
                    Ok(IpcResponse::Shutdown) => break true,
                    Ok(IpcResponse::Error { message, .. }) | Err(message) => {
                        if shutdown() {
                            break true;
                        }
                        publish(Err(message));
                        break false;
                    }
                    _ => {
                        publish(Err("Unexpected response to GetStatus".into()));
                        break false;
                    }
                }
                let interval = if last_status.as_ref().is_some_and(|status| {
                    status.benchmark.phase == BenchmarkPhase::Running
                        || status.autotune.phase == BenchmarkPhase::Running
                }) {
                    Duration::from_millis(500)
                } else {
                    Duration::from_secs(1)
                };
                let poll_at = Instant::now() + interval;
                let cmd = loop {
                    if shutdown() {
                        break 'worker true;
                    }
                    let remaining = poll_at.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        continue 'worker;
                    }
                    let slice = remaining.min(Duration::from_millis(150));
                    match rx.recv_timeout(slice) {
                        Ok(cmd) => break cmd,
                        Err(RecvTimeoutError::Disconnected) => break 'worker false,
                        Err(RecvTimeoutError::Timeout) => {}
                    }
                };
                if shutdown() {
                    break true;
                }
                let backup_action = match cmd {
                    IpcRequest::ExportFullConfigToml => Some("export"),
                    IpcRequest::ImportFullConfigToml { .. } => Some("restore"),
                    _ => None,
                };
                match call(cmd) {
                    Ok(IpcResponse::Shutdown) => break true,
                    Err(_) if shutdown() => break true,
                    Err(message) => {
                        if let Some(action) = backup_action {
                            publish(Ok(IpcResponse::Error {
                                code: "backup_failed".into(),
                                message: format!("Could not {action} the full backup ({message})."),
                            }));
                        } else {
                            publish(Err(message));
                            break false;
                        }
                    }
                    Ok(reply) => {
                        // Some core commands return the refreshed snapshot directly.
                        if matches!(reply, IpcResponse::Status(_) | IpcResponse::Telemetry(_)) {
                            publish(Ok(IpcResponse::Ok {
                                message: "Core updated".into(),
                            }));
                        }
                        publish(Ok(reply));
                    }
                }
            };
            if closing || shutdown() {
                publish(Ok(IpcResponse::Shutdown));
            } else if subscribed {
                let _ = call(subscription(false));
            }
            let _ = done.send(());
        });
        Self {
            tx: Some(tx),
            replies,
            stopped,
        }
    }

    pub fn send(&self, request: IpcRequest) -> Result<(), String> {
        self.tx
            .as_ref()
            .unwrap()
            .send(request)
            .map_err(|_| "IPC worker stopped".into())
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.tx.take();
        // Give the worker time to unsubscribe, but never hang shutdown on a stalled pipe.
        let _ = self.stopped.recv_timeout(Duration::from_millis(500));
    }
}
