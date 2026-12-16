use ryzentunerz_common::{
    IpcRequest, IpcResponse, MAX_IPC_FRAME_BYTES, decode_json_line, encode_json_line,
};
use std::{
    ffi::{OsStr, c_void},
    io,
    os::windows::ffi::OsStrExt,
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_CONNECTED, GetLastError, HANDLE,
        INVALID_HANDLE_VALUE, LocalFree,
    },
    Security::{GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser},
    Storage::FileSystem::{
        CreateFileW, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FlushFileBuffers, OPEN_EXISTING,
        PIPE_ACCESS_DUPLEX, ReadFile, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
    },
    System::{
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
            PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
            PeekNamedPipe, WaitNamedPipeW,
        },
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

const PIPE_BUFFER_BYTES: u32 = 64 * 1024;
const MAX_ACTIVE_CLIENTS: usize = 16;
const CLIENT_READ_IDLE_TIMEOUT: Duration = Duration::from_secs(10);
const CLIENT_TX_DEADLINE: Duration = Duration::from_secs(10);

#[link(name = "advapi32")]
unsafe extern "system" {
    fn ConvertSidToStringSidW(sid: *mut c_void, string_sid: *mut *mut u16) -> i32;
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
        string_security_descriptor: *const u16,
        string_sd_revision: u32,
        security_descriptor: *mut *mut c_void,
        security_descriptor_size: *mut u32,
    ) -> i32;
}

pub struct IpcEnvelope {
    pub request: IpcRequest,
    pub reply: Sender<IpcResponse>,
}

pub struct IpcServerHandle {
    pipe_name: String,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl IpcServerHandle {
    pub fn pipe_name(&self) -> &str {
        &self.pipe_name
    }

    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Connect once to unblock ConnectNamedPipe so the listener thread exits promptly.
        let wide = to_wide(&self.pipe_name);
        unsafe {
            let h = CreateFileW(
                wide.as_ptr(),
                FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                0,
                null(),
                OPEN_EXISTING,
                SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                null_mut(),
            );
            if h != INVALID_HANDLE_VALUE {
                CloseHandle(h);
            }
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for IpcServerHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub fn spawn_ipc_server(
    pipe_name: impl Into<String>,
    requests: Sender<IpcEnvelope>,
) -> io::Result<IpcServerHandle> {
    let pipe_name = pipe_name.into();
    let stop = Arc::new(AtomicBool::new(false));
    let (ready_tx, ready_rx) = mpsc::channel();

    let thread_pipe = pipe_name.clone();
    let thread_stop = Arc::clone(&stop);
    let thread = thread::Builder::new()
        .name("RyzenTunerz IPC".into())
        .spawn(move || {
            run_accept_loop(thread_pipe, thread_stop, requests, ready_tx);
        })?;

    ready_rx
        .recv()
        .map_err(|_| io::Error::other("IPC server thread exited during startup"))??;

    Ok(IpcServerHandle {
        pipe_name,
        stop,
        thread: Some(thread),
    })
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain([0]).collect()
}

struct PipeHandle(HANDLE);

// SAFETY: Windows pipe HANDLEs can be closed/used across threads when uniquely owned by PipeHandle.
unsafe impl Send for PipeHandle {}

impl Drop for PipeHandle {
    fn drop(&mut self) {
        unsafe {
            DisconnectNamedPipe(self.0);
            CloseHandle(self.0);
        }
    }
}

struct LocalAllocGuard(*mut c_void);

impl Drop for LocalAllocGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                LocalFree(self.0);
            }
        }
    }
}

