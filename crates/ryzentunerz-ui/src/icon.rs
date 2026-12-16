const ICO: &[u8] = include_bytes!("../../../assets/icon.ico");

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

pub fn window_icon() -> Option<egui::IconData> {
    if u16_at(ICO, 0)? != 0 || u16_at(ICO, 2)? != 1 {
        return None;
    }
    let count = usize::from(u16_at(ICO, 4)?);
    for size in [64, 48, 32] {
        for i in 0..count {
            let entry = 6 + i * 16;
            if *ICO.get(entry)? != size || *ICO.get(entry + 1)? != size {
                continue;
            }
            let offset = usize::try_from(u32_at(ICO, entry + 12)?).ok()?;
            let length = usize::try_from(u32_at(ICO, entry + 8)?).ok()?;
            let dib = ICO.get(offset..offset.checked_add(length)?)?;
            let header = usize::try_from(u32_at(dib, 0)?).ok()?;
            let width = u32_at(dib, 4)?;
            let height = u32_at(dib, 8)? / 2;
            if header < 40
                || width != u32::from(size)
                || height != u32::from(size)
                || u16_at(dib, 12)? != 1
                || u16_at(dib, 14)? != 32
                || u32_at(dib, 16)? != 0
            {
                continue;
            }
            let row = usize::try_from(width).ok()?.checked_mul(4)?;
            let pixels = dib.get(header..header.checked_add(row.checked_mul(height as usize)?)?)?;
            let mut rgba = Vec::with_capacity(pixels.len());
            for y in (0..height as usize).rev() {
                for pixel in pixels[y * row..(y + 1) * row].as_chunks::<4>().0 {
                    rgba.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
                }
            }
            return Some(egui::IconData {
                rgba,
                width,
                height,
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn icon_frames_are_valid_and_window_icon_has_pixels() {
        assert_eq!(u16_at(ICO, 2), Some(1));
        assert_eq!(u16_at(ICO, 4), Some(7));
        for (i, size) in [16_u32, 24, 32, 48, 64, 128, 256].into_iter().enumerate() {
            let entry = 6 + i * 16;
            assert_eq!(u32::from(ICO[entry]), size % 256);
            assert_eq!(u32::from(ICO[entry + 1]), size % 256);
            let len = u32_at(ICO, entry + 8).unwrap() as usize;
            let offset = u32_at(ICO, entry + 12).unwrap() as usize;
            let frame = &ICO[offset..offset + len];
            if size < 128 {
                assert_eq!(u32_at(frame, 0), Some(40));
                assert_eq!(u32_at(frame, 4), Some(size));
                assert_eq!(u32_at(frame, 8), Some(size * 2));
                assert_eq!(u16_at(frame, 14), Some(32));
                assert_eq!(u32_at(frame, 16), Some(0));
                assert!(len >= 40 + (size * size * 4) as usize);
            } else {
                assert_eq!(&frame[..8], b"\x89PNG\r\n\x1a\n");
                assert_eq!(u32::from_be_bytes(frame[16..20].try_into().unwrap()), size);
                assert_eq!(u32::from_be_bytes(frame[20..24].try_into().unwrap()), size);
            }
        }
        let icon = window_icon().unwrap();
        assert_eq!((icon.width, icon.height), (64, 64));
        assert_eq!(icon.rgba.len(), (icon.width * icon.height * 4) as usize);
        assert!(icon.rgba.as_chunks::<4>().0.iter().any(|p| p[3] != 0));
    }
}
