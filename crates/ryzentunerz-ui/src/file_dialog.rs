use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
use windows_sys::Win32::UI::{Controls::Dialogs::*, Input::KeyboardAndMouse::GetActiveWindow};

#[derive(Clone, Copy)]
pub enum Dialog {
    Executable,
    Library,
    Import,
    Export,
    ImportConfig,
    ExportConfig,
    ExportBenchmark,
}

pub fn choose(kind: Dialog) -> Result<Option<PathBuf>, String> {
    let (label, extension) = match kind {
        Dialog::Executable => ("Executable", "exe"),
        Dialog::Library => ("Dynamic library", "dll"),
        Dialog::Import | Dialog::Export => ("TOML profile", "toml"),
        Dialog::ImportConfig | Dialog::ExportConfig => ("TOML backup", "toml"),
        Dialog::ExportBenchmark => ("JSON benchmark", "json"),
    };
    let save = matches!(
        kind,
        Dialog::Export | Dialog::ExportConfig | Dialog::ExportBenchmark
    );
    let filter: Vec<u16> = format!("{label} (*.{extension})\0*.{extension}\0\0")
        .encode_utf16()
        .collect();
    let ext: Vec<u16> = extension.encode_utf16().chain([0]).collect();
    let mut buf = vec![0u16; 32768];
    let mut options = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        // SAFETY: called from the native UI thread.
        hwndOwner: unsafe { GetActiveWindow() },
        lpstrFilter: filter.as_ptr(),
        lpstrDefExt: ext.as_ptr(),
        lpstrFile: buf.as_mut_ptr(),
        nMaxFile: buf.len() as u32,
        Flags: OFN_EXPLORER
            | OFN_NOCHANGEDIR
            | OFN_PATHMUSTEXIST
            | OFN_HIDEREADONLY
            | if save {
                OFN_OVERWRITEPROMPT
            } else {
                OFN_FILEMUSTEXIST
            },
        ..Default::default()
    };
    // SAFETY: all buffers remain live during this synchronous modal dialog.
    let ok = unsafe {
        if save {
            GetSaveFileNameW(&mut options)
        } else {
            GetOpenFileNameW(&mut options)
        }
    };
    if ok == 0 {
        // SAFETY: queried on the same thread immediately after a cancelled or failed dialog.
        return match unsafe { CommDlgExtendedError() } {
            0 => Ok(None),
            code => Err(format!("File dialog failed ({code:#x})")),
        };
    }
    let end = buf.iter().position(|&x| x == 0).unwrap_or(buf.len());
    Ok(Some(OsString::from_wide(&buf[..end]).into()))
}
