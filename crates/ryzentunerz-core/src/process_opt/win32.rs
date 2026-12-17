use super::*;
use std::{
    io,
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_INSUFFICIENT_BUFFER, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
        STILL_ACTIVE,
    },
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        LibraryLoader::{GetModuleHandleW, GetProcAddress},
        RemoteDesktop::ProcessIdToSessionId,
        SystemInformation::{CpuSetInformation, SYSTEM_CPU_SET_INFORMATION},
        Threading::{
            BELOW_NORMAL_PRIORITY_CLASS, GetActiveProcessorGroupCount, GetExitCodeProcess,
            GetPriorityClass, GetProcessAffinityMask, GetProcessInformation, IDLE_PRIORITY_CLASS,
            OpenProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
            PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION,
            ProcessPowerThrottling, QueryFullProcessImageNameW, SetPriorityClass,
            SetProcessAffinityMask, SetProcessInformation,
        },
    },
};

pub(super) struct Windows;

pub(crate) struct Handle(pub HANDLE);

// Owned handles remain valid across threads, and each handle is closed once.
unsafe impl Send for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn last_error(api: &str) -> String {
    format!("{api} failed: {}", io::Error::last_os_error())
}

pub(crate) fn open_target(
    pid: u32,
    expected: Option<&str>,
    require_foreground: bool,
    access: u32,
) -> Result<Handle, String> {
    if protected(pid, expected.unwrap_or_default()) {
        return Err("Protected process".into());
    }
    let mut session = 0;
    let mut daemon_session = 0;
    if unsafe { ProcessIdToSessionId(pid, &mut session) } == 0
        || unsafe { ProcessIdToSessionId(std::process::id(), &mut daemon_session) } == 0
        || session == 0
        || session != daemon_session
    {
        return Err("Process is outside the daemon's interactive session".into());
    }
    let raw = unsafe { OpenProcess(access | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return Err(last_error("OpenProcess"));
    }
    let handle = Handle(raw);
    let mut path = vec![0; 32_768];
    let mut size = path.len() as u32;
    if unsafe { QueryFullProcessImageNameW(raw, 0, path.as_mut_ptr(), &mut size) } == 0 {
        return Err(last_error("QueryFullProcessImageNameW"));
    }
    let path = String::from_utf16_lossy(&path[..size as usize]);
    let exe = Path::new(&path)
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("Process executable is unknown")?;
    if protected(pid, exe) || expected.is_some_and(|name| !exe.eq_ignore_ascii_case(name)) {
        return Err("Process executable changed or is protected".into());
    }
    let foreground = crate::events::foreground_pid();
    if foreground.is_none() || (foreground == Some(pid)) != require_foreground {
        return Err("Foreground changed while opening process".into());
    }
    Ok(handle)
}

struct Change {
    handle: Handle,
    throttling: Option<PROCESS_POWER_THROTTLING_STATE>,
    priority: Option<u32>,
    affinity: Option<usize>,
    sets: Option<(SetCpuSets, Vec<u32>)>,
}

impl Change {
    fn new(handle: Handle) -> Self {
        Self {
            handle,
            throttling: None,
            priority: None,
            affinity: None,
            sets: None,
        }
    }

    fn changed(&self) -> bool {
        self.throttling.is_some()
            || self.priority.is_some()
            || self.affinity.is_some()
            || self.sets.is_some()
    }

    fn set_qos(&mut self, mode: ProcessQosMode) -> Result<(), String> {
        let mut original = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ..Default::default()
        };
        if unsafe {
            GetProcessInformation(
                self.handle.0,
                ProcessPowerThrottling,
                (&raw mut original).cast(),
                size_of_val(&original) as u32,
            )
        } == 0
        {
            return Err(last_error("GetProcessInformation(ProcessPowerThrottling)"));
        }
        let bit = PROCESS_POWER_THROTTLING_EXECUTION_SPEED;
        let mut wanted = original;
        wanted.ControlMask |= bit;
        match mode {
            ProcessQosMode::HighQos => wanted.StateMask &= !bit,
            ProcessQosMode::EcoQos => wanted.StateMask |= bit,
            ProcessQosMode::Unchanged => return Ok(()),
        }
        if original.ControlMask != wanted.ControlMask || original.StateMask != wanted.StateMask {
            write_qos(self.handle.0, &wanted)?;
            self.throttling = Some(original);
        }
        Ok(())
    }

    fn lower_priority(&mut self) -> Result<(), String> {
        let original = unsafe { GetPriorityClass(self.handle.0) };
        match original {
            0 => Err(last_error("GetPriorityClass")),
            IDLE_PRIORITY_CLASS | BELOW_NORMAL_PRIORITY_CLASS => Ok(()),
            _ => {
                if unsafe { SetPriorityClass(self.handle.0, BELOW_NORMAL_PRIORITY_CLASS) } == 0 {
                    return Err(last_error("SetPriorityClass"));
                }
                self.priority = Some(original);
                Ok(())
            }
        }
    }

    fn set_affinity(
        &mut self,
        options: &AppBoostOptions,
        topology: Option<&CpuTopologyInfo>,
    ) -> Result<(), String> {
        // A legacy process affinity mask describes only one group. Restrict this policy to
        // single-group hosts so the original selection can always be restored.
        if unsafe { GetActiveProcessorGroupCount() } != 1 {
            return Err("Process affinity requires a single Windows processor group".into());
        }
        let (mut process, mut system) = (0, 0);
        if unsafe { GetProcessAffinityMask(self.handle.0, &mut process, &mut system) } == 0 {
            return Err(last_error("GetProcessAffinityMask"));
        }
        let wanted = affinity_mask(options, topology, 0, (process & system) as u64)
            .ok_or("No selected processors are available inside the process affinity mask")?;
        if options.use_cpu_sets
            && let Some(api) = CpuSets::resolve()
        {
            let original = api.original(self.handle.0)?;
            let selected = api.select(self.handle.0, wanted, &original)?;
            if selected.is_empty() {
                return Err("No available CPU sets match the selected processors".into());
            }
            if selected != original {
                if unsafe { (api.set)(self.handle.0, selected.as_ptr(), selected.len() as u32) }
                    == 0
                {
                    return Err(last_error("SetProcessDefaultCpuSets"));
                }
                self.sets = Some((api.set, original));
            }
        } else if wanted as usize != process {
            if unsafe { SetProcessAffinityMask(self.handle.0, wanted as usize) } == 0 {
                return Err(last_error("SetProcessAffinityMask"));
            }
            self.affinity = Some(process);
        }
        Ok(())
    }
}

