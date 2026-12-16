use ryzentunerz_common::{IpcRequest, IpcResponse, decode_json_line, encode_json_line};
use std::{
    ffi::OsStr,
    io,
    os::windows::ffi::OsStrExt,
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender},
    },
    thread::{self, JoinHandle},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_BROKEN_PIPE, ERROR_PIPE_CONNECTED, GetLastError, HANDLE, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{
        CreateFileW, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FlushFileBuffers, OPEN_EXISTING,
        PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
    },
    System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, WaitNamedPipeW,
    },
};

const MAX_IPC_LINE_BYTES: usize = 1024 * 1024;
const PIPE_BUFFER_BYTES: u32 = 64 * 1024;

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
        // Poke ConnectNamedPipe so the listener thread wakes immediately and exits.
        let wide = to_wide(&self.pipe_name);
        unsafe {
            let h = CreateFileW(
                wide.as_ptr(),
                FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                0,
                null(),
                OPEN_EXISTING,
                0,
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

impl Drop for PipeHandle {
    fn drop(&mut self) {
        unsafe {
            DisconnectNamedPipe(self.0);
            CloseHandle(self.0);
        }
    }
}

fn create_pipe_instance(wide_name: &[u16]) -> io::Result<HANDLE> {
    let handle = unsafe {
        CreateNamedPipeW(
            wide_name.as_ptr(),
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
            PIPE_UNLIMITED_INSTANCES,
            PIPE_BUFFER_BYTES,
            PIPE_BUFFER_BYTES,
            1000,
            null(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        Ok(handle)
    }
}

fn run_accept_loop(
    pipe_name: String,
    stop: Arc<AtomicBool>,
    requests: Sender<IpcEnvelope>,
    ready: Sender<io::Result<()>>,
) {
    let wide = to_wide(&pipe_name);
    let mut first = Some(match create_pipe_instance(&wide) {
        Ok(h) => {
            let _ = ready.send(Ok(()));
            h
        }
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    });

    while !stop.load(Ordering::Acquire) {
        let pipe = match first.take() {
            Some(h) => h,
            None => match create_pipe_instance(&wide) {
                Ok(h) => h,
                Err(_) => break,
            },
        };

        let connected = unsafe { ConnectNamedPipe(pipe, null_mut()) };
        if connected == 0 {
            let err = unsafe { GetLastError() };
            if err != ERROR_PIPE_CONNECTED {
                unsafe {
                    CloseHandle(pipe);
                }
                if stop.load(Ordering::Acquire) {
                    break;
                }
                continue;
            }
        }

        if stop.load(Ordering::Acquire) {
            unsafe {
                DisconnectNamedPipe(pipe);
                CloseHandle(pipe);
            }
            break;
        }

        let tx = requests.clone();
        let stop_client = Arc::clone(&stop);
        let pipe_addr = pipe as usize;
        let _ = thread::Builder::new()
            .name("RyzenTunerz IPC client".into())
            .spawn(move || {
                handle_client(pipe_addr as HANDLE, tx, stop_client);
            });
    }
}

fn handle_client(pipe: HANDLE, requests: Sender<IpcEnvelope>, stop: Arc<AtomicBool>) {
    let _guard = PipeHandle(pipe);
    let mut buffer = Vec::with_capacity(4096);

    while !stop.load(Ordering::Acquire) {
        let line = match read_line_from_pipe(pipe, &mut buffer) {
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
                    match reply_rx.recv() {
                        Ok(resp) => {
                            let _ = write_response(pipe, &resp);
                            if is_shutdown {
                                break;
                            }
                            continue;
                        }
                        Err(_) => IpcResponse::Error {
                            code: "core_unavailable".into(),
                            message: "Core did not produce an IPC response.".into(),
                        },
                    }
                }
            }
            Err(err) => IpcResponse::Error {
                code: "invalid_request".into(),
                message: err.to_string(),
            },
        };
        if write_response(pipe, &response).is_err() {
            break;
        }
    }
}

fn write_response(pipe: HANDLE, resp: &IpcResponse) -> io::Result<()> {
    let line = encode_json_line(resp).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    write_all_pipe(pipe, line.as_bytes())?;
    unsafe {
        FlushFileBuffers(pipe);
    }
    Ok(())
}

fn write_all_pipe(handle: HANDLE, bytes: &[u8]) -> io::Result<()> {
    let mut offset = 0;
    while offset < bytes.len() {
        let mut written: u32 = 0;
        let chunk = &bytes[offset..];
        let to_write = chunk.len().min(u32::MAX as usize) as u32;
        let ok = unsafe {
            WriteFile(
                handle,
                chunk.as_ptr(),
                to_write,
                &mut written,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        if written == 0 {
            return Err(io::Error::new(io::ErrorKind::WriteZero, "pipe write returned 0 bytes"));
        }
        offset += written as usize;
    }
    Ok(())
}

fn read_line_from_pipe(handle: HANDLE, pending: &mut Vec<u8>) -> io::Result<Option<String>> {
    loop {
        if let Some(pos) = pending.iter().position(|&b| b == b'\n') {
            let line_bytes: Vec<u8> = pending.drain(..=pos).collect();
            let line = String::from_utf8(line_bytes)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            return Ok(Some(line));
        }
        if pending.len() > MAX_IPC_LINE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "IPC message exceeds 1 MiB limit",
            ));
        }

        let mut chunk = [0u8; 4096];
        let mut read: u32 = 0;
        let ok = unsafe {
            ReadFile(
                handle,
                chunk.as_mut_ptr(),
                chunk.len() as u32,
                &mut read,
                null_mut(),
            )
        };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_BROKEN_PIPE {
                if pending.is_empty() {
                    return Ok(None);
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
            let line = String::from_utf8(std::mem::take(pending))
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            return Ok(Some(line));
        }
        pending.extend_from_slice(&chunk[..read as usize]);
    }
}

/// Sends a single synchronous IPC request over a Windows Named Pipe and awaits the response.
pub fn send_ipc_request(pipe_name: &str, req: &IpcRequest) -> io::Result<IpcResponse> {
    let wide = to_wide(pipe_name);
    unsafe {
        WaitNamedPipeW(wide.as_ptr(), 2_000);
    }
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            FILE_GENERIC_READ | FILE_GENERIC_WRITE,
            0,
            null(),
            OPEN_EXISTING,
            0,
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
    write_all_pipe(handle, line.as_bytes())?;
    unsafe {
        FlushFileBuffers(handle);
    }

    let mut pending = Vec::with_capacity(4096);
    let reply_line = read_line_from_pipe(handle, &mut pending)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "empty IPC response"))?;
    decode_json_line::<IpcResponse>(&reply_line)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}
