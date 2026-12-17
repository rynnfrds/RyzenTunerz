use crate::backend::HardwareBackend;
use ryzentunerz_common::{AdlxGpuState, BackendKind, TelemetrySnapshot, TelemetrySource};
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(windows)]
mod windows;

#[derive(Default)]
pub struct TelemetryCollector {
    #[cfg(windows)]
    previous: Option<CpuTimes>,
    #[cfg(windows)]
    gpu: std::sync::OnceLock<Option<windows::GpuCounter>>,
    #[cfg(windows)]
    cpu_clock: std::sync::OnceLock<Option<windows::CpuClockCounter>>,
    #[cfg(windows)]
    cpu_util: std::sync::OnceLock<Option<windows::CpuUtilCounter>>,
}

pub(crate) fn compute_clock_stats<'a>(
    samples: impl IntoIterator<Item = (&'a str, f64)>,
    base_mhz: f32,
) -> Option<(f32, f32)> {
    if !base_mhz.is_finite() || base_mhz <= 0.0 {
        return None;
    }
    let mut sum = 0.0_f64;
    let mut peak = 0.0_f64;
    let mut count = 0_usize;
    let mut total_fallback = None;
    for (name, pct) in samples {
        if !pct.is_finite() || !(0.5..=500.0).contains(&pct) {
            continue;
        }
        if name.to_ascii_lowercase().contains("_total") {
            total_fallback = Some(pct);
            continue;
        }
        sum += pct;
        peak = peak.max(pct);
        count += 1;
    }
    if count > 0 {
        let avg_pct = sum / count as f64;
        Some((
            (f64::from(base_mhz) * avg_pct / 100.0) as f32,
            (f64::from(base_mhz) * peak / 100.0) as f32,
        ))
    } else {
        total_fallback.map(|pct| {
            let mhz = (f64::from(base_mhz) * pct / 100.0) as f32;
            (mhz, mhz)
        })
    }
}

#[derive(Clone, Copy)]
struct CpuTimes {
    idle: u64,
    kernel: u64,
    user: u64,
}

impl CpuTimes {
    fn utilization(self, previous: Self) -> Option<f32> {
        // Windows includes idle time in the kernel counter.
        let elapsed = self
            .kernel
            .checked_sub(previous.kernel)?
            .checked_add(self.user.checked_sub(previous.user)?)?;
        let busy = elapsed.checked_sub(self.idle.checked_sub(previous.idle)?)?;
        (elapsed != 0).then(|| 100. * busy as f32 / elapsed as f32)
    }
}

impl TelemetryCollector {
    pub fn new() -> Self {
        Self::default()
    }

    fn enrich_adlx(snapshot: &mut TelemetrySnapshot, gpu: &AdlxGpuState) {
        use ryzentunerz_common::GpuTelemetrySource::{Adlx, AdlxAndPmTable, PmTable};
        let used_pm = snapshot.gpu_telemetry_source == PmTable;
        let mut used_adlx = false;
        let mut enrich = |field: &mut Option<f32>, value: Option<f32>| {
            if field.is_none() && value.is_some() {
                *field = value;
                used_adlx = true;
            }
        };
        if gpu.is_apu {
            // Missing PM-table fields can be reported as zero by some firmware.
            if snapshot.igpu_clk_mhz == Some(0.) && gpu.clock_mhz.is_some() {
                snapshot.igpu_clk_mhz = None;
            }
            if snapshot.igpu_temp_c == Some(0.) && gpu.temp_c.is_some() {
                snapshot.igpu_temp_c = None;
            }
            let kept_pm =
                used_pm && (snapshot.igpu_clk_mhz.is_some() || snapshot.igpu_temp_c.is_some());
            enrich(&mut snapshot.igpu_clk_mhz, gpu.clock_mhz);
            enrich(&mut snapshot.igpu_temp_c, gpu.temp_c);
            enrich(&mut snapshot.igpu_util_percent, gpu.usage_percent);
            enrich(&mut snapshot.igpu_power_w, gpu.power_w);
            enrich(&mut snapshot.igpu_vram_used_mb, gpu.vram_used_mb);
            if used_adlx {
                snapshot.gpu_telemetry_source = if kept_pm { AdlxAndPmTable } else { Adlx };
            }
        } else {
            enrich(&mut snapshot.dgpu_temp_c, gpu.temp_c);
            enrich(&mut snapshot.dgpu_util_percent, gpu.usage_percent);
            if used_adlx {
                snapshot.gpu_telemetry_source = if used_pm { AdlxAndPmTable } else { Adlx };
            }
        }
    }

