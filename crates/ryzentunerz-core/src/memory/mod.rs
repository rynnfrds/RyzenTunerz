use crate::hardware::smbios;
use ryzentunerz_common::{MemoryBandwidthResult, MemoryDiagnostics, MemoryModuleInfo};
use std::{
    hint::black_box,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MIB: u64 = 1024 * 1024;

pub fn parse_smbios_memory(raw: &[u8]) -> MemoryDiagnostics {
    let mut info = MemoryDiagnostics::default();
    let mut slots = 0;
    let mut unknown_device = false;
    for record in smbios::records(raw).filter(|record| record.fields[0] == 17) {
        let fields = record.fields;
        let word = |offset| {
            fields
                .get(offset..offset + 2)?
                .try_into()
                .ok()
                .map(u16::from_le_bytes)
        };
        let dword = |offset| {
            fields
                .get(offset..offset + 4)?
                .try_into()
                .ok()
                .map(u32::from_le_bytes)
        };
        slots += 1;
        let capacity_bytes = match word(0x0c) {
            Some(0) => continue,
            Some(0x7fff) => u64::from(dword(0x1c).unwrap_or(0) & 0x7fff_ffff) * MIB,
            Some(0xffff) | None => 0,
            Some(size) if size & 0x8000 != 0 => u64::from(size & 0x7fff) * 1024,
            Some(size) => u64::from(size) * MIB,
        };
        if capacity_bytes == 0 {
            unknown_device = true;
        }
        let speed = |offset, extended| match word(offset)? {
            0 => None,
            0xffff => dword(extended).filter(|&speed| speed != 0),
            speed => Some(u32::from(speed)),
        };
        let width = |offset| {
            word(offset)
                .filter(|w| !matches!(w, 0 | 0xffff))
                .map(u32::from)
        };
        let technology = match fields.get(0x12) {
            Some(24) => "DDR3",
            Some(26) => "DDR4",
            Some(27) => "LPDDR",
            Some(28) => "LPDDR2",
            Some(29) => "LPDDR3",
            Some(30) => "LPDDR4",
            Some(34) => "DDR5",
            Some(35) => "LPDDR5",
            Some(36) => "LPDDR5X",
            _ => "Unknown",
        };
        info.modules.push(MemoryModuleInfo {
            slot: record.string(0x10),
            bank_label: record.string(0x11),
            manufacturer: record.string(0x17),
            part_number: record.string(0x1a),
            capacity_bytes,
            configured_speed_mts: speed(0x20, 0x58),
            rated_speed_mts: speed(0x15, 0x54),
            data_width_bits: width(0x0a),
            total_width_bits: width(0x08),
            technology: technology.into(),
        });
    }
    info.total_slots = (slots > 0).then_some(slots);
    info.populated_slots = info.modules.len() as u32;
    info.installed_ram_mb = info
        .modules
        .iter()
        .map(|module| module.capacity_bytes)
        .sum::<u64>()
        / MIB;
    if let Some(first) = info.modules.first() {
        info.technology = if info
            .modules
            .iter()
            .all(|module| module.technology == first.technology)
        {
            first.technology.clone()
        } else {
            "Mixed".into()
        };
        info.configured_speed_mts = info
            .modules
            .iter()
            .map(|module| module.configured_speed_mts)
            .try_fold(u32::MAX, |slowest, speed| Some(slowest.min(speed?)));
        info.effective_transfer_mts = info.configured_speed_mts;
        if !unknown_device {
            info.aggregate_bus_width_bits = info
                .modules
                .iter()
                .try_fold(0u32, |sum, module| sum.checked_add(module.data_width_bits?));
        }
    }
    if let (Some(width), Some(speed)) = (info.aggregate_bus_width_bits, info.configured_speed_mts) {
        info.theoretical_peak_gbps = Some(width as f32 / 8. * speed as f32 / 1000.);
    }
    info.topology_note = "Aggregate data width sums populated SMBIOS device widths. DDR5 DIMMs can contain two 32-bit subchannels, and LPDDR5 devices may be reported as separate subchannels. Firmware device count alone does not establish memory-controller channel count or independent wiring.".into();
    info.bandwidth_limitation_note = "Integrated Radeon graphics share system RAM bandwidth with the CPU. Theoretical bandwidth is estimated from firmware-reported width and configured speed. The installed-to-usable capacity difference also includes other hardware reservations.".into();
    info
}

pub fn inspect(raw: &[u8], has_igpu: bool) -> MemoryDiagnostics {
    let mut info = parse_smbios_memory(raw);
    refresh_pressure(&mut info);
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::GetPhysicallyInstalledSystemMemory;
        let mut kb = 0;
        if unsafe { GetPhysicallyInstalledSystemMemory(&mut kb) } != 0 {
            info.installed_ram_mb = kb / 1024;
        }
    }
    if has_igpu && info.usable_ram_mb > 0 {
        info.uma_reserved_mb = info.installed_ram_mb.checked_sub(info.usable_ram_mb);
    }
    info
}

