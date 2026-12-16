use crate::backend::HardwareBackend;
use ryzentunerz_common::{BackendKind, TelemetrySnapshot, TelemetrySource};
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(windows)]
mod windows;

#[derive(Default)]
pub struct TelemetryCollector {
    #[cfg(windows)]
    previous: Option<CpuTimes>,
    #[cfg(windows)]
    gpu: std::sync::OnceLock<Option<windows::GpuCounter>>,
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

    /// No timer or worker thread. A failed refresh discards the previous PM sample.
    pub fn sample(&mut self, backend: &mut dyn HardwareBackend) -> TelemetrySnapshot {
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
        #[cfg(windows)]
        if !mock {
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
            if snapshot.dgpu_util_percent.is_none() {
                self.gpu.get_or_init(windows::GpuCounter::new);
                snapshot.dgpu_util_percent = self
                    .gpu
                    .get_mut()
                    .and_then(Option::as_mut)
                    .and_then(windows::GpuCounter::sample);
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
        assert!(c.gpu.get().is_none() && c.previous.is_none());
        assert!(b.applied_commands().is_empty());
    }
}
