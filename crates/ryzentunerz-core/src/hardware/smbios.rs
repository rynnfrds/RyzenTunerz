pub(crate) struct Record<'a> {
    pub fields: &'a [u8],
    strings: &'a [u8],
}

impl Record<'_> {
    pub fn string(&self, offset: usize) -> String {
        self.fields
            .get(offset)
            .copied()
            .and_then(|index| index.checked_sub(1))
            .and_then(|index| self.strings.split(|&byte| byte == 0).nth(index.into()))
            .map_or_else(String::new, |bytes| {
                String::from_utf8_lossy(bytes).trim().to_owned()
            })
    }
}

pub(crate) fn records(raw: &[u8]) -> impl Iterator<Item = Record<'_>> {
    let mut bytes = raw
        .get(4..8)
        .and_then(|length| length.try_into().ok())
        .map(u32::from_le_bytes)
        .and_then(|length| raw.get(8..)?.get(..length as usize))
        .unwrap_or_default();
    std::iter::from_fn(move || {
        let length = usize::from(*bytes.get(1)?);
        if length < 4 || bytes.first() == Some(&127) {
            return None;
        }
        let fields = bytes.get(..length)?;
        let strings = bytes.get(length..)?;
        let end = strings.windows(2).position(|pair| pair == [0, 0])?;
        bytes = &strings[end + 2..];
        Some(Record {
            fields,
            strings: &strings[..end],
        })
    })
    .fuse()
}

#[cfg(windows)]
pub(crate) fn read() -> Vec<u8> {
    use windows_sys::Win32::System::SystemInformation::GetSystemFirmwareTable;
    const RSMB: u32 = u32::from_be_bytes(*b"RSMB");
    let size = unsafe { GetSystemFirmwareTable(RSMB, 0, std::ptr::null_mut(), 0) };
    if !(8..=16 * 1024 * 1024).contains(&size) {
        return Vec::new();
    }
    let mut raw = vec![0; size as usize];
    let written = unsafe { GetSystemFirmwareTable(RSMB, 0, raw.as_mut_ptr().cast(), size) };
    if written > size {
        return Vec::new();
    }
    raw.truncate(written as usize);
    raw
}

#[cfg(not(windows))]
pub(crate) fn read() -> Vec<u8> {
    Vec::new()
}
