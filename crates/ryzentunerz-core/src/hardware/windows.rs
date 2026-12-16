use super::{GpuAdapterInfo, SecurityStatus, classify_gpu};
use std::{
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_SUCCESS},
    Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
    System::{
        Registry::*,
        SystemInformation::{
            GetLogicalProcessorInformationEx, RelationProcessorCore,
            SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
        },
        Threading::{
            ALL_PROCESSOR_GROUPS, GetActiveProcessorCount, GetCurrentProcess, OpenProcessToken,
        },
    },
};

pub(super) fn topology() -> Option<(u32, u32)> {
    let mut len = 0;
    // Only the common header is present at a fixed offset. Records have variable lengths.
    unsafe {
        GetLogicalProcessorInformationEx(RelationProcessorCore, null_mut(), &mut len);
        if len == 0 {
            return None;
        }
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        if GetLogicalProcessorInformationEx(
            RelationProcessorCore,
            buf.as_mut_ptr().cast(),
            &mut len,
        ) == 0
        {
            return None;
        }
        let mut physical = 0;
        let mut pos = 0;
        while pos < len {
            if len - pos < 8 {
                return None;
            }
            let record = buf
                .as_ptr()
                .cast::<u8>()
                .add(pos as usize)
                .cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>();
            let size = (&raw const (*record).Size).read_unaligned();
            if size < 8 || size > len - pos {
                return None;
            }
            physical += 1;
            pos += size;
        }
        let logical = GetActiveProcessorCount(ALL_PROCESSOR_GROUPS);
        (physical > 0 && logical >= physical).then_some((logical, physical))
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            RegCloseKey(self.0);
        }
    }
}
impl Key {
    fn open(root: HKEY, path: &str) -> Option<Self> {
        let mut h = null_mut();
        let rc = unsafe { RegOpenKeyExW(root, wide(path).as_ptr(), 0, KEY_READ, &mut h) };
        (rc == ERROR_SUCCESS).then(|| Self(h))
    }

    fn string(&self, name: &str) -> Option<String> {
        let mut buf = [0u16; 1024];
        let mut len = size_of_val(&buf) as u32;
        let rc = unsafe {
            RegGetValueW(
                self.0,
                null(),
                wide(name).as_ptr(),
                RRF_RT_REG_SZ,
                null_mut(),
                buf.as_mut_ptr().cast(),
                &mut len,
            )
        };
        (rc == ERROR_SUCCESS && len > 2)
            .then(|| String::from_utf16_lossy(&buf[..len as usize / 2 - 1]))
    }
}

fn dword(path: &str, name: &str) -> Option<u32> {
    let mut value = 0u32;
    let mut len = 4;
    let rc = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            wide(path).as_ptr(),
            wide(name).as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut value as *mut u32).cast(),
            &mut len,
        )
    };
    (rc == ERROR_SUCCESS).then_some(value)
}

