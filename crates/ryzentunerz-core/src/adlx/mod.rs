mod ffi;

use self::ffi::{
    AntiLag, Chill, DLL, Gpu, GpuList, IntRange, MetricSupport, Metrics, Owned, Performance,
    Runtime, ScalarSetting, Settings, Switch, System, Tuning, check, interface, output, vtable,
};
use ryzentunerz_common::{
    Adlx3DSettings, AdlxCapabilities, AdlxGpuState, AdlxStatus, Capabilities, GpuAdapterInfo,
    GpuVendor,
};
use std::{
    sync::mpsc::{self, Receiver, Sender},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Default)]
struct Features {
    anti_lag: Option<Owned>,
    boost: Option<Owned>,
    chill: Option<Owned>,
    frtc: Option<Owned>,
    sharpening: Option<Owned>,
}

fn read_bool(
    object: &Owned,
    get: unsafe extern "system" fn(ffi::Raw, *mut u8) -> i32,
) -> Option<bool> {
    output(0, |out| unsafe { get(object.raw(), out) })
        .ok()
        .map(|v| v != 0)
}

fn read_int(
    object: &Owned,
    get: unsafe extern "system" fn(ffi::Raw, *mut i32) -> i32,
) -> Option<u32> {
    output(-1, |out| unsafe { get(object.raw(), out) })
        .ok()
        .and_then(|v| v.try_into().ok())
}

fn enabled(object: &Owned) -> Option<bool> {
    read_bool(object, unsafe { object.table::<Switch>() }.enabled)
}

fn scalar(object: Option<&Owned>) -> Option<u32> {
    let object = object?;
    read_int(object, unsafe { object.table::<ScalarSetting>() }.value)
}

impl Features {
    fn read(&self) -> Adlx3DSettings {
        let chill = self.chill.as_ref();
        Adlx3DSettings {
            anti_lag: self.anti_lag.as_ref().and_then(enabled),
            radeon_boost: self.boost.as_ref().and_then(enabled),
            radeon_boost_min_res_pct: scalar(self.boost.as_ref()),
            radeon_chill: chill.and_then(enabled),
            chill_min_fps: chill
                .and_then(|obj| read_int(obj, unsafe { obj.table::<Chill>() }.min_fps)),
            chill_max_fps: chill
                .and_then(|obj| read_int(obj, unsafe { obj.table::<Chill>() }.max_fps)),
            frtc_enabled: self.frtc.as_ref().and_then(enabled),
            frtc_fps: scalar(self.frtc.as_ref()),
            image_sharpening: self.sharpening.as_ref().and_then(enabled),
            sharpening_pct: scalar(self.sharpening.as_ref()),
        }
    }
}

struct Adapter {
    performance: Option<Owned>,
    features: Features,
    gpu: Owned,
    // Drop all owned interfaces before terminating ADLX and unloading the DLL.
    _runtime: Runtime,
}

#[derive(Default)]
struct Session {
    adapter: Option<Adapter>,
    status: AdlxStatus,
    last_sample: Option<Instant>,
}

impl Session {
    pub(crate) fn probe(inventory: &[GpuAdapterInfo]) -> Self {
        Self::load(DLL, inventory)
    }