pub fn refresh_pressure(info: &mut MemoryDiagnostics) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut status = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        if unsafe { GlobalMemoryStatusEx(&mut status) } != 0 {
            info.usable_ram_mb = status.ullTotalPhys / MIB;
            info.available_ram_mb = status.ullAvailPhys / MIB;
            info.used_ram_mb = (status.ullTotalPhys.saturating_sub(status.ullAvailPhys)) / MIB;
            info.memory_pressure_percent = status.dwMemoryLoad as f32;
        }
    }
    #[cfg(not(windows))]
    let _ = info;
}

pub fn run_memory_bandwidth_benchmark() -> Result<MemoryBandwidthResult, String> {
    const SIZE: usize = 64 * MIB as usize;
    let mut buffer = Vec::new();
    buffer
        .try_reserve_exact(SIZE / size_of::<u64>())
        .map_err(|err| err.to_string())?;
    buffer.resize(SIZE / size_of::<u64>(), 0x1234_5678_u64);
    let (source, target) = buffer.split_at_mut(SIZE / (2 * size_of::<u64>()));
    let (read_gbps, read_time) = bandwidth(size_of_val(source), || {
        black_box(
            black_box(&*source)
                .iter()
                .fold(0u64, |sum, value| sum.wrapping_add(*value)),
        );
    });
    let (copy_gbps, copy_time) = bandwidth(size_of_val(source), || {
        black_box(&mut *target).copy_from_slice(black_box(&*source));
        black_box(&*target);
    });
    Ok(MemoryBandwidthResult {
        measured_at_unix_ms: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64,
        buffer_size_mb: 64,
        read_gbps,
        copy_gbps,
        duration_ms: (read_time + copy_time).as_millis() as u64,
    })
}

fn bandwidth(bytes: usize, mut pass: impl FnMut()) -> (f32, Duration) {
    let start = Instant::now();
    let mut passes = 0;
    let elapsed = loop {
        pass();
        passes += 1;
        let elapsed = start.elapsed();
        if elapsed >= Duration::from_millis(120) {
            break elapsed;
        }
    };
    (
        bytes as f32 * passes as f32 / elapsed.as_secs_f32() / 1e9,
        elapsed,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(technology: u8, devices: usize, width: u16, speed: u32) -> Vec<u8> {
        let mut raw = vec![0; 8];
        for _ in 0..devices {
            let mut device = [0u8; 0x5c];
            device[0] = 17;
            device[1] = device.len() as u8;
            device[8..10].copy_from_slice(&width.to_le_bytes());
            device[10..12].copy_from_slice(&width.to_le_bytes());
            device[12..14].copy_from_slice(&0x7fffu16.to_le_bytes());
            device[16..18].copy_from_slice(&[1, 2]);
            device[0x12] = technology;
            device[0x15..0x17].fill(0xff);
            device[0x17] = 3;
            device[0x1a] = 4;
            device[0x1c..0x20].copy_from_slice(&8192u32.to_le_bytes());
            device[0x20..0x22].fill(0xff);
            device[0x54..0x58].copy_from_slice(&(speed + 200).to_le_bytes());
            device[0x58..0x5c].copy_from_slice(&speed.to_le_bytes());
            raw.extend(device);
            raw.extend(b"Slot\0Bank\0Vendor\0Part\0\0");
        }
        let length = (raw.len() - 8) as u32;
        raw[4..8].copy_from_slice(&length.to_le_bytes());
        raw
    }

    #[test]
    fn parses_ddr5_modules_and_lpddr5_subchannels() {
        for (kind, devices, width, speed, name) in
            [(34, 2, 64, 5600, "DDR5"), (35, 4, 32, 6400, "LPDDR5")]
        {
            let raw = fixture(kind, devices, width, speed);
            let result = parse_smbios_memory(&raw);
            assert_eq!(result.technology, name);
            assert_eq!(result.aggregate_bus_width_bits, Some(128));
            assert_eq!(result.configured_speed_mts, Some(speed));
            assert_eq!(result.installed_ram_mb, devices as u64 * 8192);
            assert_eq!(result.modules[0].rated_speed_mts, Some(speed + 200));
            assert_eq!(result.modules[0].part_number, "Part");
            assert!(
                parse_smbios_memory(&raw[..raw.len() - 1])
                    .modules
                    .is_empty()
            );
        }
    }

    #[test]
    fn benchmark_reports_bounded_buffer_and_timing() {
        let result = run_memory_bandwidth_benchmark().unwrap();
        assert_eq!(result.buffer_size_mb, 64);
        assert!(result.duration_ms >= 240);
        assert!(result.read_gbps.is_finite() && result.read_gbps > 0.);
        assert!(result.copy_gbps.is_finite() && result.copy_gbps > 0.);
    }
}
