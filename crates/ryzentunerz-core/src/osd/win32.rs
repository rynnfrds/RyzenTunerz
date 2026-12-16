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

use ryzentunerz_common::{OsdConfig, OsdCorner, OsdLayout, OsdMetrics};
use windows_sys::{
    Win32::{
        Foundation::{
            COLORREF, CloseHandle, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE,
            WAIT_FAILED, WAIT_OBJECT_0, WPARAM,
        },
        Graphics::Gdi::{
            AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER,
            BLENDFUNCTION, CreateCompatibleDC, CreateDIBSection, CreateFontIndirectW,
            DIB_RGB_COLORS, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DeleteDC,
            DeleteObject, DrawTextW, FW_MEDIUM, FW_SEMIBOLD, GdiFlush, GetTextExtentPoint32W, HDC,
            HGDIOBJ, LOGFONTW, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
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

const MAX_WIDTH: i32 = 1440;
const MAX_HEIGHT: i32 = 320;
const MIN_STACKED_WIDTH: i32 = 190;
const MARGIN: i32 = 16;

const BG_RGB: (u8, u8, u8) = (0x14, 0x14, 0x16);
const BORDER_RGB: (u8, u8, u8) = (0x32, 0x32, 0x36);
const SHADOW_RGB: (u8, u8, u8) = (0x08, 0x08, 0x0A);
const TEXT_RGB: (u8, u8, u8) = (242, 242, 244);
const MUTED_RGB: (u8, u8, u8) = (176, 176, 184);
const AMBER_RGB: (u8, u8, u8) = (236, 188, 108);
const RED_RGB: (u8, u8, u8) = (255, 120, 122);

const fn colorref(rgb: (u8, u8, u8)) -> COLORREF {
    rgb.0 as u32 | ((rgb.1 as u32) << 8) | ((rgb.2 as u32) << 16)
}

const TEXT: COLORREF = colorref(TEXT_RGB);
const MUTED: COLORREF = colorref(MUTED_RGB);
const AMBER: COLORREF = colorref(AMBER_RGB);
const RED: COLORREF = colorref(RED_RGB);

const CLASS_NAME: *const u16 = w!("RyzenTunerzOsdOverlay");

#[derive(Debug, PartialEq, Eq)]
struct OsdRow {
    label: &'static str,
    value: String,
    color: COLORREF,
}

#[derive(Debug, PartialEq, Eq)]
struct OsdSegment {
    tag: &'static str,
    value: String,
    color: COLORREF,
}

fn temp_color(temp_c: Option<f32>) -> COLORREF {
    match temp_c {
        Some(temp) if temp >= 92.0 => RED,
        Some(temp) if temp >= 85.0 => AMBER,
        _ => TEXT,
    }
}

fn format_power_source(metrics: &OsdMetrics, compact: bool) -> String {
    if metrics.ac_online {
        "AC".into()
    } else if compact {
        metrics
            .battery_percent
            .map_or_else(|| "BAT".into(), |percent| format!("BAT {percent}%"))
    } else {
        metrics
            .battery_percent
            .map_or_else(|| "Battery".into(), |percent| format!("Battery {percent}%"))
    }
}

fn format_osd_rows(
    config: &OsdConfig,
    metrics: &OsdMetrics,
    etw_stats: Option<FrameStats>,
) -> Vec<OsdRow> {
    let mut rows = Vec::with_capacity(7);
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
            (Some(time), Some(low)) => format!("{time:.1} ms | 1% {low:.0}"),
            (Some(time), None) => format!("{time:.1} ms"),
            (None, Some(low)) => format!("-- | 1% {low:.0}"),
            (None, None) => missing(),
        };
        push("Frametime", frametime, TEXT);
    }
    if config.show_cpu_temp {
        let temp = metrics
            .cpu_temp_c
            .map_or_else(missing, |temp| format!("{temp:.1} C"));
        push("CPU temp", temp, temp_color(metrics.cpu_temp_c));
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
            .map_or_else(missing, |usage| format!("{usage:.1}%"));
        push("CPU usage", usage, TEXT);
    }
    if config.show_power_source {
        push("Power source", format_power_source(metrics, false), TEXT);
    }
    rows
}

fn format_single_line_segments(
    config: &OsdConfig,
    metrics: &OsdMetrics,
    etw_stats: Option<FrameStats>,
) -> Vec<OsdSegment> {
    let mut segments = Vec::with_capacity(7);
    let mut push = |tag, value, color| {
        segments.push(OsdSegment { tag, value, color });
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
            (Some(time), Some(low)) => format!("{time:.1}ms 1% {low:.0}"),
            (Some(time), None) => format!("{time:.1}ms"),
            (None, Some(low)) => format!("-- 1% {low:.0}"),
            (None, None) => missing(),
        };
        push("FT", frametime, TEXT);
    }
    if config.show_cpu_temp {
        let temp = metrics
            .cpu_temp_c
            .map_or_else(missing, |temp| format!("{temp:.0}C"));
        push("CPU", temp, temp_color(metrics.cpu_temp_c));
    }
    if config.show_power {
        let power = metrics
            .power_w
            .map_or_else(missing, |power| format!("{power:.1}W"));
        push("PWR", power, TEXT);
    }
    if config.show_cpu_clock {
        let clock = match (metrics.cpu_avg_mhz, metrics.cpu_peak_mhz) {
            (Some(avg), Some(peak)) => format!("{:.1}/{:.1}GHz", avg / 1000.0, peak / 1000.0),
            (Some(value), None) | (None, Some(value)) => format!("{:.1}GHz", value / 1000.0),
            (None, None) => missing(),
        };
        push("CLK", clock, TEXT);
    }
    if config.show_cpu_usage {
        let usage = metrics
            .cpu_usage_percent
            .map_or_else(missing, |usage| format!("{usage:.0}%"));
        push("USE", usage, TEXT);
    }
    if config.show_power_source {
        push("PWR", format_power_source(metrics, true), TEXT);
    }
    if segments.is_empty() {
        segments.push(OsdSegment {
            tag: "OSD",
            value: missing(),
            color: MUTED,
        });
    }
    segments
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
        OsdCorner::TopCenter | OsdCorner::BottomCenter => {
            work_area.left + (available_width - width) / 2
        }
        OsdCorner::TopRight | OsdCorner::BottomRight => work_area.right - margin_x - width,
    };
    let top = match corner {
        OsdCorner::TopLeft | OsdCorner::TopCenter | OsdCorner::TopRight => work_area.top + margin_y,
        OsdCorner::BottomLeft | OsdCorner::BottomCenter | OsdCorner::BottomRight => {
            work_area.bottom - margin_y - height
        }
    };
    RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