    fn dll_path(dll: &str) -> String {
        use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
        let mut path = [0u16; 260];
        let len = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32) } as usize;
        if len > 0 && len < path.len() {
            format!(r"{}\{dll}", String::from_utf16_lossy(&path[..len]))
        } else {
            dll.into()
        }
    }

    fn load(dll: &str, inventory: &[GpuAdapterInfo]) -> Self {
        match Self::open(dll, inventory) {
            Ok(adlx) => adlx,
            Err(error) => Self {
                status: AdlxStatus {
                    dll_path: Some(Self::dll_path(dll)),
                    error: Some(error),
                    ..Default::default()
                },
                ..Default::default()
            },
        }
    }

    fn open(dll: &str, inventory: &[GpuAdapterInfo]) -> Result<Self, String> {
        let (runtime, system) = Runtime::open(dll)?;
        let sys: &System = unsafe { vtable(system) };
        let list = interface(|out| unsafe { (sys.gpus)(system, out) })?;
        let list_table = unsafe { list.table::<GpuList>() };
        let mut primary = None;
        for index in 0..unsafe { (list_table.size)(list.raw()) } {
            let Ok(gpu) = interface(|out| unsafe { (list_table.at)(list.raw(), index, out) })
            else {
                continue;
            };
            let table = unsafe { gpu.table::<Gpu>() };
            let vendor = ffi::string(gpu.raw(), table.vendor).unwrap_or_default();
            if !matches!(
                vendor.to_ascii_lowercase().as_str(),
                "1002" | "0x1002" | "ati"
            ) {
                continue;
            }
            let Some(name) = ffi::string(gpu.raw(), table.name) else {
                continue;
            };
            let kind = output(0, |out| unsafe { (table.gpu_type)(gpu.raw(), out) }).unwrap_or(0);
            let asic = output(0, |out| unsafe { (table.asic_family)(gpu.raw(), out) }).unwrap_or(0);
            let is_apu = kind == 1 || (kind == 0 && asic == 5);
            let has_desktops = read_bool(&gpu, table.has_desktops).unwrap_or(false);
            if primary
                .as_ref()
                .is_none_or(|(best, _, _)| (has_desktops, is_apu) > *best)
            {
                let mut same_kind = inventory
                    .iter()
                    .filter(|item| item.vendor == GpuVendor::Amd && item.is_discrete != is_apu);
                let named = same_kind
                    .clone()
                    .find(|item| item.name.eq_ignore_ascii_case(&name));
                let unique = same_kind.next().filter(|_| same_kind.next().is_none());
                let driver_version = named
                    .or(unique)
                    .and_then(|item| item.driver_version.clone());
                primary = Some((
                    (has_desktops, is_apu),
                    gpu,
                    AdlxGpuState {
                        gpu_name: name,
                        is_apu,
                        driver_version,
                        ..Default::default()
                    },
                ));
            }
        }
        let (_, gpu, mut state) = primary.ok_or("ADLX reported no AMD GPU")?;
        let performance = interface(|out| unsafe { (sys.performance)(system, out) }).ok();
        let mut caps = AdlxCapabilities::default();
        if let Some(performance) = &performance {
            let table = unsafe { performance.table::<Performance>() };
            if let Ok(support) = interface(|out| unsafe {
                (table.supported_gpu_metrics)(performance.raw(), gpu.raw(), out)
            }) {
                let table = unsafe { support.table::<MetricSupport>() };
                let supported = |method| read_bool(&support, method).unwrap_or(false);
                caps.gpu_usage = supported(table.usage);
                caps.gpu_clock = supported(table.clock);
                caps.gpu_temp = supported(table.temp);
                caps.gpu_hotspot_temp = supported(table.hotspot);
                caps.gpu_power = supported(table.power);
                caps.fan_speed = supported(table.fan);
                caps.gpu_vram = supported(table.vram);
                caps.gpu_metrics = caps.gpu_usage
                    || caps.gpu_clock
                    || caps.gpu_temp
                    || caps.gpu_hotspot_temp
                    || caps.gpu_power
                    || caps.fan_speed
                    || caps.gpu_vram;
            }
        }
        let mut features = Features::default();
        if let Ok(settings) = interface(|out| unsafe { (sys.settings)(system, out) }) {
            let table = unsafe { settings.table::<Settings>() };
            let feature =
                |method: unsafe extern "system" fn(ffi::Raw, ffi::Raw, *mut ffi::Raw) -> i32| {
                    interface(|out| unsafe { method(settings.raw(), gpu.raw(), out) })
                        .ok()
                        .filter(|obj| {
                            read_bool(obj, unsafe { obj.table::<Switch>() }.supported) == Some(true)
                        })
                };
            features = Features {
                anti_lag: feature(table.anti_lag),
                boost: feature(table.boost),
                chill: feature(table.chill),
                frtc: feature(table.frtc),
                sharpening: feature(table.sharpening),
            };
            caps.anti_lag = features.anti_lag.is_some();
            caps.radeon_boost = features.boost.is_some();
            caps.radeon_chill = features.chill.is_some();
            caps.frtc = features.frtc.is_some();
            caps.image_sharpening = features.sharpening.is_some();
            state.settings_3d = features.read();
        }
        if let Ok(tuning) = interface(|out| unsafe { (sys.tuning)(system, out) }) {
            let table = unsafe { tuning.table::<Tuning>() };
            let supported =
                |method: unsafe extern "system" fn(ffi::Raw, ffi::Raw, *mut u8) -> i32| {
                    output(0, |out| unsafe { method(tuning.raw(), gpu.raw(), out) })
                        .is_ok_and(|v| v != 0)
                };
            caps.gpu_tuning = supported(table.gfx);
            caps.vram_tuning = supported(table.vram);
            caps.fan_control = supported(table.fan);
        }
        let unsupported_notes = [
            (caps.gpu_tuning, "Manual GPU clock tuning"),
            (caps.vram_tuning, "Manual VRAM tuning"),
            (caps.fan_control, "Manual GPU fan control"),
        ]
        .into_iter()
        .filter(|(supported, _)| !supported)
        .map(|(_, label)| {
            format!("{label} is unavailable on this GPU with its current firmware and driver.")
        })
        .collect();
        Ok(Self {
            adapter: Some(Adapter {
                performance,
                features,
                gpu,
                _runtime: runtime,
            }),
            status: AdlxStatus {
                available: true,
                initialized: true,
                dll_path: Some(Self::dll_path(dll)),
                capabilities: caps,
                gpu: Some(state),
                unsupported_notes,
                error: None,
            },
            last_sample: None,
        })
    }

    pub(crate) fn sample(&mut self) -> Option<&AdlxGpuState> {
        let adapter = self.adapter.as_ref()?;
        let state = self.status.gpu.as_mut()?;
        let caps = &self.status.capabilities;
        if !caps.gpu_metrics
            || self
                .last_sample
                .is_some_and(|last| last.elapsed() < Duration::from_millis(250))
        {
            return Some(state);
        }
        let sample = adapter.performance.as_ref().and_then(|performance| {
            let table = unsafe { performance.table::<Performance>() };
            interface(|out| unsafe {
                (table.current_gpu_metrics)(performance.raw(), adapter.gpu.raw(), out)
            })
            .ok()
        });
        self.last_sample = Some(Instant::now());
        let double = |supported,
                      method: fn(
            &Metrics,
        )
            -> unsafe extern "system" fn(ffi::Raw, *mut f64) -> i32| {
            let sample = sample.as_ref().filter(|_| supported)?;
            let get = method(unsafe { sample.table::<Metrics>() });
            output(f64::NAN, |out| unsafe { get(sample.raw(), out) })
                .ok()
                .map(|v| v as f32)
                .filter(|v| v.is_finite())
        };
        let integer = |supported,
                       method: fn(
            &Metrics,
        )
            -> unsafe extern "system" fn(ffi::Raw, *mut i32) -> i32| {
            let sample = sample.as_ref().filter(|_| supported)?;
            read_int(sample, method(unsafe { sample.table::<Metrics>() }))
        };
        state.usage_percent =
            double(caps.gpu_usage, |t| t.usage).filter(|v| (0.0..=100.0).contains(v));
        state.clock_mhz = integer(caps.gpu_clock, |t| t.clock).map(|v| v as f32);
        state.temp_c = double(caps.gpu_temp, |t| t.temp).filter(|v| (-50.0..=150.0).contains(v));
        state.hotspot_temp_c =
            double(caps.gpu_hotspot_temp, |t| t.hotspot).filter(|v| (-50.0..=150.0).contains(v));
        state.power_w = double(caps.gpu_power, |t| t.power).filter(|&v| v >= 0.);
        state.fan_rpm = integer(caps.fan_speed, |t| t.fan);
        state.vram_used_mb = integer(caps.gpu_vram, |t| t.vram).map(|v| v as f32);
        Some(state)
    }

    pub(crate) fn set_settings(&mut self, settings: &Adlx3DSettings) -> Result<(), String> {
        validate_support(&self.status.capabilities, settings)?;
        let adapter = self.adapter.as_ref().ok_or("ADLX is unavailable")?;
        let features = &adapter.features;
        let result = apply_settings(features, settings);
        let actual = features.read();
        if let Some(gpu) = &mut self.status.gpu {
            gpu.settings_3d = actual.clone();
        }
        result?;
        for (name, matches) in [
            (
                "Anti-Lag",
                requested_matches(settings.anti_lag, actual.anti_lag),
            ),
            (
                "Radeon Boost",
                requested_matches(settings.radeon_boost, actual.radeon_boost)
                    && requested_matches(
                        settings.radeon_boost_min_res_pct,
                        actual.radeon_boost_min_res_pct,
                    ),
            ),
            (
                "Radeon Chill",
                requested_matches(settings.radeon_chill, actual.radeon_chill)
                    && requested_matches(settings.chill_min_fps, actual.chill_min_fps)
                    && requested_matches(settings.chill_max_fps, actual.chill_max_fps),
            ),
            (
                "Frame Rate Target Control",
                requested_matches(settings.frtc_enabled, actual.frtc_enabled)
                    && requested_matches(settings.frtc_fps, actual.frtc_fps),
            ),
            (
                "Image Sharpening",
                requested_matches(settings.image_sharpening, actual.image_sharpening)
                    && requested_matches(settings.sharpening_pct, actual.sharpening_pct),
            ),
        ] {
            if !matches {
                return Err(format!(
                    "{name} differs from the requested value after ADLX readback"
                ));
            }
        }
        Ok(())
    }
}

