// Win32 resource records: a null header, individual icons, and their group.
fn u16_at(data: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        data.get(offset..offset + 2)?.try_into().ok()?,
    ))
}
fn u32_at(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        data.get(offset..offset + 4)?.try_into().ok()?,
    ))
}
fn word(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}
fn dword(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}
fn record(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) -> Option<()> {
    dword(out, u32::try_from(data.len()).ok()?);
    dword(out, 32);
    word(out, 0xffff);
    word(out, kind);
    word(out, 0xffff);
    word(out, id);
    dword(out, 0);
    word(out, 0x1030);
    word(out, 0x0409);
    dword(out, 0);
    dword(out, 0);
    out.extend_from_slice(data);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
    Some(())
}

pub fn build(ico: &[u8]) -> Option<Vec<u8>> {
    if u16_at(ico, 0)? != 0 || u16_at(ico, 2)? != 1 {
        return None;
    }
    let count = u16_at(ico, 4)?;
    if count == 0 {
        return None;
    }
    let mut out = vec![0; 32];
    out[4..8].copy_from_slice(&32_u32.to_le_bytes());
    out[8..12].copy_from_slice(&[0xff, 0xff, 0, 0]);
    out[12..16].copy_from_slice(&[0xff, 0xff, 0, 0]);
    let mut group = vec![0, 0, 1, 0];
    word(&mut group, count);
    for i in 0..count {
        let pos = 6 + usize::from(i) * 16;
        let entry = ico.get(pos..pos + 16)?;
        let len = usize::try_from(u32_at(entry, 8)?).ok()?;
        let offset = usize::try_from(u32_at(entry, 12)?).ok()?;
        let data = ico.get(offset..offset.checked_add(len)?)?;
        let id = i.checked_add(1)?;
        record(&mut out, 3, id, data)?;
        group.extend_from_slice(&entry[..12]);
        word(&mut group, id);
    }
    record(&mut out, 14, 1, &group)?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resource_contains_all_icon_images_and_group() {
        let ico = include_bytes!("../assets/icon.ico");
        let res = build(ico).unwrap();
        assert_eq!(&res[..8], &[0, 0, 0, 0, 32, 0, 0, 0]);
        let mut pos = 32;
        for id in 1..=7 {
            assert_eq!(u16_at(&res, pos + 10), Some(3));
            assert_eq!(u16_at(&res, pos + 14), Some(id));
            let size = u32_at(&res, pos).unwrap() as usize;
            let entry = 6 + (usize::from(id) - 1) * 16;
            let offset = u32_at(ico, entry + 12).unwrap() as usize;
            assert_eq!(&res[pos + 32..pos + 32 + size], &ico[offset..offset + size]);
            pos = (pos + 32 + size + 3) & !3;
        }
        assert_eq!(u16_at(&res, pos + 10), Some(14));
        assert_eq!(u16_at(&res, pos + 14), Some(1));
        assert_eq!(u16_at(&res, pos + 36), Some(7));
        assert!(build(&ico[..20]).is_none());
    }
}
