use std::{
    io,
    mem::size_of,
    ptr::{null, null_mut},
    slice,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use ryzentunerz_common::{OsdConfig, OsdCorner, OsdMetrics};
use windows_sys::{
    Win32::{
        Foundation::{
            COLORREF, CloseHandle, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE,
            WAIT_FAILED, WAIT_OBJECT_0, WPARAM,
        },
        Graphics::Gdi::{
            AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER,
            BLENDFUNCTION, CreateCompatibleDC, CreateDIBSection, CreateFontIndirectW,
            DIB_RGB_COLORS, DT_END_ELLIPSIS, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER,
            DeleteDC, DeleteObject, DrawTextW, FW_MEDIUM, FW_SEMIBOLD, GdiFlush, HDC, HGDIOBJ,
            LOGFONTW, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
        },
        System::{
            LibraryLoader::GetModuleHandleW,
            Threading::{CreateEventW, SetEvent},
        },
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, HTTRANSPARENT,
            MA_NOACTIVATE, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE,
            PeekMessageW, PostQuitMessage, QS_ALLINPUT, RegisterClassW, SPI_GETWORKAREA,
            SW_SHOWNOACTIVATE, ShowWindow, SystemParametersInfoW, ULW_ALPHA, USER_TIMER_MAXIMUM,
            USER_TIMER_MINIMUM, UnregisterClassW, UpdateLayeredWindow, WM_CLOSE, WM_MOUSEACTIVATE,
            WM_NCHITTEST, WM_QUIT, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
            WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
        },
    },
    core::w,
};

use super::etw::{FrameCapture, FrameStats};

const WIDTH: i32 = 320;
const HEADER_HEIGHT: i32 = 36;
const ROW_HEIGHT: i32 = 23;
const MAX_ROWS: i32 = 7;
const FOOTER_HEIGHT: i32 = 8;
const MAX_HEIGHT: i32 = HEADER_HEIGHT + MAX_ROWS * ROW_HEIGHT + FOOTER_HEIGHT;
const PADDING: i32 = 13;
const MARGIN: i32 = 16;
const CHARCOAL: u32 = 0xff141416;
const BORDER: u32 = 0xff323236;
const TEXT: COLORREF = rgb(239, 239, 240);
const MUTED: COLORREF = rgb(167, 167, 173);
const AMBER: COLORREF = rgb(236, 188, 108);
const RED: COLORREF = rgb(255, 120, 122);
const CLASS_NAME: *const u16 = w!("RyzenTunerzOsdOverlay");

const fn rgb(red: u8, green: u8, blue: u8) -> COLORREF {
    red as u32 | ((green as u32) << 8) | ((blue as u32) << 16)
}

#[derive(Debug, PartialEq, Eq)]
struct OsdRow {
    label: &'static str,
    value: String,
    color: COLORREF,
}