fn premultiply(rgb: (u8, u8, u8), alpha: u8) -> u32 {
    let a = u32::from(alpha);
    let r = (u32::from(rgb.0) * a + 127) / 255;
    let g = (u32::from(rgb.1) * a + 127) / 255;
    let b = (u32::from(rgb.2) * a + 127) / 255;
    (a << 24) | (r << 16) | (g << 8) | b
}

fn blend_premultiplied(dst: u32, rgb: (u8, u8, u8), sa: u8) -> u32 {
    if sa == 0 {
        return dst;
    }
    let sa32 = u32::from(sa);
    let sr = (u32::from(rgb.0) * sa32 + 127) / 255;
    let sg = (u32::from(rgb.1) * sa32 + 127) / 255;
    let sb = (u32::from(rgb.2) * sa32 + 127) / 255;

    let inv = 255 - sa32;
    let da = (dst >> 24) & 0xff;
    let dr = (dst >> 16) & 0xff;
    let dg = (dst >> 8) & 0xff;
    let db = dst & 0xff;

    let oa = (sa32 + (da * inv + 127) / 255).min(255);
    let or = (sr + (dr * inv + 127) / 255).min(255);
    let og = (sg + (dg * inv + 127) / 255).min(255);
    let ob = (sb + (db * inv + 127) / 255).min(255);
    (oa << 24) | (or << 16) | (og << 8) | ob
}