fn write_qos(handle: HANDLE, state: &PROCESS_POWER_THROTTLING_STATE) -> Result<(), String> {
    if unsafe {
        SetProcessInformation(
            handle,
            ProcessPowerThrottling,
            (state as *const PROCESS_POWER_THROTTLING_STATE).cast(),
            size_of_val(state) as u32,
        )
    } == 0
    {
        return Err(last_error("SetProcessInformation(ProcessPowerThrottling)"));
    }
    Ok(())
}

impl ProcessChange for Change {
    fn alive(&self) -> bool {
        let mut code = 0;
        unsafe { GetExitCodeProcess(self.handle.0, &mut code) == 0 || code == STILL_ACTIVE as u32 }
    }

    fn restore(&mut self) -> Vec<String> {
        let mut warnings = Vec::new();
        if !self.changed() || !self.alive() {
            return warnings;
        }
        if let Some(state) = &self.throttling {
            match write_qos(self.handle.0, state) {
                Ok(()) => self.throttling = None,
                Err(err) => warnings.push(err),
            }
        }
        if let Some(priority) = self.priority {
            if unsafe { SetPriorityClass(self.handle.0, priority) } == 0 {
                warnings.push(last_error("Restore priority"));
            } else {
                self.priority = None;
            }
        }
        if let Some(mask) = self.affinity {
            if unsafe { SetProcessAffinityMask(self.handle.0, mask) } == 0 {
                warnings.push(last_error("Restore affinity"));
            } else {
                self.affinity = None;
            }
        }
        if let Some((set, ids)) = &self.sets {
            let ptr = if ids.is_empty() { null() } else { ids.as_ptr() };
            if unsafe { set(self.handle.0, ptr, ids.len() as u32) } == 0 {
                warnings.push(last_error("Restore CPU sets"));
            } else {
                self.sets = None;
            }
        }
        warnings
    }
}