fn current_user_sid_string() -> Option<String> {
    let mut token = null_mut();
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        struct TokenGuard(HANDLE);
        impl Drop for TokenGuard {
            fn drop(&mut self) {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
        let _token = TokenGuard(token);

        let mut needed: u32 = 0;
        let _ = GetTokenInformation(token, TokenUser, null_mut(), 0, &mut needed);
        if needed == 0 {
            return None;
        }
        let mut buf = vec![0u8; needed as usize];
        if GetTokenInformation(
            token,
            TokenUser,
            buf.as_mut_ptr().cast(),
            needed,
            &mut needed,
        ) == 0
        {
            return None;
        }
        let token_user = &*(buf.as_ptr().cast::<TOKEN_USER>());
        let mut sid_str: *mut u16 = null_mut();
        if ConvertSidToStringSidW(token_user.User.Sid, &mut sid_str) == 0 || sid_str.is_null() {
            return None;
        }
        let _guard = LocalAllocGuard(sid_str.cast());
        let mut len = 0usize;
        while *sid_str.add(len) != 0 {
            len += 1;
        }
        Some(String::from_utf16_lossy(std::slice::from_raw_parts(
            sid_str, len,
        )))
    }
}

struct PipeSecurityDescriptor {
    sd: LocalAllocGuard,
}

impl PipeSecurityDescriptor {
    fn owner_and_admin_only() -> io::Result<Self> {
        let sddl = match current_user_sid_string() {
            Some(sid) => format!("D:P(A;;GA;;;{sid})(A;;GA;;;SY)(A;;GA;;;BA)"),
            None => "D:P(A;;GA;;;OW)(A;;GA;;;SY)(A;;GA;;;BA)".to_string(),
        };
        let wide = to_wide(&sddl);
        let mut sd: *mut c_void = null_mut();
        const SDDL_REVISION_1: u32 = 1;
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                null_mut(),
            )
        };
        if ok == 0 || sd.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            sd: LocalAllocGuard(sd),
        })
    }

    fn as_attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.sd.0,
            bInheritHandle: 0,
        }
    }
}

fn create_pipe_instance(wide_name: &[u16], sd: &PipeSecurityDescriptor) -> io::Result<PipeHandle> {
    let sa = sd.as_attributes();
    let handle = unsafe {
        CreateNamedPipeW(
            wide_name.as_ptr(),
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            PIPE_BUFFER_BYTES,
            PIPE_BUFFER_BYTES,
            1000,
            &sa,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        Ok(PipeHandle(handle))
    }
}

struct ActiveClientGuard {
    active: Arc<AtomicUsize>,
}

impl Drop for ActiveClientGuard {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
    }
}

fn run_accept_loop(
    pipe_name: String,
    stop: Arc<AtomicBool>,
    requests: Sender<IpcEnvelope>,
    ready: Sender<io::Result<()>>,
) {
    let wide = to_wide(&pipe_name);
    let sd = match PipeSecurityDescriptor::owner_and_admin_only() {
        Ok(sd) => sd,
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    };

    let mut first = Some(match create_pipe_instance(&wide, &sd) {
        Ok(h) => {
            let _ = ready.send(Ok(()));
            h
        }
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    });

    let active_clients = Arc::new(AtomicUsize::new(0));
    let mut workers: Vec<JoinHandle<()>> = Vec::new();

    while !stop.load(Ordering::Acquire) {
        workers.retain(|h| !h.is_finished());

        let pipe = match first.take() {
            Some(h) => h,
            None => match create_pipe_instance(&wide, &sd) {
                Ok(h) => h,
                Err(_) => break,
            },
        };

        let connected = unsafe { ConnectNamedPipe(pipe.0, null_mut()) };
        if connected == 0 {
            let err = unsafe { GetLastError() };
            if err != ERROR_PIPE_CONNECTED {
                drop(pipe);
                if stop.load(Ordering::Acquire) {
                    break;
                }
                continue;
            }
        }

        if stop.load(Ordering::Acquire) {
            drop(pipe);
            break;
        }

        if active_clients.load(Ordering::Acquire) >= MAX_ACTIVE_CLIENTS {
            drop(pipe);
            thread::sleep(Duration::from_millis(20));
            continue;
        }

        active_clients.fetch_add(1, Ordering::AcqRel);
        let guard = ActiveClientGuard {
            active: Arc::clone(&active_clients),
        };
        let tx = requests.clone();
        let stop_client = Arc::clone(&stop);
        match thread::Builder::new()
            .name("RyzenTunerz IPC client".into())
            .spawn(move || {
                let _client_slot = guard;
                handle_client(pipe, tx, stop_client);
            }) {
            Ok(handle) => workers.push(handle),
            Err(_) => {
                // `pipe` and `guard` drop cleanly on spawn failure if moved into closure?
                // Wait: if spawn fails, Rust returns Err without calling closure; wait - closure owns `pipe` & `guard`,
                // wait: Thread::spawn drops the closure on Err so PipeHandle & ActiveClientGuard drop automatically!
            }
        }
    }

    for worker in workers {
        let _ = worker.join();
    }
}