fn fill_card_background(
    pixels: &mut [u32],
    stride: usize,
    width: usize,
    height: usize,
    bg_alpha: u8,
) {
    if bg_alpha == 0 {
        for y in 0..height {
            pixels[y * stride..y * stride + width].fill(0);
        }
        return;
    }
    let fill = premultiply(BG_RGB, bg_alpha);
    let border_alpha = bg_alpha.saturating_add(36);
    let border = premultiply(BORDER_RGB, border_alpha);
    for y in 0..height {
        let row = &mut pixels[y * stride..y * stride + width];
        if y == 0 || y + 1 == height {
            row.fill(border);
        } else {
            row.fill(fill);
            if width >= 2 {
                row[0] = border;
                row[width - 1] = border;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn composite_text_mask(
    out_pixels: &mut [u32],
    mask_pixels: &[u32],
    stride: usize,
    width: usize,
    height: usize,
    rect: RECT,
    rgb: (u8, u8, u8),
    with_shadow: bool,
) {
    let x0 = rect.left.clamp(0, width as i32) as usize;
    let x1 = rect.right.clamp(0, width as i32) as usize;
    let y0 = rect.top.clamp(0, height as i32) as usize;
    let y1 = rect.bottom.clamp(0, height as i32) as usize;
    if x0 >= x1 || y0 >= y1 {
        return;
    }

    let coverage = |px: u32| -> u8 {
        let r = ((px >> 16) & 0xff) as u8;
        let g = ((px >> 8) & 0xff) as u8;
        let b = (px & 0xff) as u8;
        r.max(g).max(b)
    };

    if with_shadow {
        for y in y0..y1 {
            let sy = y + 1;
            if sy >= height {
                continue;
            }
            let src_row = &mask_pixels[y * stride..];
            let dst_row = &mut out_pixels[sy * stride..];
            for (x, &mask_px) in src_row.iter().enumerate().take(x1).skip(x0) {
                let sx = x + 1;
                if sx >= width {
                    continue;
                }
                let cov = coverage(mask_px);
                if cov > 0 {
                    let sa = ((u32::from(cov) * 215 + 127) / 255) as u8;
                    dst_row[sx] = blend_premultiplied(dst_row[sx], SHADOW_RGB, sa);
                }
            }
        }
    }

    for y in y0..y1 {
        let src_row = &mask_pixels[y * stride..];
        let dst_row = &mut out_pixels[y * stride..];
        for (x, dst_px) in dst_row.iter_mut().enumerate().take(x1).skip(x0) {
            let cov = coverage(src_row[x]);
            if cov > 0 {
                *dst_px = blend_premultiplied(*dst_px, rgb, cov);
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
        let font_size = config.font_size.clamp(10, 20);
        self.surface.ensure_fonts(font_size)?;
        let bg_alpha = (u32::from(config.opacity_percent.min(100)) * 255 / 100) as u8;
        let (desired_width, desired_height) = match config.layout {
            OsdLayout::SingleLine => {
                let segments = format_single_line_segments(config, metrics, stats);
                self.surface
                    .draw_single_line(font_size, bg_alpha, &segments)
            }
            OsdLayout::Stacked => {
                let rows = format_osd_rows(config, metrics, stats);
                self.surface.draw_stacked(font_size, bg_alpha, &rows)
            }
        };
        let width = desired_width.clamp(32, MAX_WIDTH);
        let height = desired_height.clamp(20, MAX_HEIGHT);
        let rect = compute_overlay_rect(area, width, height, config.corner, MARGIN);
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
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let result = unsafe {
            UpdateLayeredWindow(
                self.hwnd,
                null_mut(),
                &position,
                &size,
                self.surface.out_dc,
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

struct DibSurface {
    dc: HDC,
    bitmap: HGDIOBJ,
    original_bitmap: HGDIOBJ,
    pixels: *mut u32,
}

impl DibSurface {
    fn new(width: i32, height: i32) -> io::Result<Self> {
        let dc = unsafe { CreateCompatibleDC(null_mut()) };
        if dc.is_null() {
            return Err(io::Error::last_os_error());
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = null_mut();
        let bitmap =
            unsafe { CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0) };
        if bitmap.is_null() || pixels.is_null() {
            let err = io::Error::last_os_error();
            unsafe {
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                DeleteDC(dc);
            }
            return Err(err);
        }
        let original_bitmap = unsafe { SelectObject(dc, bitmap) };
        if original_bitmap.is_null() {
            let err = io::Error::last_os_error();
            unsafe {
                DeleteObject(bitmap);
                DeleteDC(dc);
            }
            return Err(err);
        }
        Ok(Self {
            dc,
            bitmap,
            original_bitmap,
            pixels: pixels.cast(),
        })
    }
}

impl Drop for DibSurface {
    fn drop(&mut self) {
        unsafe {
            if !self.original_bitmap.is_null() {
                SelectObject(self.dc, self.original_bitmap);
            }
            DeleteDC(self.dc);
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
        }
    }
}

struct CardSurface {
    out: DibSurface,
    mask: DibSurface,
    out_dc: HDC,
    label_font: HGDIOBJ,
    value_font: HGDIOBJ,
    font_size: u8,
}

impl CardSurface {
    fn new() -> io::Result<Self> {
        let out = DibSurface::new(MAX_WIDTH, MAX_HEIGHT)?;
        let mask = DibSurface::new(MAX_WIDTH, MAX_HEIGHT)?;
        unsafe {
            SetBkMode(mask.dc, TRANSPARENT as i32);
            SetTextColor(mask.dc, colorref((255, 255, 255)));
        }
        let default_size = 13;
        let label_font = create_font(i32::from(default_size - 1), FW_MEDIUM)?;
        let value_font = create_font(i32::from(default_size), FW_SEMIBOLD)?;
        let out_dc = out.dc;
        Ok(Self {
            out,
            mask,
            out_dc,
            label_font,
            value_font,
            font_size: default_size,
        })
    }

    fn ensure_fonts(&mut self, font_size: u8) -> io::Result<()> {
        if self.font_size == font_size {
            return Ok(());
        }
        let label_size = i32::from(font_size.saturating_sub(1).max(9));
        let value_size = i32::from(font_size);
        let new_label = create_font(label_size, FW_MEDIUM)?;
        let new_value = match create_font(value_size, FW_SEMIBOLD) {
            Ok(font) => font,
            Err(err) => {
                unsafe { DeleteObject(new_label) };
                return Err(err);
            }
        };
        let old_label = std::mem::replace(&mut self.label_font, new_label);
        let old_value = std::mem::replace(&mut self.value_font, new_value);
        self.font_size = font_size;
        unsafe {
            if !old_label.is_null() {
                DeleteObject(old_label);
            }
            if !old_value.is_null() {
                DeleteObject(old_value);
            }
        }
        Ok(())
    }

    fn measure_width(&self, font: HGDIOBJ, text: &str) -> i32 {
        let wide: Vec<u16> = text.encode_utf16().collect();
        if wide.is_empty() {
            return 0;
        }
        let mut sz = SIZE::default();
        unsafe {
            let prev = SelectObject(self.mask.dc, font);
            let ok = GetTextExtentPoint32W(self.mask.dc, wide.as_ptr(), wide.len() as i32, &mut sz);
            SelectObject(self.mask.dc, prev);
            if ok != 0 { sz.cx } else { 0 }
        }
    }

    fn draw_masked_text(
        &mut self,
        bounds: (usize, usize),
        rect: RECT,
        text: &str,
        spec: TextDrawSpec,
    ) {
        let (width, height) = bounds;
        let wide: Vec<u16> = text.encode_utf16().collect();
        if wide.is_empty() {
            return;
        }
        let stride = MAX_WIDTH as usize;
        let x0 = rect.left.clamp(0, width as i32) as usize;
        let x1 = rect.right.clamp(0, width as i32) as usize;
        let y0 = rect.top.clamp(0, height as i32) as usize;
        let y1 = rect.bottom.clamp(0, height as i32) as usize;
        if x0 >= x1 || y0 >= y1 {
            return;
        }

        let mask_slice =
            unsafe { slice::from_raw_parts_mut(self.mask.pixels, stride * MAX_HEIGHT as usize) };
        for y in y0..y1 {
            mask_slice[y * stride + x0..y * stride + x1].fill(0);
        }

        let mut draw_rect = rect;
        unsafe {
            let prev = SelectObject(self.mask.dc, spec.font);
            SetTextColor(self.mask.dc, colorref((255, 255, 255)));
            DrawTextW(
                self.mask.dc,
                wide.as_ptr(),
                wide.len() as i32,
                &mut draw_rect,
                spec.alignment | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
            );
            SelectObject(self.mask.dc, prev);
            GdiFlush();
        }

        let out_slice =
            unsafe { slice::from_raw_parts_mut(self.out.pixels, stride * MAX_HEIGHT as usize) };
        let mask_slice =
            unsafe { slice::from_raw_parts(self.mask.pixels, stride * MAX_HEIGHT as usize) };
        composite_text_mask(
            out_slice,
            mask_slice,
            stride,
            width,
            height,
            rect,
            spec.rgb,
            spec.with_shadow,
        );
    }

    fn draw_single_line(
        &mut self,
        font_size: u8,
        bg_alpha: u8,
        segments: &[OsdSegment],
    ) -> (i32, i32) {
        let pad_x = 11;
        let height = (i32::from(font_size) + 12).clamp(22, MAX_HEIGHT);
        let tag_gap = 4;
        let sep_gap = 14;
        let div_w = self.measure_width(self.label_font, "|").max(4);

        let measured: Vec<(i32, i32)> = segments
            .iter()
            .map(|seg| {
                (
                    self.measure_width(self.label_font, seg.tag),
                    self.measure_width(self.value_font, &seg.value),
                )
            })
            .collect();

        let content_width: i32 = measured
            .iter()
            .enumerate()
            .map(|(i, (tw, vw))| {
                let sep = if i > 0 { sep_gap + div_w } else { 0 };
                sep + *tw + if *tw > 0 { tag_gap } else { 0 } + *vw + 2
            })
            .sum();
        let width = (pad_x * 2 + content_width).clamp(64, MAX_WIDTH);
        let with_shadow = bg_alpha < 128;
        let bounds = (width as usize, height as usize);

        let stride = MAX_WIDTH as usize;
        let out_slice =
            unsafe { slice::from_raw_parts_mut(self.out.pixels, stride * MAX_HEIGHT as usize) };
        fill_card_background(out_slice, stride, bounds.0, bounds.1, bg_alpha);

        let mut x = pad_x;
        for (i, (seg, &(tw, vw))) in segments.iter().zip(&measured).enumerate() {
            if i > 0 {
                x += sep_gap / 2;
                let div_rect = text_rect(x, 0, (x + div_w).min(width), height);
                self.draw_masked_text(
                    bounds,
                    div_rect,
                    "|",
                    TextDrawSpec {
                        font: self.label_font,
                        rgb: (110, 110, 118),
                        alignment: 0,
                        with_shadow,
                    },
                );
                x += div_w + sep_gap / 2;
            }
            if tw > 0 {
                let tag_rect = text_rect(x, 0, (x + tw + 2).min(width), height);
                self.draw_masked_text(
                    bounds,
                    tag_rect,
                    seg.tag,
                    TextDrawSpec {
                        font: self.label_font,
                        rgb: MUTED_RGB,
                        alignment: 0,
                        with_shadow,
                    },
                );
                x += tw + tag_gap;
            }
            let val_rect = text_rect(x, 0, (x + vw + 3).min(width), height);
            self.draw_masked_text(
                bounds,
                val_rect,
                &seg.value,
                TextDrawSpec {
                    font: self.value_font,
                    rgb: color_tuple(seg.color),
                    alignment: 0,
                    with_shadow,
                },
            );
            x += vw + 2;
        }
        (width, height)
    }

    fn draw_stacked(&mut self, font_size: u8, bg_alpha: u8, rows: &[OsdRow]) -> (i32, i32) {
        let pad_x = 12;
        let pad_y = 7;
        let col_gap = 18;
        let row_height = i32::from(font_size) + 7;

        let mut max_label = 0;
        let mut max_value = 0;
        for row in rows {
            max_label = max_label.max(self.measure_width(self.label_font, row.label));
            max_value = max_value.max(self.measure_width(self.value_font, &row.value));
        }

        let width =
            (pad_x * 2 + max_label + col_gap + max_value + 4).clamp(MIN_STACKED_WIDTH, MAX_WIDTH);
        let row_count = rows.len().max(1) as i32;
        let height = (pad_y * 2 + row_count * row_height).clamp(24, MAX_HEIGHT);
        let with_shadow = bg_alpha < 128;
        let bounds = (width as usize, height as usize);

        let stride = MAX_WIDTH as usize;
        let out_slice =
            unsafe { slice::from_raw_parts_mut(self.out.pixels, stride * MAX_HEIGHT as usize) };
        fill_card_background(out_slice, stride, bounds.0, bounds.1, bg_alpha);

        if rows.is_empty() {
            let rect = text_rect(pad_x, pad_y, width - pad_x, height - pad_y);
            self.draw_masked_text(
                bounds,
                rect,
                "--",
                TextDrawSpec {
                    font: self.label_font,
                    rgb: MUTED_RGB,
                    alignment: 0,
                    with_shadow,
                },
            );
            return (width, height);
        }

        let split = pad_x + max_label + 4;
        for (index, row) in rows.iter().enumerate() {
            let top = pad_y + index as i32 * row_height;
            let label = text_rect(pad_x, top, split.min(width - pad_x), top + row_height);
            let value = text_rect(
                split.min(width - pad_x),
                top,
                width - pad_x,
                top + row_height,
            );
            self.draw_masked_text(
                bounds,
                label,
                row.label,
                TextDrawSpec {
                    font: self.label_font,
                    rgb: MUTED_RGB,
                    alignment: 0,
                    with_shadow,
                },
            );
            self.draw_masked_text(
                bounds,
                value,
                &row.value,
                TextDrawSpec {
                    font: self.value_font,
                    rgb: color_tuple(row.color),
                    alignment: DT_RIGHT,
                    with_shadow,
                },
            );
        }
        (width, height)
    }
}

#[derive(Clone, Copy)]
struct TextDrawSpec {
    font: HGDIOBJ,
    rgb: (u8, u8, u8),
    alignment: u32,
    with_shadow: bool,
}

impl Drop for CardSurface {
    fn drop(&mut self) {
        unsafe {
            for object in [self.label_font, self.value_font] {
                if !object.is_null() {
                    DeleteObject(object);
                }
            }
        }
    }
}

fn color_tuple(c: COLORREF) -> (u8, u8, u8) {
    (
        (c & 0xff) as u8,
        ((c >> 8) & 0xff) as u8,
        ((c >> 16) & 0xff) as u8,
    )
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_rows_and_single_line_omit_profile_and_follow_toggles() {
        let config = OsdConfig {
            show_profile: true,
            show_power_source: true,
            ..OsdConfig::default()
        };
        let metrics = OsdMetrics {
            profile_name: "Brutal".into(),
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
                ("Frametime", "8.5 ms | 1% 92"),
                ("CPU temp", "68.4 C"),
                ("Power draw", "34.8 W"),
                ("CPU speed", "3950 / 4420 MHz"),
                ("CPU usage", "42.5%"),
                ("Power source", "Battery 64%"),
            ]
        );
        let segments = format_single_line_segments(&config, &OsdMetrics::default(), Some(etw));
        let seg_pairs: Vec<_> = segments
            .iter()
            .map(|seg| (seg.tag, seg.value.as_str()))
            .collect();
        assert_eq!(
            seg_pairs,
            [
                ("FPS", "110"),
                ("FT", "8.5ms 1% 92"),
                ("CPU", "--"),
                ("PWR", "--"),
                ("CLK", "--"),
                ("USE", "--"),
                ("PWR", "BAT"),
            ]
        );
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

        let segments = format_single_line_segments(&config, &metrics, None);
        assert_eq!(segments[1].value, "4.2GHz");
        assert_eq!(segments[2].value, "BAT");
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
            assert_eq!(
                format_single_line_segments(&OsdConfig::default(), &metrics, None)[2].color,
                expected
            );
        }
    }

    #[test]
    fn anchors_all_six_positions_inside_an_offset_work_area() {
        let area = RECT {
            left: -100,
            top: 50,
            right: 900,
            bottom: 650,
        };
        for (corner, x, y) in [
            (OsdCorner::TopLeft, -84, 66),
            (OsdCorner::TopCenter, 240, 66),
            (OsdCorner::TopRight, 564, 66),
            (OsdCorner::BottomLeft, -84, 534),
            (OsdCorner::BottomCenter, 240, 534),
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
    fn composites_transparent_shadowed_and_translucent_text_with_stride() {
        let stride = 8;
        let width = 5;
        let height = 4;
        let mut out = vec![0u32; stride * height];
        let mut mask = vec![0u32; stride * height];
        mask[stride + 1] = 0x00ff_ffff;

        // 0% background opacity: transparent everywhere except shadowed glyph.
        fill_card_background(&mut out, stride, width, height, 0);
        composite_text_mask(
            &mut out,
            &mask,
            stride,
            width,
            height,
            RECT {
                left: 0,
                top: 0,
                right: 5,
                bottom: 4,
            },
            TEXT_RGB,
            true,
        );
        assert_eq!(out[0], 0);
        assert_eq!(out[stride + 1], premultiply(TEXT_RGB, 255));
        assert_eq!(out[2 * stride + 2], premultiply(SHADOW_RGB, 215));

        // 70% background: keeps card border/fill translucent while glyph is solid alpha.
        let bg_alpha = (70_u32 * 255 / 100) as u8;
        fill_card_background(&mut out, stride, width, height, bg_alpha);
        composite_text_mask(
            &mut out,
            &mask,
            stride,
            width,
            height,
            RECT {
                left: 0,
                top: 0,
                right: 5,
                bottom: 4,
            },
            TEXT_RGB,
            false,
        );
        assert_eq!(out[0], premultiply(BORDER_RGB, bg_alpha + 36));
        assert_eq!(out[stride + 2], premultiply(BG_RGB, bg_alpha));
        assert_eq!(out[stride + 1], premultiply(TEXT_RGB, 255));
    }
}
