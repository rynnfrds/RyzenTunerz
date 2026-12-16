use super::{MenuItem, TrayCommand, TrayViewModel, icon_pixels};
use crate::events::{
    SystemEvent, decode_power_broadcast, install_foreground_hook, register_power_notifications,
};
use ryzentunerz_common::ProfileKind;
use std::{
    cell::{Cell, RefCell},
    io,
    ptr::{null, null_mut},
    rc::Rc,
    sync::mpsc::{self, Receiver, Sender},
    thread::{self, JoinHandle},
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, POINT},
        Graphics::Gdi::{
            BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
            DeleteObject,
        },
        System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

const TRAY_EVENT: u32 = WM_APP + 1;
const UPDATE: u32 = WM_APP + 2;

pub struct TrayHandle {
    hwnd: usize,
    updates: Sender<TrayViewModel>,
    thread: Option<JoinHandle<()>>,
}
impl TrayHandle {
    pub fn update_view_model(&self, model: TrayViewModel) {
        if self.updates.send(model).is_ok() {
            unsafe {
                PostMessageW(self.hwnd as HWND, UPDATE, 0, 0);
            }
        }
    }

    pub fn quit(&self) {
        if self.thread.as_ref().is_some_and(|t| !t.is_finished()) {
            unsafe {
                PostMessageW(self.hwnd as HWND, WM_CLOSE, 0, 0);
            }
        }
    }
}

impl Drop for TrayHandle {
    fn drop(&mut self) {
        self.quit();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub struct TrayController;
impl TrayController {
    pub fn spawn(
        initial: TrayViewModel,
        commands: Sender<TrayCommand>,
        events: Option<Sender<SystemEvent>>,
    ) -> io::Result<TrayHandle> {
        spawn_tray_thread(initial, commands, events)
    }
}

/// Returns after the hidden top-level window and shell icon are ready.
pub fn spawn_tray_thread(
    initial: TrayViewModel,
    commands: Sender<TrayCommand>,
    events: Option<Sender<SystemEvent>>,
) -> io::Result<TrayHandle> {
    let (tx, rx) = mpsc::channel();
    let (ready, started) = mpsc::channel();
    let thread = thread::Builder::new()
        .name("RyzenTunerz tray".into())
        .spawn(move || {
            if let Err(error) = run(initial, commands, events, rx, &ready) {
                let _ = ready.send(Err(error));
            }
        })?;
    let hwnd = started
        .recv()
        .map_err(|_| io::Error::other("Tray thread stopped before creating the window"))??;
    Ok(TrayHandle {
        hwnd,
        updates: tx,
        thread: Some(thread),
    })
}

struct Icon(HICON);
impl Drop for Icon {
    fn drop(&mut self) {
        unsafe {
            DestroyIcon(self.0);
        }
    }
}
impl Icon {
    fn create(kind: ProfileKind) -> io::Result<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: 16,
                biHeight: -16,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = null_mut();
        unsafe {
            let color =
                CreateDIBSection(null_mut(), &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if color.is_null() {
                return Err(io::Error::last_os_error());
            }
            let pixels = icon_pixels(kind);
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast(), pixels.len());
            let mask = CreateBitmap(16, 16, 1, 1, [0u16; 16].as_ptr().cast());
            if mask.is_null() {
                let error = io::Error::last_os_error();
                DeleteObject(color);
                return Err(error);
            }
            let icon = CreateIconIndirect(&ICONINFO {
                fIcon: 1,
                hbmMask: mask,
                hbmColor: color,
                ..Default::default()
            });
            let result = if icon.is_null() {
                Err(io::Error::last_os_error())
            } else {
                Ok(Self(icon))
            };
            // CreateIconIndirect has copied both bitmaps.
            DeleteObject(mask);
            DeleteObject(color);
            result
        }
    }
}

struct Popup(HMENU);
impl Drop for Popup {
    fn drop(&mut self) {
        unsafe {
            DestroyMenu(self.0);
        }
    }
}
impl Popup {
    fn build(items: &[MenuItem], commands: &mut Vec<TrayCommand>) -> io::Result<Self> {
        use MenuItem::*;
        let handle = unsafe { CreatePopupMenu() };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let menu = Self(handle);
        for item in items {
            let mut child = None;
            let (label, id, flags) = match item {
                Header(title) => (title.as_str(), 0, MF_GRAYED),
                Separator => ("", 0, MF_SEPARATOR),
                Submenu(title, items) if items.is_empty() => (*title, 0, MF_GRAYED),
                Submenu(title, items) => {
                    let popup = Self::build(items, commands)?;
                    let id = popup.0 as usize;
                    child = Some(popup);
                    (*title, id, MF_POPUP)
                }
                Radio(label, command, _) | Toggle(label, command, _) | Action(label, command) => {
                    commands.push(command.clone());
                    let flags = if matches!(item, Toggle(_, _, true)) {
                        MF_CHECKED
                    } else {
                        MF_STRING
                    };
                    (label.as_str(), commands.len(), flags)
                }
            };
            let text: Vec<u16> = label.replace('&', "&&").encode_utf16().chain([0]).collect();
            if unsafe { AppendMenuW(menu.0, flags, id, text.as_ptr()) } == 0 {
                return Err(io::Error::last_os_error());
            }
            // A successfully attached submenu is owned by its parent.
            if let Some(popup) = child {
                std::mem::forget(popup);
            }
            if matches!(item, Radio(_, _, true)) {
                let id = id as u32;
                unsafe {
                    CheckMenuRadioItem(menu.0, id, id, id, MF_BYCOMMAND);
                }
            }
        }
        Ok(menu)
    }
}

struct Window {
    hwnd: HWND,
    model: RefCell<TrayViewModel>,
    icon: RefCell<Icon>,
    commands: Sender<TrayCommand>,
    updates: Receiver<TrayViewModel>,
    events: Option<Sender<SystemEvent>>,
    taskbar_created: u32,
    menu_open: Cell<bool>,
}

// Each thread owns one window. Clone the Rc before invoking Win32 because
// TrackPopupMenu can dispatch nested messages, including updates and shutdown.
thread_local! {
    static WINDOW: RefCell<Option<Rc<Window>>> = const { RefCell::new(None) };
}

impl Window {
    fn notify(&self, operation: u32) -> io::Result<()> {
        let data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: TRAY_EVENT,
            hIcon: self.icon.borrow().0,
            szTip: self.model.borrow().tooltip(),
            ..Default::default()
        };
        if unsafe { Shell_NotifyIconW(operation, &data) } == 0 {
            return Err(io::Error::other("Shell_NotifyIconW failed"));
        }
        Ok(())
    }