impl Drop for Change {
    fn drop(&mut self) {
        self.restore();
    }
}

type KernelProc = unsafe extern "system" fn() -> isize;
type GetCpuSets =
    unsafe extern "system" fn(*mut SYSTEM_CPU_SET_INFORMATION, u32, *mut u32, HANDLE, u32) -> i32;
type GetDefaultCpuSets = unsafe extern "system" fn(HANDLE, *mut u32, u32, *mut u32) -> i32;
type SetCpuSets = unsafe extern "system" fn(HANDLE, *const u32, u32) -> i32;

struct CpuSets {
    system: GetCpuSets,
    get: GetDefaultCpuSets,
    set: SetCpuSets,
}

impl CpuSets {
    fn resolve() -> Option<Self> {
        let name = "kernel32.dll".encode_utf16().chain([0]).collect::<Vec<_>>();
        let module = unsafe { GetModuleHandleW(name.as_ptr()) };
        if module.is_null() {
            return None;
        }
        // Each export is cast to its documented Win32 signature.
        Some(unsafe {
            Self {
                system: std::mem::transmute::<KernelProc, GetCpuSets>(GetProcAddress(
                    module,
                    c"GetSystemCpuSetInformation".as_ptr().cast(),
                )?),
                get: std::mem::transmute::<KernelProc, GetDefaultCpuSets>(GetProcAddress(
                    module,
                    c"GetProcessDefaultCpuSets".as_ptr().cast(),
                )?),
                set: std::mem::transmute::<KernelProc, SetCpuSets>(GetProcAddress(
                    module,
                    c"SetProcessDefaultCpuSets".as_ptr().cast(),
                )?),
            }
        })
    }

    fn original(&self, handle: HANDLE) -> Result<Vec<u32>, String> {
        let mut count = 0;
        let ok = unsafe { (self.get)(handle, null_mut(), 0, &mut count) };
        if ok == 0
            && (unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER
                || count == 0
                || count > 4096)
        {
            return Err(last_error("GetProcessDefaultCpuSets"));
        }
        if count == 0 {
            return Ok(Vec::new());
        }
        let mut ids = vec![0; count as usize];
        if unsafe { (self.get)(handle, ids.as_mut_ptr(), count, &mut count) } == 0 {
            return Err(last_error("GetProcessDefaultCpuSets"));
        }
        ids.truncate(count as usize);
        Ok(ids)
    }