    /// No timer or worker thread. A failed refresh discards the previous PM sample.
    pub fn sample(&mut self, backend: &mut dyn HardwareBackend) -> TelemetrySnapshot {
        self.sample_with_adlx(backend, None)
    }

    pub(crate) fn sample_with_adlx(
        &mut self,
        backend: &mut dyn HardwareBackend,
        adlx_gpu: Option<&AdlxGpuState>,
    ) -> TelemetrySnapshot {
        let mock = backend.kind() == BackendKind::Mock;
        let mut snapshot = if backend.refresh_table().is_ok() {
            backend
                .read_pm_telemetry()
                .map(|readout| {
                    let mut t = readout.telemetry;
                    t.source = if mock {
                        TelemetrySource::Mock
                    } else {
                        TelemetrySource::PmTableAndWin32
                    };
                    t
                })
                .unwrap_or_default()
        } else {
            TelemetrySnapshot::default()
        };
        if let Some(gpu) = adlx_gpu {
            Self::enrich_adlx(&mut snapshot, gpu);
        }
        #[cfg(windows)]
        if !mock {
            let need_clocks =
                snapshot.core_avg_clk_mhz.is_none() || snapshot.core_max_clk_mhz.is_none();
            if need_clocks {
                self.cpu_clock.get_or_init(windows::CpuClockCounter::new);
            }
            if self.previous.is_none()
                && let Some(seed) = windows::cpu_times()
            {
                self.previous = Some(seed);
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
            if let Some(now) = windows::cpu_times() {
                snapshot.cpu_util_percent = self
                    .previous
                    .replace(now)
                    .and_then(|prev| now.utilization(prev))
                    .unwrap_or(0.);
            }
            if let Some((online, percent)) = windows::power() {
                snapshot.ac_online = online;
                snapshot.battery_percent = percent;
            }
            if need_clocks
                && let Some((avg_mhz, peak_mhz)) = self
                    .cpu_clock
                    .get_mut()
                    .and_then(Option::as_mut)
                    .and_then(windows::CpuClockCounter::sample)
                    .or_else(|| {
                        windows::processor_power_mhz()
                            .and_then(|(_, avg, peak)| (avg > 0.0).then_some((avg, peak)))
                    })
            {
                snapshot.core_avg_clk_mhz.get_or_insert(avg_mhz);
                snapshot.core_max_clk_mhz.get_or_insert(peak_mhz);
            }
            self.cpu_util.get_or_init(windows::CpuUtilCounter::new);
            if let Some(cpu_util) = self.cpu_util.get_mut().and_then(Option::as_mut) {
                snapshot.per_core_util_percent = cpu_util.sample();
            }
            if let Some((used, available, pressure)) = windows::memory_status() {
                snapshot.memory_used_mb = Some(used);
                snapshot.memory_available_mb = Some(available);
                snapshot.memory_pressure_percent = Some(pressure);
            }
            snapshot.battery_rate_mw = crate::power::battery_rate_mw();
            if snapshot.igpu_util_percent.is_none() || snapshot.dgpu_util_percent.is_none() {
                self.gpu.get_or_init(windows::GpuCounter::new);
                if let Some(gpu) = self.gpu.get_mut().and_then(Option::as_mut) {
                    let (igpu, dgpu) = gpu.sample();
                    if snapshot.igpu_util_percent.is_none() && igpu.is_some() {
                        // Mark the utilization source and keep the PM-table metrics intact.
                        snapshot.igpu_util_percent = igpu;
                        if snapshot.gpu_telemetry_source
                            == ryzentunerz_common::GpuTelemetrySource::None
                        {
                            snapshot.gpu_telemetry_source =
                                ryzentunerz_common::GpuTelemetrySource::Pdh;
                        }
                    }
                    let uses_pdh = snapshot.dgpu_util_percent.is_none() && dgpu.is_some();
                    snapshot.dgpu_util_percent = snapshot.dgpu_util_percent.or(dgpu);
                    if uses_pdh
                        && snapshot.gpu_telemetry_source
                            == ryzentunerz_common::GpuTelemetrySource::None
                    {
                        snapshot.gpu_telemetry_source = ryzentunerz_common::GpuTelemetrySource::Pdh;
                    }
                }
            }
        }
        snapshot.timestamp_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        snapshot
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::MockHardwareBackend;

    #[test]
    fn adlx_fills_missing_apu_metrics_and_reports_sources() {
        use ryzentunerz_common::GpuTelemetrySource;
        let gpu = AdlxGpuState {
            is_apu: true,
            clock_mhz: Some(1900.),
            temp_c: Some(71.),
            usage_percent: Some(95.),
            power_w: Some(35.),
            vram_used_mb: Some(1024.),
            ..Default::default()
        };
        let mut sample = TelemetrySnapshot {
            gpu_telemetry_source: GpuTelemetrySource::PmTable,
            igpu_clk_mhz: Some(0.),
            igpu_temp_c: Some(67.),
            ..Default::default()
        };
        TelemetryCollector::enrich_adlx(&mut sample, &gpu);
        assert_eq!(sample.igpu_clk_mhz, Some(1900.));
        assert_eq!(sample.igpu_temp_c, Some(67.));
        assert_eq!(sample.igpu_util_percent, Some(95.));
        assert_eq!(sample.igpu_power_w, Some(35.));
        assert_eq!(sample.igpu_vram_used_mb, Some(1024.));
        assert_eq!(
            sample.gpu_telemetry_source,
            GpuTelemetrySource::AdlxAndPmTable
        );

        let mut sample = TelemetrySnapshot::default();
        TelemetryCollector::enrich_adlx(&mut sample, &gpu);
        assert_eq!(sample.igpu_temp_c, Some(71.));
        assert_eq!(sample.gpu_telemetry_source, GpuTelemetrySource::Adlx);
    }

    #[test]
    fn ignores_empty_or_reset_cpu_counters() {
        let a = CpuTimes {
            idle: 40,
            kernel: 50,
            user: 20,
        };
        let b = CpuTimes {
            idle: 65,
            kernel: 100,
            user: 70,
        };
        assert_eq!(b.utilization(a), Some(75.));
        assert_eq!(b.utilization(b), None);
        assert_eq!(a.utilization(b), None);
    }

    #[test]
    fn samples_mock_on_demand_without_host_counters() {
        let mut b = MockHardwareBackend::new();
        let mut c = TelemetryCollector::new();
        let first = c.sample(&mut b);
        b.set_simulated_load(95., 80., 78.);
        let second = c.sample(&mut b);
        assert_eq!(second.source, TelemetrySource::Mock);
        assert_eq!(second.cpu_util_percent, 95.);
        assert_eq!(second.dgpu_util_percent, Some(80.));
        assert_eq!(second.dgpu_temp_c, Some(78.));
        assert_eq!(second.stapm_limit_w, Some(45.));
        assert!(second.tctl_temp_c > first.tctl_temp_c);
        assert!(second.timestamp_unix_ms > 0 && second.ac_online);
        assert_eq!(second.battery_percent, Some(90));
        #[cfg(windows)]
        assert!(c.gpu.get().is_none() && c.previous.is_none() && c.cpu_clock.get().is_none());
        assert!(b.applied_commands().is_empty());
    }

    #[test]
    fn computes_cpu_clock_avg_and_peak_from_pdh_percentages() {
        let samples = [
            ("0,0", 80.0),
            ("0,1", 120.0),
            ("0,_Total", 100.0),
            ("_Total", 100.0),
            ("0,2", -5.0),
        ];
        let (avg, peak) = compute_clock_stats(samples, 3300.0).unwrap();
        assert!((avg - 3300.0).abs() < 0.5);
        assert!((peak - 3960.0).abs() < 0.5);

        let only_total = [("_Total", 60.0), ("0,0", 0.0)];
        let (avg_t, peak_t) = compute_clock_stats(only_total, 3000.0).unwrap();
        assert!((avg_t - 1800.0).abs() < 0.5);
        assert!((peak_t - 1800.0).abs() < 0.5);
    }

    #[cfg(windows)]
    #[test]
    fn reads_host_processor_power_base_clock() {
        let (base, avg, peak) = windows::processor_power_mhz().unwrap();
        assert!(base > 500.0 && base < 10_000.0);
        assert!(avg >= 0.0 && peak >= avg);
    }
}