    fn update(&self) {
        if let Some(model) = self.updates.try_iter().last() {
            let changed = model.active_profile_kind != self.model.borrow().active_profile_kind;
            let old = if changed {
                Icon::create(model.active_profile_kind)
                    .ok()
                    .map(|icon| self.icon.replace(icon))
            } else {
                None
            };
            self.model.replace(model);
            let _ = self.notify(NIM_MODIFY);
            drop(old);
        }
    }

    fn show_menu(&self) {
        if self.menu_open.replace(true) {
            return;
        }
        let items = self.model.borrow().menu();
        let mut commands = Vec::new();
        if let Ok(popup) = Popup::build(&items, &mut commands) {
            let mut point = POINT::default();
            let id = unsafe {
                GetCursorPos(&mut point);
                SetForegroundWindow(self.hwnd);
                let selected = TrackPopupMenu(
                    popup.0,
                    TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                    point.x,
                    point.y,
                    0,
                    self.hwnd,
                    null(),
                );
                PostMessageW(self.hwnd, WM_NULL, 0, 0);
                selected
            };
            if id > 0
                && let Some(command) = commands.get(id as usize - 1)
            {
                let _ = self.commands.send(command.clone());
            }
        }
        self.menu_open.set(false);
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> isize {
    let window = WINDOW.with_borrow(Clone::clone);
    if let Some(window) = window.filter(|window| window.hwnd == hwnd) {
        match msg {
            WM_POWERBROADCAST => {
                if let Some(tx) = &window.events
                    && let Some(event) = decode_power_broadcast(wparam, lparam)
                {
                    let _ = tx.send(event);
                }
                return 1;
            }
            TRAY_EVENT => {
                match lparam as u32 {
                    WM_RBUTTONUP | WM_CONTEXTMENU => window.show_menu(),
                    WM_LBUTTONDBLCLK => {
                        let _ = window.commands.send(TrayCommand::OpenSettings);
                    }
                    _ => {}
                }
                return 0;
            }
            UPDATE => {
                window.update();
                return 0;
            }
            WM_CLOSE => {
                unsafe {
                    if window.menu_open.get() {
                        EndMenu();
                    }
                    PostQuitMessage(0);
                }
                return 0;
            }
            _ if msg != 0 && msg == window.taskbar_created => {
                let _ = window.notify(NIM_ADD);
                return 0;
            }
            _ => {}
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn run(
    initial: TrayViewModel,
    commands: Sender<TrayCommand>,
    events: Option<Sender<SystemEvent>>,
    updates: Receiver<TrayViewModel>,
    ready: &Sender<io::Result<usize>>,
) -> io::Result<()> {
    let icon = Icon::create(initial.active_profile_kind)?;
    let name: Vec<u16> = format!("RyzenTunerzTray-{}", unsafe { GetCurrentThreadId() })
        .encode_utf16()
        .chain([0])
        .collect();
    let instance = unsafe { GetModuleHandleW(null()) };
    let class = WNDCLASSW {
        hInstance: instance,
        lpszClassName: name.as_ptr(),
        lpfnWndProc: Some(procedure),
        ..Default::default()
    };
    if unsafe { RegisterClassW(&class) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // A message-only window does not receive suspend/resume broadcasts.
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            name.as_ptr(),
            w!("RyzenTunerz"),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        )
    };
    if hwnd.is_null() {
        let error = io::Error::last_os_error();
        unsafe {
            UnregisterClassW(name.as_ptr(), instance);
        }
        return Err(error);
    }
    let window = Rc::new(Window {
        hwnd,
        model: RefCell::new(initial),
        icon: RefCell::new(icon),
        commands,
        events,
        updates,
        taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
        menu_open: Cell::new(false),
    });
    WINDOW.set(Some(window.clone()));
    let result = window.notify(NIM_ADD);
    if result.is_ok() {
        let _notifications = window
            .events
            .as_ref()
            .map(|_| register_power_notifications(hwnd));
        let _foreground = window.events.clone().map(install_foreground_hook);
        if ready.send(Ok(hwnd as usize)).is_ok() {
            let mut msg = MSG::default();
            unsafe {
                while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
        let _ = window.notify(NIM_DELETE);
    }
    WINDOW.set(None);
    unsafe {
        DestroyWindow(hwnd);
        UnregisterClassW(name.as_ptr(), instance);
    }
    result
}