fn visit_subkeys(path: &str, mut visit: impl FnMut(&Key, &str)) {
    let Some(root) = Key::open(HKEY_LOCAL_MACHINE, path) else {
        return;
    };
    for index in 0.. {
        let mut buf = [0u16; 256];
        let mut len = buf.len() as u32;
        if unsafe {
            RegEnumKeyExW(
                root.0,
                index,
                buf.as_mut_ptr(),
                &mut len,
                null(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        } != ERROR_SUCCESS
        {
            break;
        }
        let sub = String::from_utf16_lossy(&buf[..len as usize]);
        let Some(key) = Key::open(root.0, &sub) else {
            continue;
        };
        visit(&key, &sub);
    }
}

pub(crate) fn discrete_luids() -> Vec<String> {
    let mut luids = Vec::new();
    visit_subkeys(r"SOFTWARE\Microsoft\DirectX", |key, _| {
        let Some(name) = key.string("Description") else {
            return;
        };
        if !classify_gpu(&name, "", "").1 {
            return;
        }
        let mut luid = 0u64;
        let mut len = 8;
        let rc = unsafe {
            RegGetValueW(
                key.0,
                null(),
                wide("AdapterLuid").as_ptr(),
                RRF_RT_REG_QWORD,
                null_mut(),
                (&mut luid as *mut u64).cast(),
                &mut len,
            )
        };
        if rc == ERROR_SUCCESS && luid != 0 {
            luids.push(format!("luid_0x{:08x}_0x{:08x}_", luid >> 32, luid as u32));
        }
    });
    luids
}

pub(super) fn gpus() -> Vec<GpuAdapterInfo> {
    let mut result = Vec::new();
    visit_subkeys(
        r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}",
        |key, sub| {
            if sub.len() != 4 || !sub.bytes().all(|b| b.is_ascii_digit()) {
                return;
            }
            let Some(name) = key.string("DriverDesc") else {
                return;
            };
            let (vendor, is_discrete) = classify_gpu(
                &name,
                &key.string("ProviderName").unwrap_or_default(),
                &key.string("MatchingDeviceId").unwrap_or_default(),
            );
            result.push(GpuAdapterInfo {
                name,
                vendor,
                is_discrete,
                driver_version: key.string("DriverVersion"),
            });
        },
    );
    result
}

fn elevated() -> bool {
    let mut token = null_mut();
    let mut elevation = TOKEN_ELEVATION::default();
    let mut returned = 0;
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            size_of_val(&elevation) as u32,
            &mut returned,
        );
        CloseHandle(token);
        ok != 0 && elevation.TokenIsElevated != 0
    }
}

// The workspace does not enable Win32_System_Services. Use only the query access rights.
fn pawnio_running() -> Option<bool> {
    type ScHandle = *mut std::ffi::c_void;
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenSCManagerW(machine: *const u16, database: *const u16, access: u32) -> ScHandle;
        fn OpenServiceW(manager: ScHandle, name: *const u16, access: u32) -> ScHandle;
        fn QueryServiceStatus(service: ScHandle, status: *mut [u32; 7]) -> i32;
        fn CloseServiceHandle(handle: ScHandle) -> i32;
    }
    unsafe {
        let manager = OpenSCManagerW(null(), null(), 1); // SC_MANAGER_CONNECT
        if manager.is_null() {
            return None;
        }
        let service = OpenServiceW(manager, wide("PawnIO").as_ptr(), 4); // SERVICE_QUERY_STATUS
        CloseServiceHandle(manager);
        if service.is_null() {
            return None;
        }
        let mut status = [0; 7]; // SERVICE_STATUS consists of seven DWORDs.
        let ok = QueryServiceStatus(service, &mut status);
        CloseServiceHandle(service);
        (ok != 0).then_some(status[1] == 4) // SERVICE_RUNNING
    }
}

pub(super) fn security(status: &mut SecurityStatus) {
    status.is_elevated = elevated();
    let guard = r"SYSTEM\CurrentControlSet\Control\DeviceGuard";
    status.vbs_status = dword(guard, "EnableVirtualizationBasedSecurity").unwrap_or(u32::MAX);
    if status.vbs_status == 1 {
        status
            .warnings
            .push("VBS configured. Runtime status has not been verified.".into());
    }
    status.hvci_enabled = dword(
        &format!(r"{guard}\Scenarios\HypervisorEnforcedCodeIntegrity"),
        "Enabled",
    ) == Some(1);
    let lib = r"C:\Program Files\PawnIO\PawnIOLib.dll";
    status.pawnio_lib_path = Path::new(lib).is_file().then(|| lib.to_owned());
    let service = Key::open(
        HKEY_LOCAL_MACHINE,
        r"SYSTEM\CurrentControlSet\Services\PawnIO",
    )
    .is_some();
    status.pawnio_installed = service || status.pawnio_lib_path.is_some();
    if service {
        match pawnio_running() {
            Some(running) => status.pawnio_service_running = running,
            None => status
                .warnings
                .push("Unable to verify PawnIO service state.".into()),
        }
    }
}