enum Work {
    Sample,
    Set(Adlx3DSettings, Sender<(Result<(), String>, AdlxStatus)>),
}

struct Worker {
    commands: Sender<Work>,
    samples: Receiver<AdlxStatus>,
    thread: JoinHandle<()>,
}

#[derive(Default)]
pub(crate) struct Adlx {
    worker: Option<Worker>,
    status: AdlxStatus,
    sample_pending: bool,
    last_request: Option<Instant>,
}

impl Adlx {
    pub(crate) fn probe(inventory: &[GpuAdapterInfo]) -> Self {
        let (commands, work) = mpsc::channel();
        let (send_sample, samples) = mpsc::channel();
        let (ready, initialized) = mpsc::sync_channel(1);
        let inventory = inventory.to_vec();
        let thread = thread::Builder::new()
            .name("ryzentunerz-adlx".into())
            .spawn(move || {
                // All SDK interfaces live and are released on this thread. The daemon consumes
                // completed samples without waiting for the SDK to acquire a fresh measurement.
                let mut session = Session::probe(&inventory);
                if ready.send(session.status.clone()).is_err() || !session.status.available {
                    return;
                }
                while let Ok(command) = work.recv() {
                    match command {
                        Work::Sample => {
                            session.sample();
                            if send_sample.send(session.status.clone()).is_err() {
                                return;
                            }
                        }
                        Work::Set(settings, reply) => {
                            let result = session.set_settings(&settings);
                            let _ = reply.send((result, session.status.clone()));
                        }
                    }
                }
            });
        match thread {
            Ok(thread) => match initialized.recv() {
                Ok(status) if status.available => Self {
                    worker: Some(Worker {
                        commands,
                        samples,
                        thread,
                    }),
                    status,
                    sample_pending: false,
                    last_request: None,
                },
                status => {
                    let _ = thread.join();
                    Self {
                        status: status.unwrap_or_else(|err| AdlxStatus {
                            error: Some(format!("ADLX probe worker failed: {err}")),
                            ..Default::default()
                        }),
                        worker: None,
                        sample_pending: false,
                        last_request: None,
                    }
                }
            },
            Err(err) => Self {
                status: AdlxStatus {
                    error: Some(format!("Cannot start ADLX probe: {err}")),
                    ..Default::default()
                },
                worker: None,
                sample_pending: false,
                last_request: None,
            },
        }
    }

