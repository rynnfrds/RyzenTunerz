use super::*;
use std::{
    fs::File,
    io::{BufRead, BufReader, Write},
    os::windows::io::FromRawHandle,
};
use windows_sys::Win32::{
    Foundation::ERROR_PIPE_CONNECTED,
    Storage::FileSystem::{FlushFileBuffers, PIPE_ACCESS_DUPLEX},
    System::Pipes::{DisconnectNamedPipe, PIPE_REJECT_REMOTE_CLIENTS},
};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateNamedPipeW(
        name: *const u16,
        open_mode: u32,
        mode: u32,
        instances: u32,
        output: u32,
        input: u32,
        timeout: u32,
        security: *const c_void,
    ) -> HANDLE;
    fn ConnectNamedPipe(pipe: HANDLE, overlapped: *mut c_void) -> i32;
}

#[test]
fn pipe_worker_reads_chunked_status_and_unsubscribes_on_drop() {
    let endpoint = format!(r"\\.\pipe\RyzenTunerzUiTest-{}", std::process::id());
    let name = pipe_name(&endpoint);
    let (tx, rx) = mpsc::channel();
    let timeout = Duration::from_secs(5);
    let worker = thread::spawn(move || {
        // SAFETY: a private local pipe with a NUL-terminated name and default security.
        let handle = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_REJECT_REMOTE_CLIENTS,
                1,
                4096,
                4096,
                0,
                null(),
            )
        };
        assert_ne!(handle, INVALID_HANDLE_VALUE);
        // SAFETY: File takes exclusive ownership of the valid server handle.
        let mut pipe = unsafe { File::from_raw_handle(handle) };
        let mut mock = MockUiBackend::default();
        tx.send(None).unwrap();
        loop {
            // SAFETY: the server File remains open for this synchronous exchange.
            if unsafe { ConnectNamedPipe(handle, null_mut()) } == 0 {
                assert_eq!(
                    io::Error::last_os_error().raw_os_error(),
                    Some(ERROR_PIPE_CONNECTED as i32)
                );
            }
            let mut line = String::new();
            BufReader::new(&pipe).read_line(&mut line).unwrap();
            assert!(line.ends_with('\n'));
            let req: IpcRequest = decode_json_line(&line).unwrap();
            let stop = matches!(req, IpcRequest::SetTelemetrySubscription { active: false });
            let mut reply = mock.handle(req.clone());
            if let IpcResponse::Status(s) = &mut reply {
                s.version = "test".repeat(5000);
            }
            pipe.write_all(encode_json_line(&reply).unwrap().as_bytes())
                .unwrap();
            // SAFETY: drain this exchange before resetting the same server instance.
            unsafe {
                FlushFileBuffers(handle);
                DisconnectNamedPipe(handle);
            }
            tx.send(Some(req)).unwrap();
            if stop {
                break;
            }
        }
    });
    assert_eq!(rx.recv_timeout(timeout).unwrap(), None);
    let client = Client::connect_to(egui::Context::default(), Connect::Live, endpoint);
    let reply = client.replies.recv_timeout(timeout).unwrap().unwrap();
    assert!(matches!(reply,IpcResponse::Status(s) if s.version.len()==20000));
    assert_eq!(
        rx.recv_timeout(timeout).unwrap(),
        Some(IpcRequest::SetTelemetrySubscription { active: true })
    );
    assert_eq!(
        rx.recv_timeout(timeout).unwrap(),
        Some(IpcRequest::GetStatus {
            include_telemetry: true
        })
    );
    drop(client);
    while let Some(req) = rx.recv_timeout(timeout).unwrap() {
        if matches!(req, IpcRequest::SetTelemetrySubscription { active: false }) {
            break;
        }
    }
    worker.join().unwrap();
}