fn format_osd_rows(
    config: &OsdConfig,
    metrics: &OsdMetrics,
    etw_stats: Option<FrameStats>,
) -> Vec<OsdRow> {
    let mut rows = Vec::with_capacity(MAX_ROWS as usize);
    let mut push = |label, value, color| {
        rows.push(OsdRow {
            label,
            value,
            color,
        })
    };
    let missing = || "--".into();
    if config.show_fps {
        let fps = metrics.fps.or(etw_stats.map(|stats| stats.fps));
        push(
            "FPS",
            fps.map_or_else(missing, |fps| format!("{fps:.0}")),
            TEXT,
        );
    }
    if config.show_frametime {
        let time = metrics
            .frametime_ms
            .or(etw_stats.map(|stats| stats.frametime_ms));
        let low = metrics
            .low_1pct_fps
            .or(etw_stats.map(|stats| stats.low_1pct_fps));
        let frametime = match (time, low) {
            (Some(time), Some(low)) => format!("{time:.1} ms  |  1% {low:.0}"),
            (Some(time), None) => format!("{time:.1} ms"),
            (None, Some(low)) => format!("--  |  1% {low:.0}"),
            (None, None) => missing(),
        };
        push("Frametime", frametime, TEXT);
    }
    if config.show_cpu_temp {
        let color = match metrics.cpu_temp_c {
            Some(temp) if temp >= 92.0 => RED,
            Some(temp) if temp >= 85.0 => AMBER,
            _ => TEXT,
        };
        let temp = metrics
            .cpu_temp_c
            .map_or_else(missing, |temp| format!("{temp:.1} C"));
        push("CPU temp", temp, color);
    }
    if config.show_power {
        let power = metrics
            .power_w
            .map_or_else(missing, |power| format!("{power:.1} W"));
        push("Power draw", power, TEXT);
    }
    if config.show_cpu_clock {
        let clock = match (metrics.cpu_avg_mhz, metrics.cpu_peak_mhz) {
            (Some(avg), Some(peak)) => format!("{avg:.0} / {peak:.0} MHz"),
            (Some(value), None) | (None, Some(value)) => format!("{value:.0} MHz"),
            (None, None) => missing(),
        };
        push("CPU speed", clock, TEXT);
    }
    if config.show_cpu_usage {
        let usage = metrics
            .cpu_usage_percent
            .map_or_else(missing, |usage| format!("{usage:.1} %"));
        push("CPU usage", usage, TEXT);
    }
    if config.show_power_source {
        let source = if metrics.ac_online {
            "AC".into()
        } else {
            metrics
                .battery_percent
                .map_or_else(|| "Battery".into(), |percent| format!("Battery {percent}%"))
        };
        push("Power source", source, TEXT);
    }
    rows
}