    pub(crate) fn smoke_probe(inventory: &[GpuAdapterInfo]) -> AdlxStatus {
        let mut session = Session::probe(inventory);
        session.sample();
        session.status.clone()
    }

    pub(crate) fn status(&self) -> &AdlxStatus {
        &self.status
    }

    pub(crate) fn populate(&self, caps: &mut Capabilities) {
        let probed = &self.status.capabilities;
        caps.adlx_available = self.status.available;
        caps.adlx_telemetry = probed.gpu_metrics;
        caps.adlx_3d_settings = probed.anti_lag
            || probed.radeon_boost
            || probed.radeon_chill
            || probed.frtc
            || probed.image_sharpening;
        caps.adlx_gpu_tuning = probed.gpu_tuning || probed.vram_tuning;
        caps.fan_telemetry = probed.fan_speed;
        caps.fan_control = probed.fan_control;
    }

    pub(crate) fn sample(&mut self) -> Option<&AdlxGpuState> {
        let worker = self.worker.as_ref()?;
        if let Ok(status) = worker.samples.try_recv() {
            self.status = status;
            self.sample_pending = false;
        }
        if self.status.capabilities.gpu_metrics
            && !self.sample_pending
            && self
                .last_request
                .is_none_or(|last| last.elapsed() >= Duration::from_millis(250))
        {
            self.sample_pending = worker.commands.send(Work::Sample).is_ok();
            self.last_request = Some(Instant::now());
        }
        self.status.gpu.as_ref()
    }