fn handle_client(pipe: PipeHandle, requests: Sender<IpcEnvelope>, stop: Arc<AtomicBool>) {
    let mut buffer = Vec::with_capacity(4096);

    while !stop.load(Ordering::Acquire) {
        let line = match read_line_from_pipe(
            pipe.0,
            &mut buffer,
            Some(&stop),
            Instant::now() + CLIENT_READ_IDLE_TIMEOUT,
        ) {
            Ok(Some(line)) => line,
            Ok(None) | Err(_) => break,
        };
        if line.trim().is_empty() {
            continue;
        }
        let response = match decode_json_line::<IpcRequest>(&line) {
            Ok(req) => {
                let is_shutdown = matches!(req, IpcRequest::Shutdown);
                let (reply_tx, reply_rx) = mpsc::channel();
                if requests
                    .send(IpcEnvelope {
                        request: req,
                        reply: reply_tx,
                    })
                    .is_err()
                {
                    IpcResponse::Error {
                        code: "core_stopped".into(),
                        message: "Core daemon is shutting down.".into(),
                    }
                } else {
                    match reply_rx.recv_timeout(Duration::from_secs(8)) {
                        Ok(resp) => {
                            let _ = write_response(
                                pipe.0,
                                &resp,
                                if is_shutdown { None } else { Some(&stop) },
                                is_shutdown,
                            );
                            if is_shutdown {
                                break;
                            }
                            continue;
                        }
                        Err(_) => IpcResponse::Error {
                            code: "core_unavailable".into(),
                            message: "Core did not produce an IPC response in time.".into(),
                        },
                    }
                }
            }
            Err(err) => IpcResponse::Error {
                code: "invalid_request".into(),
                message: err.to_string(),
            },
        };
        if write_response(pipe.0, &response, Some(&stop), false).is_err() {
            break;
        }
    }
}

fn write_response(
    pipe: HANDLE,
    resp: &IpcResponse,
    stop: Option<&AtomicBool>,
    flush: bool,
) -> io::Result<()> {
    let line = encode_json_line(resp).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if line.len() > MAX_IPC_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "IPC response exceeds maximum frame size",
        ));
    }
    if stop.is_some_and(|s| s.load(Ordering::Acquire)) {
        return Err(io::Error::new(io::ErrorKind::BrokenPipe, "server stopping"));
    }
    write_all_pipe(pipe, line.as_bytes())?;
    if flush {
        unsafe {
            FlushFileBuffers(pipe);
        }
    }
    Ok(())
}

fn write_all_pipe(handle: HANDLE, bytes: &[u8]) -> io::Result<()> {
    let mut offset = 0;
    while offset < bytes.len() {
        let mut written: u32 = 0;
        let chunk = &bytes[offset..];
        let to_write = chunk.len().min(u32::MAX as usize) as u32;
        let ok = unsafe { WriteFile(handle, chunk.as_ptr(), to_write, &mut written, null_mut()) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        if written == 0 {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "pipe write returned 0 bytes",
            ));
        }
        offset += written as usize;
    }
    Ok(())
}

