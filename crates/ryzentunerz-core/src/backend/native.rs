use super::*;
use libloading::Library;
use std::ffi::c_void;

type Handle = *mut c_void;
type Info = unsafe extern "C" fn(Handle) -> i32;
type Action = unsafe extern "system" fn(Handle) -> i32;
type Getter = unsafe extern "system" fn(Handle) -> f32;
type Setter = unsafe extern "system" fn(Handle, u32) -> i32;

// Keep the symbol spelling and its v0.19.0 ryzenadj.h signature together.
// Resolve all required functions before creating any native state.
macro_rules! api {
    ($($name:ident: $ty:ty),+ ; $($optional:ident),+ $(,)?) => {
        struct Api {
            $($name: $ty,)+
            $($optional: Option<Getter>,)+
            _library: Library,
        }
        impl Api {
            fn load(load_path: &std::path::Path) -> Result<Self, BackendError> {
                // SAFETY: the configured library must be a trusted RyzenAdj v0.19.0
                // build. Copied pointers stay private and never outlive the DLL.
                unsafe {
                    #[cfg(windows)]
                    let library = {
                        use libloading::os::windows::{
                            LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
                            Library as WinLibrary,
                        };
                        let win_lib = WinLibrary::load_with_flags(
                            load_path,
                            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
                        )?;
                        Library::from(win_lib)
                    };
                    #[cfg(not(windows))]
                    let library = Library::new(load_path)?;
                    Ok(Self {
                        $($name: *library.get::<$ty>(stringify!($name))?,)+
                        $($optional: library.get::<Getter>(stringify!($optional)).ok().map(|entry| *entry),)+
                        _library: library,
                    })
                }
            }
        }
    }
}

fn strip_verbatim_prefix(path: &std::path::Path) -> std::path::PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\")
        && !rest.starts_with(r"UNC\")
    {
        return std::path::PathBuf::from(rest);
    }
    path.to_path_buf()
}

#[cfg(windows)]
struct DllSearchDirGuard(bool);

#[cfg(windows)]
impl DllSearchDirGuard {
    fn enter(dir: Option<&std::path::Path>) -> Self {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::System::LibraryLoader::SetDllDirectoryW;
        let Some(dir) = dir else {
            return Self(false);
        };
        let wide: Vec<u16> = dir
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: null-terminated UTF-16 directory path; restored on Drop.
        let ok = unsafe { SetDllDirectoryW(wide.as_ptr()) != 0 };
        Self(ok)
    }
}

#[cfg(windows)]
impl Drop for DllSearchDirGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: NULL restores the default Windows DLL search order.
            unsafe {
                windows_sys::Win32::System::LibraryLoader::SetDllDirectoryW(std::ptr::null());
            }
        }
    }
}

api! {
    init_ryzenadj: unsafe extern "system" fn() -> Handle,
    cleanup_ryzenadj: unsafe extern "system" fn(Handle),
    get_cpu_family: Info,
    get_bios_if_ver: Info,
    init_table: Action,
    refresh_table: Action,
    get_table_ver: unsafe extern "system" fn(Handle) -> u32,
    get_stapm_limit: Getter,
    get_fast_limit: Getter,
    get_slow_limit: Getter,
    get_stapm_value: Getter,
    get_fast_value: Getter,
    get_slow_value: Getter,
    get_tctl_temp: Getter,
    get_tctl_temp_value: Getter,
    get_stapm_time: Getter,
    get_slow_time: Getter,
    get_vrm_current: Getter,
    get_vrmmax_current: Getter,
    get_vrmsoc_current: Getter,
    get_vrmsocmax_current: Getter,
    get_apu_skin_temp_limit: Getter,
    get_dgpu_skin_temp_limit: Getter,
    get_socket_power: Getter,
    get_soc_power: Getter,
    get_gfx_clk: Getter,
    get_gfx_temp: Getter,
    get_core_clk: unsafe extern "system" fn(Handle, u32) -> f32,
    set_stapm_limit: Setter,
    set_fast_limit: Setter,
    set_slow_limit: Setter,
    set_tctl_temp: Setter,
    set_stapm_time: Setter,
    set_slow_time: Setter,
    set_vrm_current: Setter,
    set_vrmmax_current: Setter,
    set_vrmsoc_current: Setter,
    set_vrmsocmax_current: Setter,
    set_apu_skin_temp_limit: Setter,
    set_dgpu_skin_temp_limit: Setter,
    set_min_gfxclk_freq: Setter,
    set_max_gfxclk_freq: Setter,
    set_min_fclk_freq: Setter,
    set_max_fclk_freq: Setter,
    set_gfx_clk: Setter,
    set_coall: Setter,
    set_power_saving: Action,
    set_max_performance: Action;
    get_vrm_current_value,
    get_vrmmax_current_value,
    get_vrmsoc_current_value,
    get_vrmsocmax_current_value,
    get_apu_skin_temp_value,
    get_dgpu_skin_temp_value,
    get_mem_clk,
    get_fclk,
}