    pub(crate) fn set_settings(&mut self, settings: &Adlx3DSettings) -> Result<(), String> {
        validate_support(&self.status.capabilities, settings)?;
        let worker = self.worker.as_ref().ok_or("ADLX is unavailable")?;
        let (reply, result) = mpsc::channel();
        worker
            .commands
            .send(Work::Set(settings.clone(), reply))
            .map_err(|err| err.to_string())?;
        let (outcome, status) = result.recv().map_err(|err| err.to_string())?;
        // A pending sample was produced ahead of the settings readback.
        if worker.samples.try_recv().is_ok() {
            self.sample_pending = false;
        }
        self.status = status;
        outcome
    }
}

impl Drop for Adlx {
    fn drop(&mut self) {
        if let Some(Worker {
            commands,
            samples: _,
            thread,
        }) = self.worker.take()
        {
            drop(commands);
            let _ = thread.join();
        }
    }
}

fn requested_matches<T: Eq>(requested: Option<T>, actual: Option<T>) -> bool {
    requested.is_none() || requested == actual
}

fn validate_support(caps: &AdlxCapabilities, s: &Adlx3DSettings) -> Result<(), String> {
    for (name, supported, requested) in [
        ("Anti-Lag", caps.anti_lag, s.anti_lag.is_some()),
        (
            "Radeon Boost",
            caps.radeon_boost,
            s.radeon_boost.is_some() || s.radeon_boost_min_res_pct.is_some(),
        ),
        (
            "Radeon Chill",
            caps.radeon_chill,
            s.radeon_chill.is_some() || s.chill_min_fps.is_some() || s.chill_max_fps.is_some(),
        ),
        (
            "Frame Rate Target Control",
            caps.frtc,
            s.frtc_enabled.is_some() || s.frtc_fps.is_some(),
        ),
        (
            "Image Sharpening",
            caps.image_sharpening,
            s.image_sharpening.is_some() || s.sharpening_pct.is_some(),
        ),
    ] {
        if requested && !supported {
            return Err(format!("{name} is unsupported on the selected GPU"));
        }
    }
    Ok(())
}

fn validate_value(
    obj: &Owned,
    value: u32,
    label: &str,
    get_range: unsafe extern "system" fn(ffi::Raw, *mut IntRange) -> i32,
) -> Result<i32, String> {
    let range = output(IntRange::default(), |out| unsafe {
        get_range(obj.raw(), out)
    })
    .map_err(|err| format!("Cannot read {label} range: {err}"))?;
    let value_i32 = i32::try_from(value).unwrap_or(i32::MAX);
    if value > i32::MAX as u32
        || !(range.min..=range.max).contains(&value_i32)
        || (range.step > 0
            && (i64::from(value_i32) - i64::from(range.min)) % i64::from(range.step) != 0)
    {
        return Err(format!(
            "{label}={value} is outside the supported range {}–{} (step {})",
            range.min, range.max, range.step
        ));
    }
    Ok(value_i32)
}