fn try_take_line(pending: &mut Vec<u8>) -> io::Result<Option<String>> {
    let scan_len = pending.len().min(MAX_IPC_FRAME_BYTES + 1);
    if let Some(pos) = pending[..scan_len].iter().position(|&b| b == b'\n') {
        if pos > MAX_IPC_FRAME_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "IPC message exceeds frame limit",
            ));
        }
        let line_bytes: Vec<u8> = pending.drain(..=pos).collect();
        let line = String::from_utf8(line_bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        return Ok(Some(line));
    }
    if pending.len() > MAX_IPC_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "IPC message exceeds frame limit",
        ));
    }
    Ok(None)
}

fn read_line_from_pipe(
    handle: HANDLE,
    pending: &mut Vec<u8>,
    stop: Option<&AtomicBool>,
    deadline: Instant,
) -> io::Result<Option<String>> {
    loop {
        if let Some(line) = try_take_line(pending)? {
            return Ok(Some(line));
        }
        if stop.is_some_and(|s| s.load(Ordering::Acquire)) {
            return Ok(None);
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "IPC read timed out",
            ));
        }

        let mut available: u32 = 0;
        let peek_ok = unsafe {
            PeekNamedPipe(
                handle,
                null_mut(),
                0,
                null_mut(),
                &mut available,
                null_mut(),
            )
        };
        if peek_ok == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_BROKEN_PIPE || err == ERROR_NO_DATA {
                if pending.is_empty() {
                    return Ok(None);
                }
                if pending.len() > MAX_IPC_FRAME_BYTES {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "IPC message exceeds frame limit",
                    ));
                }
                let line = String::from_utf8(std::mem::take(pending))
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                return Ok(Some(line));
            }
            return Err(io::Error::from_raw_os_error(err as i32));
        }

        if available == 0 {
            thread::sleep(Duration::from_millis(8));
            continue;
        }

        let remaining_budget = MAX_IPC_FRAME_BYTES.saturating_sub(pending.len()) + 1;
        let to_read = (available as usize).min(8192).min(remaining_budget) as u32;
        let mut chunk = vec![0u8; to_read as usize];
        let mut read: u32 = 0;
        let ok = unsafe { ReadFile(handle, chunk.as_mut_ptr(), to_read, &mut read, null_mut()) };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_BROKEN_PIPE {
                if pending.is_empty() {
                    return Ok(None);
                }
                if pending.len() > MAX_IPC_FRAME_BYTES {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "IPC message exceeds frame limit",
                    ));
                }
                let line = String::from_utf8(std::mem::take(pending))
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                return Ok(Some(line));
            }
            return Err(io::Error::from_raw_os_error(err as i32));
        }
        if read == 0 {
            if pending.is_empty() {
                return Ok(None);
            }
            if pending.len() > MAX_IPC_FRAME_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "IPC message exceeds frame limit",
                ));
            }
            let line = String::from_utf8(std::mem::take(pending))
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            return Ok(Some(line));
        }
        pending.extend_from_slice(&chunk[..read as usize]);
    }
}

/// Sends a single synchronous IPC request over a Windows Named Pipe with a full-transaction deadline.
pub fn send_ipc_request(pipe_name: &str, req: &IpcRequest) -> io::Result<IpcResponse> {
    let deadline = Instant::now() + CLIENT_TX_DEADLINE;
    let wide = to_wide(pipe_name);
    unsafe {
        WaitNamedPipeW(wide.as_ptr(), 2_000);
    }
    if Instant::now() >= deadline {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "IPC connect timed out",
        ));
    }

    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            FILE_GENERIC_READ | FILE_GENERIC_WRITE,
            0,
            null(),
            OPEN_EXISTING,
            SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }

    struct ClientGuard(HANDLE);
    impl Drop for ClientGuard {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
    let _guard = ClientGuard(handle);

    let line = encode_json_line(req).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if line.len() > MAX_IPC_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "IPC request exceeds frame limit",
        ));
    }
    write_all_pipe(handle, line.as_bytes())?;
    unsafe {
        FlushFileBuffers(handle);
    }

    let mut pending = Vec::with_capacity(4096);
    let reply_line = read_line_from_pipe(handle, &mut pending, None, deadline)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "empty IPC response"))?;
    decode_json_line::<IpcResponse>(&reply_line)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}
