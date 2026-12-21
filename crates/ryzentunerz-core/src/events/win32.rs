use super::{EventError, SystemEvent, build_schtasks_create_args};
use ryzentunerz_common::RunningAppInfo;
use std::{
    cell::RefCell,
    collections::HashMap,
    ffi::{OsString, c_void},
    io,
    os::windows::{ffi::OsStringExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
    ptr::null_mut,
    sync::mpsc::Sender,
};
use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND, LPARAM},
        System::{Power::*, SystemInformation::GetSystemDirectoryW, Threading::*},
        UI::{
            Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
            WindowsAndMessaging::*,
        },
    },
    core::GUID,
};

const GUID_ACDC_POWER_SOURCE: GUID = GUID::from_u128(0x5d3e9a59_e9d5_4b00_a6bd_ff34ff516548);
const GUID_POWER_SAVING_STATUS: GUID = GUID::from_u128(0xe00958c0_c213_4ace_ac77_fecced2eeea5);
const GUID_BATTERY_PERCENTAGE_REMAINING: GUID =
    GUID::from_u128(0xa7ad8041_b45a_4cae_87a3_eecbb468a9e1);
const GUID_POWERSCHEME_PERSONALITY: GUID = GUID::from_u128(0x245d8541_3943_4422_b025_13a784f679b7);

#[repr(C)]
#[derive(Default)]
struct SettingHeader {
    guid: GUID,
    length: u32,
}

#[repr(C)]
#[derive(Default)]
struct DwordSetting {
    guid: GUID,
    length: u32,
    value: u32,
}

// windows-sys gates this import behind Win32_System_Diagnostics_Debug.
// Copy from our own address space so an invalid message LPARAM cannot cause
// an unchecked pointer dereference in a safe public function.
#[link(name = "kernel32")]
unsafe extern "system" {
    fn ReadProcessMemory(
        process: HANDLE,
        address: *const c_void,
        buffer: *mut c_void,
        size: usize,
        bytes_read: *mut usize,
    ) -> i32;
}

fn guid_matches(left: &GUID, right: &GUID) -> bool {
    (left.data1, left.data2, left.data3, left.data4)
        == (right.data1, right.data2, right.data3, right.data4)
}

fn setting_change(lparam: isize) -> Option<SystemEvent> {
    if lparam == 0 {
        return None;
    }
    let mut header = SettingHeader::default();
    let header_ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            lparam as *const c_void,
            (&raw mut header).cast(),
            size_of::<SettingHeader>(),
            null_mut(),
        )
    };
    if header_ok == 0 {
        return None;
    }
    if guid_matches(&header.guid, &GUID_POWERSCHEME_PERSONALITY) {
        return (header.length as usize == size_of::<GUID>())
            .then_some(SystemEvent::PowerModeChanged);
    }
    if header.length != 4 {
        return None;
    }
    let mut data = DwordSetting::default();
    let ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            lparam as *const c_void,
            (&raw mut data).cast(),
            size_of::<DwordSetting>(),
            null_mut(),
        )
    };
    if ok == 0 || data.length != 4 {
        return None;
    }
    let matches = |g: GUID| guid_matches(&data.guid, &g);
    if matches(GUID_ACDC_POWER_SOURCE) && data.value <= 2 {
        Some(SystemEvent::AcPowerChanged {
            ac_online: data.value == 0,
        })
    } else if matches(GUID_POWER_SAVING_STATUS) {
        Some(SystemEvent::PowerModeChanged)
    } else if matches(GUID_BATTERY_PERCENTAGE_REMAINING) && data.value <= 100 {
        Some(SystemEvent::BatteryPercentageChanged {
            percent: data.value as u8,
        })
    } else {
        None
    }
}

pub fn decode_power_broadcast(wparam: usize, lparam: isize) -> Option<SystemEvent> {
    match u32::try_from(wparam).ok()? {
        PBT_APMSUSPEND => Some(SystemEvent::Suspend),
        PBT_APMRESUMESUSPEND | PBT_APMRESUMEAUTOMATIC => Some(SystemEvent::Resume),
        PBT_APMPOWERSTATUSCHANGE => {
            let mut status = SYSTEM_POWER_STATUS::default();
            if unsafe { GetSystemPowerStatus(&mut status) } == 0 || status.ACLineStatus > 1 {
                return None;
            }
            Some(SystemEvent::AcPowerChanged {
                ac_online: status.ACLineStatus == 1,
            })
        }
        PBT_POWERSETTINGCHANGE => setting_change(lparam),
        _ => None,
    }
}

#[must_use]
pub struct PowerNotificationGuard(Vec<HPOWERNOTIFY>);
impl Drop for PowerNotificationGuard {
    fn drop(&mut self) {
        for handle in self.0.drain(..) {
            unsafe {
                PowerSettingUnregisterNotification(handle);
            }
        }
    }
}

