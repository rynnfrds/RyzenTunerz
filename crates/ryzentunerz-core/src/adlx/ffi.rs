use std::{
    ffi::c_char,
    ptr::{NonNull, null, null_mut},
    sync::{Mutex, MutexGuard},
};

use libloading::os::windows::Library;
use windows_sys::Win32::System::LibraryLoader::LOAD_LIBRARY_SEARCH_SYSTEM32;

pub(super) type Raw = *mut Object;

#[repr(C)]
pub(super) struct Object {
    vtable: *const (),
}

type Release = unsafe extern "system" fn(Raw) -> i32;
type GetObject = unsafe extern "system" fn(Raw, *mut Raw) -> i32;
type GetGpuObject = unsafe extern "system" fn(Raw, Raw, *mut Raw) -> i32;
type Get<T> = unsafe extern "system" fn(Raw, *mut T) -> i32;
type Set<T> = unsafe extern "system" fn(Raw, T) -> i32;

// ADLX.h exports use ADLX_CDECL_CALL. C interface entries use ADLX_STD_CALL.
// Skipped entries preserve their slot positions within the stable interface prefix.
#[repr(C)]
pub(super) struct System {
    _hybrid_graphics_type: usize,
    pub gpus: GetObject,
    _query_through_enable_log: [usize; 5],
    pub settings: GetObject,
    pub tuning: GetObject,
    pub performance: GetObject,
}

#[repr(C)]
pub(super) struct GpuList {
    _interface: [usize; 3],
    pub size: unsafe extern "system" fn(Raw) -> u32,
    _empty_through_add_back: [usize; 7],
    pub at: unsafe extern "system" fn(Raw, u32, *mut Raw) -> i32,
}

#[repr(C)]
pub(super) struct Gpu {
    _interface: [usize; 3],
    pub vendor: Get<*const c_char>,
    pub asic_family: Get<i32>,
    pub gpu_type: Get<i32>,
    _external: usize,
    pub name: Get<*const c_char>,
    _driver_path_and_pnp: [usize; 2],
    pub has_desktops: Get<u8>,
}

#[repr(C)]
pub(super) struct Performance {
    _through_get_current_all_metrics: [usize; 18],
    pub current_gpu_metrics: GetGpuObject,
    _current_system_metrics_and_fps: [usize; 2],
    pub supported_gpu_metrics: GetGpuObject,
}

#[repr(C)]
pub(super) struct MetricSupport {
    _interface: [usize; 3],
    pub usage: Get<u8>,
    pub clock: Get<u8>,
    _vram_clock: usize,
    pub temp: Get<u8>,
    pub hotspot: Get<u8>,
    pub power: Get<u8>,
    _board_power: usize,
    pub fan: Get<u8>,
    pub vram: Get<u8>,
}

#[repr(C)]
pub(super) struct Metrics {
    _interface_and_timestamp: [usize; 4],
    pub usage: Get<f64>,
    pub clock: Get<i32>,
    _vram_clock: usize,
    pub temp: Get<f64>,
    pub hotspot: Get<f64>,
    pub power: Get<f64>,
    _board_power: usize,
    pub fan: Get<i32>,
    pub vram: Get<i32>,
}

#[repr(C)]
pub(super) struct Settings {
    _interface: [usize; 3],
    pub anti_lag: GetGpuObject,
    pub chill: GetGpuObject,
    pub boost: GetGpuObject,
    pub sharpening: GetGpuObject,
    _enhanced_sync_and_vsync: [usize; 2],
    pub frtc: GetGpuObject,
}

#[repr(C)]
pub(super) struct Switch {
    _interface: [usize; 3],
    pub supported: Get<u8>,
    pub enabled: Get<u8>,
}

#[repr(C)]
pub(super) struct AntiLag {
    pub switch: Switch,
    pub set_enabled: Set<u8>,
}

// Boost, FRTC and Image Sharpening share the shape of these first nine entries.
#[repr(C)]
pub(super) struct ScalarSetting {
    pub switch: Switch,
    pub range: Get<IntRange>,
    pub value: Get<i32>,
    pub set_enabled: Set<u8>,
    pub set_value: Set<i32>,
}

#[repr(C)]
pub(super) struct Chill {
    pub switch: Switch,
    pub range: Get<IntRange>,
    pub min_fps: Get<i32>,
    pub max_fps: Get<i32>,
    pub set_enabled: Set<u8>,
    pub set_min_fps: Set<i32>,
    pub set_max_fps: Set<i32>,
}