    fn select(&self, handle: HANDLE, wanted: u64, original: &[u32]) -> Result<Vec<u32>, String> {
        let mut length = 0;
        unsafe { (self.system)(null_mut(), 0, &mut length, handle, 0) };
        if length == 0 || length > 1024 * 1024 {
            return Err(last_error("GetSystemCpuSetInformation"));
        }
        let mut buffer = vec![0u64; (length as usize).div_ceil(size_of::<u64>())];
        if unsafe { (self.system)(buffer.as_mut_ptr().cast(), length, &mut length, handle, 0) } == 0
        {
            return Err(last_error("GetSystemCpuSetInformation"));
        }
        let mut bytes =
            unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), length as usize) };
        let mut selected = Vec::new();
        while let Some(header) = bytes.get(..8) {
            let size =
                u32::from_ne_bytes(header[..4].try_into().expect("CPU set size field")) as usize;
            let kind = i32::from_ne_bytes(header[4..].try_into().expect("CPU set type field"));
            let record = bytes
                .get(..size)
                .filter(|record| record.len() >= 8)
                .ok_or("Invalid CPU set record")?;
            if kind == CpuSetInformation && record.len() >= size_of::<SYSTEM_CPU_SET_INFORMATION>()
            {
                let set = unsafe {
                    record
                        .as_ptr()
                        .cast::<SYSTEM_CPU_SET_INFORMATION>()
                        .read_unaligned()
                        .Anonymous
                        .CpuSet
                };
                let flags = unsafe { set.Anonymous1.AllFlags };
                let available = flags & 2 == 0 || flags & 4 != 0;
                if set.Group == 0
                    && available
                    && wanted
                        .checked_shr(u32::from(set.LogicalProcessorIndex))
                        .is_some_and(|mask| mask & 1 != 0)
                    && (original.is_empty() || original.contains(&set.Id))
                {
                    selected.push(set.Id);
                }
            }
            bytes = &bytes[size..];
        }
        selected.sort_unstable();
        Ok(selected)
    }
}

pub(crate) fn foreground_policy(
    pid: u32,
    exe: Option<&str>,
    options: &AppBoostOptions,
    topology: Option<&CpuTopologyInfo>,
) -> (Option<Box<dyn ProcessChange>>, Vec<String>) {
    let access = PROCESS_SET_INFORMATION;
    let needs_affinity = options.affinity_policy != CpuAffinityPolicy::Unchanged;
    let mut warnings = Vec::new();
    let mut query_affinity = needs_affinity;
    let handle = if needs_affinity {
        match open_target(pid, exe, true, access | PROCESS_QUERY_INFORMATION) {
            Ok(handle) => Ok(handle),
            Err(err) => {
                warnings.push(format!("Process affinity unavailable: {err}"));
                query_affinity = false;
                open_target(pid, exe, true, access)
            }
        }
    } else {
        open_target(pid, exe, true, access)
    };
    let mut change = match handle {
        Ok(handle) => Change::new(handle),
        Err(err) => {
            warnings.push(err);
            return (None, warnings);
        }
    };
    if options.qos_mode != ProcessQosMode::Unchanged
        && let Err(err) = change.set_qos(options.qos_mode)
    {
        warnings.push(err);
    }
    if query_affinity && let Err(err) = change.set_affinity(options, topology) {
        warnings.push(err);
    }
    (
        change
            .changed()
            .then(|| Box::new(change) as Box<dyn ProcessChange>),
        warnings,
    )
}

impl BackgroundPlatform for Windows {
    fn foreground(&self) -> Option<u32> {
        crate::events::foreground_pid()
    }

    fn processes(&self) -> Vec<(u32, String)> {
        let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if raw == INVALID_HANDLE_VALUE {
            return Vec::new();
        }
        let snapshot = Handle(raw);
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = unsafe { Process32FirstW(snapshot.0, &mut entry) };
        let mut processes = Vec::new();
        while ok != 0 {
            let end = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            processes.push((
                entry.th32ProcessID,
                String::from_utf16_lossy(&entry.szExeFile[..end]),
            ));
            ok = unsafe { Process32NextW(snapshot.0, &mut entry) };
        }
        processes
    }

    fn apply(
        &self,
        pid: u32,
        expected: &str,
        below_normal: bool,
    ) -> Result<Box<dyn ProcessChange>, String> {
        let handle = open_target(pid, Some(expected), false, PROCESS_SET_INFORMATION)?;
        let mut change = Change::new(handle);
        change.set_qos(ProcessQosMode::EcoQos)?;
        if below_normal {
            change.lower_priority()?;
        }
        Ok(Box::new(change))
    }
}