fn compute_overlay_rect(
    work_area: RECT,
    width: i32,
    height: i32,
    corner: OsdCorner,
    margin: i32,
) -> RECT {
    let available_width = (work_area.right - work_area.left).max(0);
    let available_height = (work_area.bottom - work_area.top).max(0);
    let width = width.clamp(0, available_width);
    let height = height.clamp(0, available_height);
    let margin_x = margin.clamp(0, (available_width - width) / 2);
    let margin_y = margin.clamp(0, (available_height - height) / 2);
    let left = match corner {
        OsdCorner::TopLeft | OsdCorner::BottomLeft => work_area.left + margin_x,
        OsdCorner::TopRight | OsdCorner::BottomRight => work_area.right - margin_x - width,
    };
    let top = match corner {
        OsdCorner::TopLeft | OsdCorner::TopRight => work_area.top + margin_y,
        OsdCorner::BottomLeft | OsdCorner::BottomRight => work_area.bottom - margin_y - height,
    };
    RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

fn restore_card_alpha(pixels: &mut [u32], width: usize, height: usize) {
    if width < 3 || height < 3 {
        pixels.fill(0);
        return;
    }
    for (y, row) in pixels.chunks_exact_mut(width).take(height).enumerate() {
        if y == 0 || y == height - 1 {
            row.fill(0);
        } else {
            row[0] = 0;
            row[width - 1] = 0;
            for pixel in &mut row[1..width - 1] {
                *pixel |= 0xff00_0000;
            }
        }
    }
}

struct Content {
    config: OsdConfig,
    metrics: OsdMetrics,
    capture: Option<Arc<FrameCapture>>,
}

struct WakeEvent(HANDLE);

// An event handle supports concurrent wait and signal calls. The shared state keeps
// it open until both the controller and the window thread release their references.
unsafe impl Send for WakeEvent {}
unsafe impl Sync for WakeEvent {}

impl Drop for WakeEvent {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

struct Shared {
    content: Mutex<Content>,
    wake: WakeEvent,
    stopping: AtomicBool,
}

impl Shared {
    fn frame(&self) -> (OsdConfig, OsdMetrics, Option<FrameStats>) {
        let content = self.content.lock().unwrap_or_else(|err| err.into_inner());
        let stats = content.capture.as_ref().and_then(|capture| {
            capture.select_target(
                content.metrics.foreground_pid,
                content.metrics.foreground_exe.as_deref(),
            );
            capture.flush();
            capture.stats()
        });
        (content.config.clone(), content.metrics.clone(), stats)
    }
}

pub(super) struct OverlayWindow {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl OverlayWindow {
    pub(super) fn start(config: &OsdConfig) -> io::Result<Self> {
        let event = unsafe { CreateEventW(null(), 0, 0, null()) };
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        let shared = Arc::new(Shared {
            content: Mutex::new(Content {
                config: config.clone(),
                metrics: OsdMetrics::default(),
                capture: None,
            }),
            wake: WakeEvent(event),
            stopping: AtomicBool::new(false),
        });
        let (ready, started) = mpsc::sync_channel(1);
        let worker_state = Arc::clone(&shared);
        let worker = thread::Builder::new()
            .name("ryzentunerz-osd-window".into())
            .spawn(move || run_window(&worker_state, ready))?;
        let window = Self {
            shared,
            worker: Some(worker),
        };
        started.recv().map_err(io::Error::other)??;
        Ok(window)
    }

    pub(super) fn is_running(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
    }

    pub(super) fn configure(&self, config: &OsdConfig, capture: Option<Arc<FrameCapture>>) {
        let mut content = self
            .shared
            .content
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let capture_changed = match (&content.capture, &capture) {
            (Some(old), Some(new)) => !Arc::ptr_eq(old, new),
            (None, None) => false,
            _ => true,
        };
        if content.config != *config || capture_changed {
            content.config = config.clone();
            content.capture = capture;
            unsafe { SetEvent(self.shared.wake.0) };
        }
    }

    pub(super) fn update(&self, metrics: &OsdMetrics) {
        let mut content = self
            .shared
            .content
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if let Some(capture) = &content.capture {
            capture.select_target(metrics.foreground_pid, metrics.foreground_exe.as_deref());
            capture.flush();
        }
        content.metrics.clone_from(metrics);
    }
}

impl Drop for OverlayWindow {
    fn drop(&mut self) {
        self.shared.stopping.store(true, Ordering::Release);
        unsafe { SetEvent(self.shared.wake.0) };
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn run_window(shared: &Shared, ready: mpsc::SyncSender<io::Result<()>>) {
    let mut window = match NativeWindow::new() {
        Ok(window) => window,
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    };
    let (config, metrics, stats) = shared.frame();
    if let Err(err) = window.paint(&config, &metrics, stats) {
        let _ = ready.send(Err(err));
        return;
    }
    unsafe { ShowWindow(window.hwnd, SW_SHOWNOACTIVATE) };
    if ready.send(Ok(())).is_err() {
        return;
    }

    let mut deadline = Instant::now() + refresh_period(&config);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let timeout = if remaining.is_zero() {
            0
        } else {
            remaining.as_millis().max(1) as u32
        };
        let result = unsafe {
            MsgWaitForMultipleObjectsEx(
                1,
                &shared.wake.0,
                timeout,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            )
        };
        if result == WAIT_FAILED || shared.stopping.load(Ordering::Acquire) {
            return;
        }
        let mut message = MSG::default();
        // Bound each batch so message traffic can't delay refreshes indefinitely.
        for _ in 0..64 {
            if unsafe { PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) } == 0 {
                break;
            }
            if message.message == WM_QUIT {
                return;
            }
            unsafe { DispatchMessageW(&message) };
        }
        if result == WAIT_OBJECT_0 || Instant::now() >= deadline {
            let (config, metrics, stats) = shared.frame();
            let _ = window.paint(&config, &metrics, stats);
            deadline = Instant::now() + refresh_period(&config);
        }
    }
}

fn refresh_period(config: &OsdConfig) -> Duration {
    Duration::from_millis(u64::from(
        config
            .refresh_ms
            .clamp(USER_TIMER_MINIMUM, USER_TIMER_MAXIMUM),
    ))
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_CLOSE => {
            unsafe { PostQuitMessage(0) };
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

struct NativeWindow {
    hwnd: HWND,
    instance: HINSTANCE,
    surface: CardSurface,
}

impl NativeWindow {
    fn new() -> io::Result<Self> {
        let surface = CardSurface::new()?;
        let instance = unsafe { GetModuleHandleW(null()) };
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        if unsafe { RegisterClassW(&class) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW,
                CLASS_NAME,
                w!("RyzenTunerz OSD"),
                WS_POPUP,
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
            let err = io::Error::last_os_error();
            unsafe { UnregisterClassW(CLASS_NAME, instance) };
            return Err(err);
        }
        Ok(Self {
            hwnd,
            instance,
            surface,
        })
    }

    fn paint(
        &mut self,
        config: &OsdConfig,
        metrics: &OsdMetrics,
        stats: Option<FrameStats>,
    ) -> io::Result<()> {
        let mut area = RECT::default();
        if unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut area as *mut RECT).cast(), 0) }
            == 0
        {
            return Err(io::Error::last_os_error());
        }
        let rows = format_osd_rows(config, metrics, stats);
        let height = HEADER_HEIGHT + rows.len() as i32 * ROW_HEIGHT + FOOTER_HEIGHT;
        let rect = compute_overlay_rect(area, WIDTH, height, config.corner, MARGIN);
        let position = POINT {
            x: rect.left,
            y: rect.top,
        };
        let size = SIZE {
            cx: rect.right - rect.left,
            cy: rect.bottom - rect.top,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: (u16::from(config.opacity_percent.clamp(30, 100)) * 255 / 100)
                as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let profile = config.show_profile.then_some(metrics.profile_name.as_str());
        self.surface.draw(height, profile, &rows);
        // The offscreen DIB is the back buffer. Windows copies the completed image into
        // the layered window's backing store in one operation.
        let result = unsafe {
            UpdateLayeredWindow(
                self.hwnd,
                null_mut(),
                &position,
                &size,
                self.surface.dc,
                &POINT::default(),
                0,
                &blend,
                ULW_ALPHA,
            )
        };
        if result == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

impl Drop for NativeWindow {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.hwnd);
            UnregisterClassW(CLASS_NAME, self.instance);
        }
    }
}

struct CardSurface {
    dc: HDC,
    bitmap: HGDIOBJ,
    original_bitmap: HGDIOBJ,
    pixels: *mut u32,
    label_font: HGDIOBJ,
    value_font: HGDIOBJ,
}

impl CardSurface {
    fn new() -> io::Result<Self> {
        let dc = unsafe { CreateCompatibleDC(null_mut()) };
        if dc.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut surface = Self {
            dc,
            bitmap: null_mut(),
            original_bitmap: null_mut(),
            pixels: null_mut(),
            label_font: null_mut(),
            value_font: null_mut(),
        };
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: WIDTH,
                biHeight: -MAX_HEIGHT,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = null_mut();
        surface.bitmap =
            unsafe { CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0) };
        if surface.bitmap.is_null() || pixels.is_null() {
            return Err(io::Error::last_os_error());
        }
        surface.pixels = pixels.cast();
        surface.original_bitmap = unsafe { SelectObject(dc, surface.bitmap) };
        if surface.original_bitmap.is_null() {
            return Err(io::Error::last_os_error());
        }
        surface.label_font = create_font(13, FW_MEDIUM)?;
        surface.value_font = create_font(15, FW_SEMIBOLD)?;
        unsafe { SetBkMode(dc, TRANSPARENT as i32) };
        Ok(surface)
    }

    fn draw(&mut self, height: i32, profile: Option<&str>, rows: &[OsdRow]) {
        let width = WIDTH as usize;
        let height = height as usize;
        let pixels = unsafe { slice::from_raw_parts_mut(self.pixels, width * height) };
        for (y, row) in pixels.chunks_exact_mut(width).enumerate() {
            row.fill(0);
            if y == 0 || y == height - 1 {
                continue;
            }
            row[1..width - 1].fill(if y == 1 || y == height - 2 {
                BORDER
            } else {
                CHARCOAL
            });
            row[1] = BORDER;
            row[width - 2] = BORDER;
        }
        let line = (HEADER_HEIGHT - 4) as usize * width;
        pixels[line + PADDING as usize..line + width - PADDING as usize].fill(BORDER);

        let title = text_rect(PADDING, 2, 146, HEADER_HEIGHT - 4);
        let profile_rect = text_rect(146, 2, WIDTH - PADDING, HEADER_HEIGHT - 4);
        let original_font = unsafe { SelectObject(self.dc, self.value_font) };
        draw_text(self.dc, "RYZENTUNERZ", title, TEXT, 0);
        unsafe { SelectObject(self.dc, self.label_font) };
        if let Some(profile) = profile {
            draw_text(self.dc, profile, profile_rect, MUTED, DT_RIGHT);
        }
        for (index, row) in rows.iter().enumerate() {
            let top = HEADER_HEIGHT + index as i32 * ROW_HEIGHT;
            let label = text_rect(PADDING, top, 130, top + ROW_HEIGHT);
            let value = text_rect(130, top, WIDTH - PADDING, top + ROW_HEIGHT);
            unsafe { SelectObject(self.dc, self.label_font) };
            draw_text(self.dc, row.label, label, MUTED, 0);
            unsafe { SelectObject(self.dc, self.value_font) };
            draw_text(self.dc, &row.value, value, row.color, DT_RIGHT);
        }
        unsafe {
            SelectObject(self.dc, original_font);
            GdiFlush();
        }
        // GDI writes RGB without preserving the DIB's alpha byte.
        let pixels = unsafe { slice::from_raw_parts_mut(self.pixels, width * height) };
        restore_card_alpha(pixels, width, height);
    }
}

impl Drop for CardSurface {
    fn drop(&mut self) {
        unsafe {
            if !self.original_bitmap.is_null() {
                SelectObject(self.dc, self.original_bitmap);
            }
            DeleteDC(self.dc);
            for object in [self.bitmap, self.label_font, self.value_font] {
                if !object.is_null() {
                    DeleteObject(object);
                }
            }
        }
    }
}

fn create_font(height: i32, weight: u32) -> io::Result<HGDIOBJ> {
    let mut font = LOGFONTW {
        lfHeight: -height,
        lfWeight: weight as i32,
        lfQuality: ANTIALIASED_QUALITY,
        ..Default::default()
    };
    for (slot, character) in font.lfFaceName.iter_mut().zip("Bahnschrift".encode_utf16()) {
        *slot = character;
    }
    let handle = unsafe { CreateFontIndirectW(&font) };
    if handle.is_null() {
        Err(io::Error::last_os_error())
    } else {
        Ok(handle)
    }
}

fn text_rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

fn draw_text(dc: HDC, text: &str, mut rect: RECT, color: COLORREF, alignment: u32) {
    let text: Vec<u16> = text.encode_utf16().collect();
    if !text.is_empty() {
        unsafe {
            SetTextColor(dc, color);
            DrawTextW(
                dc,
                text.as_ptr(),
                text.len() as i32,
                &mut rect,
                alignment | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_rows_follow_config_order_and_caller_data_overrides_etw() {
        let config = OsdConfig {
            show_power_source: true,
            ..OsdConfig::default()
        };
        let metrics = OsdMetrics {
            fps: Some(118.0),
            cpu_temp_c: Some(68.4),
            power_w: Some(34.8),
            cpu_avg_mhz: Some(3950.0),
            cpu_peak_mhz: Some(4420.0),
            cpu_usage_percent: Some(42.5),
            battery_percent: Some(64),
            ..OsdMetrics::default()
        };
        let etw = FrameStats {
            fps: 110.0,
            frametime_ms: 8.5,
            low_1pct_fps: 92.0,
        };
        let rows = format_osd_rows(&config, &metrics, Some(etw));
        let pairs: Vec<_> = rows
            .iter()
            .map(|row| (row.label, row.value.as_str()))
            .collect();
        assert_eq!(
            pairs,
            [
                ("FPS", "118"),
                ("Frametime", "8.5 ms  |  1% 92"),
                ("CPU temp", "68.4 C"),
                ("Power draw", "34.8 W"),
                ("CPU speed", "3950 / 4420 MHz"),
                ("CPU usage", "42.5 %"),
                ("Power source", "Battery 64%"),
            ]
        );
        let live_fps = format_osd_rows(&config, &OsdMetrics::default(), Some(etw));
        assert_eq!(live_fps[0].value, "110");
    }

    #[test]
    fn hides_disabled_rows_and_formats_missing_and_partial_data() {
        let config = OsdConfig {
            show_fps: false,
            show_cpu_temp: false,
            show_power: false,
            show_cpu_usage: false,
            show_power_source: true,
            ..OsdConfig::default()
        };
        let mut metrics = OsdMetrics {
            ac_online: true,
            ..OsdMetrics::default()
        };
        let rows = format_osd_rows(&config, &metrics, None);
        let pairs: Vec<_> = rows
            .iter()
            .map(|row| (row.label, row.value.as_str()))
            .collect();
        assert_eq!(
            pairs,
            [
                ("Frametime", "--"),
                ("CPU speed", "--"),
                ("Power source", "AC")
            ]
        );
        metrics.frametime_ms = Some(16.7);
        metrics.cpu_peak_mhz = Some(4200.0);
        metrics.ac_online = false;
        let rows = format_osd_rows(&config, &metrics, None);
        assert_eq!(rows[0].value, "16.7 ms");
        assert_eq!(rows[1].value, "4200 MHz");
        assert_eq!(rows[2].value, "Battery");
    }

    #[test]
    fn highlights_temperature_at_thresholds() {
        for (temperature, expected) in [(84.9, TEXT), (85.0, AMBER), (91.9, AMBER), (92.0, RED)] {
            let metrics = OsdMetrics {
                cpu_temp_c: Some(temperature),
                ..OsdMetrics::default()
            };
            assert_eq!(
                format_osd_rows(&OsdConfig::default(), &metrics, None)[2].color,
                expected
            );
        }
    }

    #[test]
    fn anchors_all_four_corners_inside_an_offset_work_area() {
        let area = RECT {
            left: -100,
            top: 50,
            right: 900,
            bottom: 650,
        };
        for (corner, x, y) in [
            (OsdCorner::TopLeft, -84, 66),
            (OsdCorner::TopRight, 564, 66),
            (OsdCorner::BottomLeft, -84, 534),
            (OsdCorner::BottomRight, 564, 534),
        ] {
            let rect = compute_overlay_rect(area, 320, 100, corner, 16);
            assert_eq!(
                (rect.left, rect.top, rect.right, rect.bottom),
                (x, y, x + 320, y + 100)
            );
        }
    }

    #[test]
    fn clips_oversized_rectangles_to_the_work_area() {
        let area = RECT {
            left: 10,
            top: 20,
            right: 70,
            bottom: 90,
        };
        let rect = compute_overlay_rect(area, 320, 100, OsdCorner::BottomRight, 16);
        assert_eq!(
            (rect.left, rect.top, rect.right, rect.bottom),
            (10, 20, 70, 90)
        );
    }

    #[test]
    fn restores_gdi_text_alpha_without_coloring_the_transparent_inset() {
        let mut pixels = [0; 20];
        pixels[6] = BORDER;
        pixels[7] = 0x00d0_d1d2;
        pixels[8] = CHARCOAL;
        pixels[12] = 0x0014_1416;
        restore_card_alpha(&mut pixels, 5, 4);
        assert_eq!(
            pixels,
            [
                0,
                0,
                0,
                0,
                0,
                0,
                BORDER,
                0xffd0_d1d2,
                CHARCOAL,
                0,
                0,
                0xff00_0000,
                CHARCOAL,
                0xff00_0000,
                0,
                0,
                0,
                0,
                0,
                0,
            ]
        );
    }
}