#[repr(C)]
#[derive(Default)]
pub(super) struct IntRange {
    pub min: i32,
    pub max: i32,
    pub step: i32,
}

type GpuSupport = unsafe extern "system" fn(Raw, Raw, *mut u8) -> i32;

#[repr(C)]
pub(super) struct Tuning {
    _through_support_preset: [usize; 8],
    pub gfx: GpuSupport,
    pub vram: GpuSupport,
    pub fan: GpuSupport,
}

pub(super) fn check(result: i32) -> Result<(), String> {
    if matches!(result, 0..=2) {
        Ok(())
    } else {
        Err(format!("ADLX result {result}"))
    }
}

pub(super) unsafe fn vtable<'a, T>(object: Raw) -> &'a T {
    unsafe { &*((*object).vtable.cast::<T>()) }
}

pub(super) struct Owned(NonNull<Object>);

impl Owned {
    pub fn raw(&self) -> Raw {
        self.0.as_ptr()
    }

    pub unsafe fn table<T>(&self) -> &T {
        unsafe { vtable(self.raw()) }
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // Every owned interface starts with the IADLXInterface Acquire/Release slots.
        // IADLXSystem is borrowed from ADLXInitialize and never wrapped here.
        let slots = unsafe { (*self.raw()).vtable.cast::<Release>() };
        unsafe { (*slots.add(1))(self.raw()) };
    }
}

pub(super) fn interface(call: impl FnOnce(*mut Raw) -> i32) -> Result<Owned, String> {
    let mut object = null_mut();
    check(call(&mut object))?;
    NonNull::new(object)
        .map(Owned)
        .ok_or_else(|| "ADLX returned an empty interface".into())
}

pub(super) fn output<T>(seed: T, call: impl FnOnce(*mut T) -> i32) -> Result<T, String> {
    let mut value = seed;
    check(call(&mut value))?;
    Ok(value)
}

pub(super) fn string(raw: Raw, get: Get<*const c_char>) -> Option<String> {
    let value = output(null(), |out| unsafe { get(raw, out) }).ok()?;
    if value.is_null() {
        return None;
    }
    Some(
        unsafe { std::ffi::CStr::from_ptr(value) }
            .to_string_lossy()
            .into_owned(),
    )
}

static ADLX_OWNER: Mutex<()> = Mutex::new(());

pub(super) const DLL: &str = "amdadlx64.dll";
type FullVersion = unsafe extern "C" fn(*mut u64) -> i32;
type Initialize = unsafe extern "C" fn(u64, *mut Raw) -> i32;
type Terminate = unsafe extern "C" fn() -> i32;

pub(super) struct Runtime {
    terminate: Terminate,
    _library: Library,
    _owner: MutexGuard<'static, ()>,
}

impl Runtime {
    pub fn open(dll: &str) -> Result<(Self, Raw), String> {
        let owner = ADLX_OWNER
            .try_lock()
            .map_err(|_| "ADLX is already in use in this process")?;
        // Search only the system directory for ADLX and its dependencies.
        let library = unsafe { Library::load_with_flags(dll, LOAD_LIBRARY_SEARCH_SYSTEM32) }
            .map_err(|err| format!("Cannot load {dll}: {err}"))?;
        let (query, init, terminate) = unsafe {
            (
                *library
                    .get::<FullVersion>(b"ADLXQueryFullVersion\0")
                    .map_err(|err| err.to_string())?,
                *library
                    .get::<Initialize>(b"ADLXInitialize\0")
                    .map_err(|err| err.to_string())?,
                *library
                    .get::<Terminate>(b"ADLXTerminate\0")
                    .map_err(|err| err.to_string())?,
            )
        };
        let version = output(0, |out| unsafe { query(out) })?;
        // The prefixes above were checked against the AMD SDK 1.0?2.0 headers.
        if !matches!(version >> 48, 1 | 2) {
            return Err(format!(
                "Unsupported ADLX ABI major version {}",
                version >> 48
            ));
        }
        let mut system = null_mut();
        check(unsafe { init(version, &mut system) })
            .map_err(|err| format!("ADLXInitialize failed: {err}"))?;
        let runtime = Self {
            _library: library,
            terminate,
            _owner: owner,
        };
        if system.is_null() {
            return Err("ADLXInitialize returned no system interface".into());
        }
        Ok((runtime, system))
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe { (self.terminate)() };
    }
}