fn check(code: i32) -> Result<(), BackendError> {
    Err(match code {
        0 => return Ok(()),
        -1 => BackendError::FamUnsupported,
        -2 => BackendError::SmuTimeout,
        -3 => BackendError::SmuUnsupported,
        -4 => BackendError::SmuRejected,
        -5 => BackendError::MemoryAccess,
        other => BackendError::UnexpectedCode(other),
    })
}

pub struct LibRyzenAdjBackend {
    api: Api,
    handle: Handle,
    family: RyzenFamily,
    bios: Option<i32>,
    cores: u32,
    table_initialized: bool,
    status: BackendStatus,
    cache: Option<BackendTelemetryReadout>,
}

// SAFETY: the owned RyzenAdj context has no thread affinity. All native
// accesses require exclusive ownership (&mut self or Drop). Shared readers
// only clone Rust snapshots, never dereference or expose the pointer.
unsafe impl Send for LibRyzenAdjBackend {}
unsafe impl Sync for LibRyzenAdjBackend {}

impl Drop for LibRyzenAdjBackend {
    fn drop(&mut self) {
        if self.table_initialized {
            // SAFETY: non-null handle with initialized PM table; avoids upstream RyzenAdj
            // free_os_access_obj() NULL dereference when init_table() did not succeed.
            unsafe {
                (self.api.cleanup_ryzenadj)(self.handle);
            }
        }
    }
}

impl LibRyzenAdjBackend {
    pub fn new(path: &str, physical_cores: u32) -> Result<Self, BackendError> {
        let load_path = strip_verbatim_prefix(&std::fs::canonicalize(path)?);
        #[cfg(windows)]
        let _dll_dir_guard = DllSearchDirGuard::enter(load_path.parent());
        let api = Api::load(&load_path)?;
        let handle = unsafe { (api.init_ryzenadj)() };
        if handle.is_null() {
            return Err(BackendError::NotInitialized);
        }
        let mut backend = Self {
            api,
            handle,
            cores: physical_cores.min(16),
            family: RyzenFamily::Unsupported,
            bios: None,
            table_initialized: false,
            status: BackendStatus {
                kind: BackendKind::LibRyzenAdj,
                available: true,
                ..Default::default()
            },
            cache: None,
        };
        // SAFETY: on any error after init_table succeeds, Drop releases the initialized context.
        unsafe {
            backend.family = RyzenFamily::from_ryzenadj_id((backend.api.get_cpu_family)(handle));
            if !backend.family.is_ryzen_mobile_supported() {
                return Err(BackendError::FamUnsupported);
            }
            let bios = (backend.api.get_bios_if_ver)(handle);
            backend.bios = (bios >= 0).then_some(bios);
            check((backend.api.init_table)(handle))?;
            backend.table_initialized = true;
            backend.status.table_version = Some((backend.api.get_table_ver)(handle));
        }
        backend.refresh_table()?;
        Ok(backend)
    }