#[expect(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "DEVICE_NOTIFY_WINDOW_HANDLE treats HWND as an opaque handle, never as a pointer to a callback structure"
)]
pub fn register_power_notifications(hwnd: *mut c_void) -> PowerNotificationGuard {
    let mut guard = PowerNotificationGuard(Vec::new());
    for setting in [
        GUID_ACDC_POWER_SOURCE,
        GUID_POWER_SAVING_STATUS,
        GUID_BATTERY_PERCENTAGE_REMAINING,
        GUID_POWERSCHEME_PERSONALITY,
    ] {
        let mut handle = null_mut();
        if unsafe {
            PowerSettingRegisterNotification(
                &setting,
                DEVICE_NOTIFY_WINDOW_HANDLE,
                hwnd,
                &mut handle,
            )
        } == 0
        {
            guard.0.push(handle as HPOWERNOTIFY);
        }
    }
    guard
}

// Out-of-context events run on the thread that installed their hook. Keep
// senders on that same thread so distinct tray loops do not replace each other.
thread_local! {
    static HOOKS: RefCell<HashMap<HWINEVENTHOOK, Sender<SystemEvent>>> = RefCell::new(HashMap::new());
}

unsafe extern "system" fn foreground(
    hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    let Some(tx) = HOOKS.with_borrow(|hooks| hooks.get(&hook).cloned()) else {
        return;
    };
    send_foreground(&tx, hwnd);
}

fn send_foreground(tx: &Sender<SystemEvent>, hwnd: HWND) {
    let pid = window_pid(hwnd);
    let (exe_name, full_path) = pid.and_then(process_image).unwrap_or_default();
    let _ = tx.send(SystemEvent::ForegroundAppChanged {
        pid: pid.unwrap_or(0),
        exe_name,
        full_path,
    });
}

fn window_pid(hwnd: HWND) -> Option<u32> {
    let mut pid = 0;
    (!hwnd.is_null() && unsafe { GetWindowThreadProcessId(hwnd, &mut pid) } != 0 && pid != 0)
        .then_some(pid)
}

pub(crate) fn foreground_pid() -> Option<u32> {
    window_pid(unsafe { GetForegroundWindow() })
}

pub(crate) fn process_image(pid: u32) -> Option<(String, String)> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return None;
    }
    let mut path = vec![0u16; 32_768];
    let mut len = path.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut len) };
    unsafe {
        CloseHandle(process);
    }
    if ok == 0 {
        return None;
    }
    let full_path = String::from_utf16_lossy(&path[..len as usize]);
    let exe_name = Path::new(&full_path)
        .file_name()?
        .to_string_lossy()
        .into_owned();
    Some((exe_name, full_path))
}

pub fn list_running_apps() -> Vec<RunningAppInfo> {
    unsafe extern "system" fn visit(hwnd: HWND, state: LPARAM) -> i32 {
        if unsafe {
            IsWindowVisible(hwnd) == 0
                || !GetWindow(hwnd, GW_OWNER).is_null()
                || GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0
        } {
            return 1;
        }
        let Some(pid) = window_pid(hwnd).filter(|&pid| pid != std::process::id()) else {
            return 1;
        };
        let title_capacity = unsafe { GetWindowTextLengthW(hwnd) }.saturating_add(1);
        if title_capacity <= 1 {
            return 1;
        }
        let mut title = vec![0; title_capacity as usize];
        let length = unsafe { GetWindowTextW(hwnd, title.as_mut_ptr(), title_capacity) };
        let window_title = String::from_utf16_lossy(&title[..length.max(0) as usize]);
        if window_title.trim().is_empty() {
            return 1;
        }
        if let Some((exe_name, full_path)) = process_image(pid)
            && !["ryzentunerz.exe", "ryzentunerz-ui.exe"]
                .iter()
                .any(|excluded| exe_name.eq_ignore_ascii_case(excluded))
        {
            // EnumWindows calls this synchronously with our map as its context.
            let apps = unsafe { &mut *(state as *mut HashMap<String, RunningAppInfo>) };
            apps.entry(full_path.to_lowercase())
                .or_insert(RunningAppInfo {
                    pid,
                    exe_name,
                    full_path,
                    window_title,
                });
        }
        1
    }

    let mut apps = HashMap::<String, RunningAppInfo>::new();
    unsafe { EnumWindows(Some(visit), (&raw mut apps) as LPARAM) };
    let mut apps: Vec<RunningAppInfo> = apps.into_values().collect();
    apps.sort_by_cached_key(|app| (app.exe_name.to_lowercase(), app.full_path.to_lowercase()));
    apps
}

#[must_use]
pub struct ForegroundHookGuard(HWINEVENTHOOK);
impl Drop for ForegroundHookGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                UnhookWinEvent(self.0);
            }
            HOOKS.with_borrow_mut(|hooks| hooks.remove(&self.0));
        }
    }
}