fn apply_settings(features: &Features, s: &Adlx3DSettings) -> Result<(), String> {
    type Operation<'a> = Box<dyn FnOnce() -> i32 + 'a>;
    let mut operations: Vec<(&str, Operation<'_>)> = Vec::new();
    if let (Some(obj), Some(enable)) = (&features.anti_lag, s.anti_lag) {
        let table = unsafe { obj.table::<AntiLag>() };
        operations.push((
            "Anti-Lag",
            Box::new(move || unsafe { (table.set_enabled)(obj.raw(), enable.into()) }),
        ));
    }
    for (name, obj, enable, value) in [
        (
            "Radeon Boost minimum resolution",
            &features.boost,
            s.radeon_boost,
            s.radeon_boost_min_res_pct,
        ),
        (
            "Frame Rate Target Control FPS",
            &features.frtc,
            s.frtc_enabled,
            s.frtc_fps,
        ),
        (
            "Image Sharpening percentage",
            &features.sharpening,
            s.image_sharpening,
            s.sharpening_pct,
        ),
    ] {
        let Some(obj) = obj else {
            continue;
        };
        let table = unsafe { obj.table::<ScalarSetting>() };
        if let Some(true) = enable {
            operations.push((
                name,
                Box::new(move || unsafe { (table.set_enabled)(obj.raw(), 1) }),
            ));
        }
        if let Some(value) = value {
            let value = validate_value(obj, value, name, table.range)?;
            operations.push((
                name,
                Box::new(move || unsafe { (table.set_value)(obj.raw(), value) }),
            ));
        }
        if let Some(false) = enable {
            operations.push((
                name,
                Box::new(move || unsafe { (table.set_enabled)(obj.raw(), 0) }),
            ));
        }
    }
    if let Some(obj) = &features.chill {
        let table = unsafe { obj.table::<Chill>() };
        let min = s
            .chill_min_fps
            .map(|v| validate_value(obj, v, "Radeon Chill min FPS", table.range))
            .transpose()?;
        let max = s
            .chill_max_fps
            .map(|v| validate_value(obj, v, "Radeon Chill max FPS", table.range))
            .transpose()?;
        if s.radeon_chill == Some(true) {
            operations.push((
                "Radeon Chill",
                Box::new(move || unsafe { (table.set_enabled)(obj.raw(), 1) }),
            ));
        }
        if min.is_some() || max.is_some() {
            let current_max =
                read_int(obj, table.max_fps).ok_or("Cannot read Radeon Chill max FPS")? as i32;
            let current_min =
                read_int(obj, table.min_fps).ok_or("Cannot read Radeon Chill min FPS")? as i32;
            if min.unwrap_or(current_min) > max.unwrap_or(current_max) {
                return Err("Radeon Chill min FPS must be at most max FPS".into());
            }
            let adjust_min = min.map(|v| (table.set_min_fps, v));
            let adjust_max = max.map(|v| (table.set_max_fps, v));
            let ordered = if min.is_some_and(|v| v > current_max) {
                [adjust_max, adjust_min]
            } else {
                [adjust_min, adjust_max]
            };
            for (method, value) in ordered.into_iter().flatten() {
                operations.push((
                    "Radeon Chill FPS",
                    Box::new(move || unsafe { method(obj.raw(), value) }),
                ));
            }
        }
        if s.radeon_chill == Some(false) {
            operations.push((
                "Radeon Chill",
                Box::new(move || unsafe { (table.set_enabled)(obj.raw(), 0) }),
            ));
        }
    }
    for (name, apply) in operations {
        check(apply()).map_err(|err| format!("Could not update {name}: {err}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_dll_is_unavailable_and_does_not_advertise_features() {
        let adlx = Session::load("RyzenTunerz_missing_adlx_abi_test.dll", &[]);
        assert!(!adlx.status.available && !adlx.status.initialized);
        assert!(adlx.status.error.is_some());
        assert_eq!(adlx.status.capabilities, AdlxCapabilities::default());
        assert!(adlx.status.gpu.is_none());
    }

    #[test]
    fn gates_options_without_an_enable_toggle() {
        let request = Adlx3DSettings {
            chill_max_fps: Some(120),
            ..Default::default()
        };
        assert!(
            validate_support(&AdlxCapabilities::default(), &request)
                .unwrap_err()
                .contains("Chill")
        );
        assert!(
            validate_support(
                &AdlxCapabilities {
                    radeon_chill: true,
                    ..Default::default()
                },
                &request
            )
            .is_ok()
        );
    }
}