    fn snapshot(&mut self) -> BackendTelemetryReadout {
        let a = &self.api;
        let h = self.handle;
        // SAFETY: called exclusively after a successful PM table refresh.
        let get = |getter: Getter| {
            let v = unsafe { getter(h) };
            (v.is_finite() && v >= 0.).then_some(v)
        };
        let mut clocks = Vec::new();
        for i in 0..self.cores {
            let ghz = unsafe { (a.get_core_clk)(h, i) };
            if ghz.is_finite() && ghz > 0. && ghz < 10. {
                clocks.push(ghz * 1000.);
            }
        }
        let mhz = |getter: Option<Getter>| getter.and_then(get).map(super::clock_to_mhz);
        let igpu_clk_mhz = get(a.get_gfx_clk);
        let igpu_temp_c = get(a.get_gfx_temp);
        let mut sample = BackendTelemetryReadout {
            telemetry: TelemetrySnapshot {
                tctl_temp_c: get(a.get_tctl_temp_value),
                core_avg_clk_mhz: (!clocks.is_empty())
                    .then(|| clocks.iter().sum::<f32>() / clocks.len() as f32),
                core_max_clk_mhz: clocks.iter().copied().reduce(f32::max),
                per_core_clk_mhz: clocks,
                stapm_limit_w: get(a.get_stapm_limit),
                stapm_value_w: get(a.get_stapm_value),
                fast_limit_w: get(a.get_fast_limit),
                fast_value_w: get(a.get_fast_value),
                slow_limit_w: get(a.get_slow_limit),
                slow_value_w: get(a.get_slow_value),
                socket_power_w: get(a.get_socket_power),
                soc_power_w: get(a.get_soc_power),
                igpu_clk_mhz,
                igpu_temp_c,
                gpu_telemetry_source: if igpu_clk_mhz.is_some() || igpu_temp_c.is_some() {
                    ryzentunerz_common::GpuTelemetrySource::PmTable
                } else {
                    ryzentunerz_common::GpuTelemetrySource::None
                },
                tdc_vdd_a: a.get_vrm_current_value.and_then(get),
                tdc_vdd_limit_a: get(a.get_vrm_current),
                edc_vdd_a: a.get_vrmmax_current_value.and_then(get),
                edc_vdd_limit_a: get(a.get_vrmmax_current),
                tdc_soc_a: a.get_vrmsoc_current_value.and_then(get),
                tdc_soc_limit_a: get(a.get_vrmsoc_current),
                edc_soc_a: a.get_vrmsocmax_current_value.and_then(get),
                edc_soc_limit_a: get(a.get_vrmsocmax_current),
                apu_skin_temp_c: a.get_apu_skin_temp_value.and_then(get),
                dgpu_skin_temp_c: a.get_dgpu_skin_temp_value.and_then(get),
                mem_clk_mhz: mhz(a.get_mem_clk),
                fclk_mhz: mhz(a.get_fclk),
                ..Default::default()
            },
            ..Default::default()
        };
        sample.populate_limits(
            get(a.get_tctl_temp),
            get(a.get_stapm_time),
            get(a.get_slow_time),
        );
        sample.limits.vrm_current_ma = rounded_limit(get(a.get_vrm_current), 1000.);
        sample.limits.vrmmax_current_ma = rounded_limit(get(a.get_vrmmax_current), 1000.);
        sample.limits.vrmsoc_current_ma = rounded_limit(get(a.get_vrmsoc_current), 1000.);
        sample.limits.vrmsocmax_current_ma = rounded_limit(get(a.get_vrmsocmax_current), 1000.);
        sample.limits.apu_skin_temp_c = rounded_limit(get(a.get_apu_skin_temp_limit), 1.);
        sample.limits.dgpu_skin_temp_c = rounded_limit(get(a.get_dgpu_skin_temp_limit), 1.);
        sample
    }
}