pub fn install_foreground_hook(tx: Sender<SystemEvent>) -> ForegroundHookGuard {
    let hook = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            null_mut(),
            Some(foreground),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        )
    };
    if !hook.is_null() {
        send_foreground(&tx, unsafe { GetForegroundWindow() });
        HOOKS.with_borrow_mut(|hooks| hooks.insert(hook, tx));
    }
    ForegroundHookGuard(hook)
}

const TASK_NAME: &str = "RyzenTunerz";

fn schtasks() -> io::Result<Command> {
    let mut buffer = vec![0u16; 32_768];
    let n = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if n == 0 || n >= buffer.len() {
        return Err(io::Error::last_os_error());
    }
    let system_dir = PathBuf::from(OsString::from_wide(&buffer[..n]));
    let mut command = Command::new(system_dir.join("schtasks.exe"));
    command.creation_flags(CREATE_NO_WINDOW);
    Ok(command)
}

fn enabled_in_xml(bytes: &[u8]) -> bool {
    let xml = if bytes.starts_with(&[0xff, 0xfe]) || bytes.get(1) == Some(&0) {
        String::from_utf16_lossy(
            &bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&pair| u16::from_le_bytes(pair))
                .collect::<Vec<_>>(),
        )
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };
    xml.split_once("<Settings>")
        .and_then(|(_, tail)| tail.split_once("</Settings>"))
        .is_some_and(|(settings, _)| !settings.contains("<Enabled>false</Enabled>"))
}

pub fn is_startup_task_enabled() -> bool {
    schtasks()
        .and_then(|mut cmd| cmd.args(["/Query", "/TN", TASK_NAME, "/XML"]).output())
        .is_ok_and(|out| out.status.success() && enabled_in_xml(&out.stdout))
}

pub fn set_startup_task_enabled(
    enabled: bool,
    exe_path: &Path,
    elevated: bool,
) -> Result<(), EventError> {
    let mut command = schtasks()?;
    if enabled {
        command.args(build_schtasks_create_args(TASK_NAME, exe_path, elevated));
    } else {
        command.args(["/Delete", "/TN", TASK_NAME, "/F"]);
    }
    let out = command.output()?;
    if out.status.success() {
        Ok(())
    } else {
        Err(EventError::Task(
            String::from_utf8_lossy(&out.stderr).trim().into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn broadcast_codes_and_payload_validation() {
        assert_eq!(decode_power_broadcast(4, 0), Some(SystemEvent::Suspend));
        for code in [7, 18] {
            assert_eq!(decode_power_broadcast(code, 0), Some(SystemEvent::Resume));
        }
        assert_eq!(decode_power_broadcast(123, 0), None);
        assert_eq!(decode_power_broadcast(32787, 0), None);
        let decode = |guid, length, value| {
            let setting = DwordSetting {
                guid,
                length,
                value,
            };
            decode_power_broadcast(32787, (&raw const setting) as isize)
        };
        assert_eq!(
            decode(GUID_ACDC_POWER_SOURCE, 4, 0),
            Some(SystemEvent::AcPowerChanged { ac_online: true })
        );
        assert_eq!(
            decode(GUID_ACDC_POWER_SOURCE, 4, 1),
            Some(SystemEvent::AcPowerChanged { ac_online: false })
        );
        assert_eq!(decode(GUID_ACDC_POWER_SOURCE, 1, 1), None);
        assert_eq!(
            decode(GUID_POWER_SAVING_STATUS, 4, 1),
            Some(SystemEvent::PowerModeChanged)
        );
        assert_eq!(decode(GUID::default(), 4, 1), None);
        assert_eq!(
            decode(GUID_BATTERY_PERCENTAGE_REMAINING, 4, 100),
            Some(SystemEvent::BatteryPercentageChanged { percent: 100 })
        );
        assert_eq!(decode(GUID_BATTERY_PERCENTAGE_REMAINING, 4, 101), None);
        assert_eq!(decode(GUID_BATTERY_PERCENTAGE_REMAINING, 1, 50), None);
        #[repr(C)]
        struct GuidSetting {
            guid: GUID,
            length: u32,
            value: GUID,
        }
        let valid_scheme = GuidSetting {
            guid: GUID_POWERSCHEME_PERSONALITY,
            length: size_of::<GUID>() as u32,
            value: GUID::default(),
        };
        assert_eq!(
            decode_power_broadcast(32787, (&raw const valid_scheme) as isize),
            Some(SystemEvent::PowerModeChanged)
        );
        assert_eq!(decode(GUID_POWERSCHEME_PERSONALITY, 4, 0), None);
    }
    #[test]
    fn query_checks_task_settings_not_trigger_or_localized_status() {
        let xml = "<LogonTrigger><Enabled>true</Enabled></LogonTrigger><Settings><Enabled>false</Enabled></Settings>";
        assert!(!enabled_in_xml(xml.as_bytes()));
        let utf16: Vec<_> = xml
            .replace("false", "true")
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert!(enabled_in_xml(&utf16));
        assert!(!enabled_in_xml(b""));
    }
}
