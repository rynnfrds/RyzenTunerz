use std::{ffi::OsStr, os::windows::ffi::OsStrExt, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::ERROR_CANCELLED,
    UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
};

fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain([0]).collect()
}

pub fn restart_core_as_admin() -> Result<(), String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("Could not find the app folder ({e})"))?
        .with_file_name("ryzentunerz.exe");
    let parent = exe.parent().ok_or("Could not find the app folder")?;
    let directory = wide(parent);
    let file = wide(&exe);
    let verb = wide("runas");
    let args = wide("--replace-instance --open-ui");
    // SAFETY: all strings are NUL-terminated and live through the synchronous call.
    let result = unsafe {
        ShellExecuteW(
            null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            args.as_ptr(),
            directory.as_ptr(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if result > 32 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_CANCELLED as i32) {
        Err("Administrator restart was canceled.".into())
    } else {
        let reason = std::io::Error::from_raw_os_error(result as i32);
        Err(format!("Could not restart as Administrator ({reason})."))
    }
}