impl HardwareBackend for LibRyzenAdjBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::LibRyzenAdj
    }
    fn status(&self) -> BackendStatus {
        self.status.clone()
    }
    fn family(&self) -> RyzenFamily {
        self.family
    }
    fn bios_if_ver(&self) -> Option<i32> {
        self.bios
    }

    fn refresh_table(&mut self) -> Result<(), BackendError> {
        let result = check(unsafe { (self.api.refresh_table)(self.handle) });
        self.status.pm_table_ready = result.is_ok();
        self.status.last_error = result.as_ref().err().map(ToString::to_string);
        self.cache = result.is_ok().then(|| self.snapshot());
        result
    }
    fn read_pm_telemetry(&self) -> Result<BackendTelemetryReadout, BackendError> {
        self.cache.clone().ok_or(BackendError::NotInitialized)
    }
    fn apply_param(&mut self, cmd: TuningParamCommand) -> Result<(), BackendError> {
        use TuningParamCommand::*;
        let a = &self.api;
        let h = self.handle;
        self.cache = None;
        // SAFETY: the backend uniquely owns h and Api enforces each setter ABI.
        let code = unsafe {
            match cmd {
                StapmLimitMw(v) => (a.set_stapm_limit)(h, v),
                FastLimitMw(v) => (a.set_fast_limit)(h, v),
                SlowLimitMw(v) => (a.set_slow_limit)(h, v),
                TctlTempC(v) => (a.set_tctl_temp)(h, v),
                StapmTimeS(v) => (a.set_stapm_time)(h, v),
                SlowTimeS(v) => (a.set_slow_time)(h, v),
                VrmCurrentMa(v) => (a.set_vrm_current)(h, v),
                VrmMaxCurrentMa(v) => (a.set_vrmmax_current)(h, v),
                VrmSocCurrentMa(v) => (a.set_vrmsoc_current)(h, v),
                VrmSocMaxCurrentMa(v) => (a.set_vrmsocmax_current)(h, v),
                ApuSkinTempC(v) => (a.set_apu_skin_temp_limit)(h, v),
                DgpuSkinTempC(v) => (a.set_dgpu_skin_temp_limit)(h, v),
                MinGfxClkMhz(v) => (a.set_min_gfxclk_freq)(h, v),
                MaxGfxClkMhz(v) => (a.set_max_gfxclk_freq)(h, v),
                MinFclkMhz(v) => (a.set_min_fclk_freq)(h, v),
                MaxFclkMhz(v) => (a.set_max_fclk_freq)(h, v),
                GfxClkMhz(v) => (a.set_gfx_clk)(h, v),
                CoAllCoreEncoded(v) => (a.set_coall)(h, v),
                PowerSaving => (a.set_power_saving)(h),
                MaxPerformance => (a.set_max_performance)(h),
            }
        };
        let result = check(code);
        self.status.last_error = result.as_ref().err().map(ToString::to_string);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_pm_readings_without_a_dll() {
        assert_eq!(rounded_limit(Some(33.25), 1000.), Some(33_250));
        assert_eq!(rounded_limit(Some(44.6), 1.), Some(45));
        assert_eq!(rounded_limit(Some(0.), 1.), Some(0));
        for bad in [f32::NAN, f32::INFINITY, -0.1, f32::MAX] {
            assert_eq!(rounded_limit(Some(bad), 1.), None);
        }
        assert_eq!(rounded_limit(None, 1.), None);
    }
    #[test]
    fn maps_abi_errors_without_loading_dll() {
        assert!(check(0).is_ok());
        assert!(matches!(check(-1), Err(BackendError::FamUnsupported)));
        assert!(matches!(check(-2), Err(BackendError::SmuTimeout)));
        assert!(matches!(check(-3), Err(BackendError::SmuUnsupported)));
        assert!(matches!(check(-4), Err(BackendError::SmuRejected)));
        assert!(matches!(check(-5), Err(BackendError::MemoryAccess)));
        assert!(matches!(check(1), Err(BackendError::UnexpectedCode(1))));
        assert_eq!(
            strip_verbatim_prefix(std::path::Path::new(r"\\?\D:\libs\libryzenadj.dll")),
            std::path::PathBuf::from(r"D:\libs\libryzenadj.dll")
        );
        assert_eq!(
            strip_verbatim_prefix(std::path::Path::new(r"\\?\UNC\host\share\libryzenadj.dll")),
            std::path::PathBuf::from(r"\\?\UNC\host\share\libryzenadj.dll")
        );
    }
}
