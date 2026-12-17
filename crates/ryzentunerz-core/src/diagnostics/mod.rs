use ryzentunerz_common::{
    BottleneckDiagnostic, BottleneckKind, DiagnosticConfidence, DiagnosticsSummary, HardwareInfo,
    MemoryDiagnostics, OsdMetrics, TelemetrySnapshot, TuningParams,
};
use std::collections::VecDeque;

#[cfg(windows)]
pub(crate) use foreground::ForegroundCpuSampler;
#[cfg(windows)]
mod foreground;

const WINDOW: usize = 16;
const MIN_SAMPLES: usize = 4;

pub(crate) fn percent(value: f32) -> Option<f32> {
    (0.0..=100.).contains(&value).then_some(value)
}

pub(crate) fn positive(value: f32) -> bool {
    value.is_finite() && value > 0.
}

fn ratio(value: Option<f32>, limit: Option<f32>) -> Option<f32> {
    let value = value.filter(|v| v.is_finite() && *v >= 0.)?;
    let limit = limit.filter(|v| positive(*v))?;
    let result = 100. * (value / limit);
    result.is_finite().then_some(result)
}

pub(crate) fn gpu_busy(t: &TelemetrySnapshot, frame_ms: Option<f32>) -> Option<f32> {
    ratio(t.gpu_busy_ms, frame_ms).map(|value| value.min(100.))
}

pub(crate) fn cpu_levels(t: &TelemetrySnapshot) -> (Option<f32>, Option<f32>) {
    let mut cores = t.per_core_util_percent.iter().copied().filter_map(percent);
    let Some(first) = cores.next() else {
        return (None, None);
    };
    let (max, sum, count) = cores.fold((first, first, 1), |(max, sum, count), value| {
        (max.max(value), sum + value, count + 1)
    });
    (Some(max), Some(sum / count as f32))
}

pub(crate) fn power_limit(t: &TelemetrySnapshot) -> Option<f32> {
    [
        ratio(t.stapm_value_w, t.stapm_limit_w),
        ratio(t.fast_value_w, t.fast_limit_w),
        ratio(t.slow_value_w, t.slow_limit_w),
    ]
    .into_iter()
    .flatten()
    .reduce(f32::max)
}

pub(crate) fn current_limit(t: &TelemetrySnapshot) -> Option<f32> {
    [
        ratio(t.tdc_vdd_a, t.tdc_vdd_limit_a),
        ratio(t.edc_vdd_a, t.edc_vdd_limit_a),
        ratio(t.tdc_soc_a, t.tdc_soc_limit_a),
        ratio(t.edc_soc_a, t.edc_soc_limit_a),
    ]
    .into_iter()
    .flatten()
    .reduce(f32::max)
}

pub(crate) fn near_thermal_limit(
    t: &TelemetrySnapshot,
    limits: &TuningParams,
    default_tctl: f32,
) -> bool {
    let near = |temp: Option<f32>, limit: f32| {
        temp.is_some_and(|temp| (0. ..=125.).contains(&temp) && temp >= limit - 2.)
    };
    near(
        t.tctl_temp_c,
        limits
            .tctl_temp_c
            .map_or(default_tctl, |limit| limit as f32),
    ) || limits
        .apu_skin_temp_c
        .is_some_and(|limit| near(t.apu_skin_temp_c, limit as f32))
        || limits
            .dgpu_skin_temp_c
            .is_some_and(|limit| near(t.dgpu_skin_temp_c, limit as f32))
}

struct Sample {
    telemetry: TelemetrySnapshot,
    frame_ms: Option<f32>,
    fps: Option<f32>,
    low_fps: Option<f32>,
    foreground_cpu_percent: Option<f32>,
    near_thermal: bool,
}

#[derive(Default)]
pub struct DiagnosticsEngine {
    samples: VecDeque<Sample>,
    foreground_pid: Option<u32>,
}

impl DiagnosticsEngine {
    pub fn observe(
        &mut self,
        telemetry: &TelemetrySnapshot,
        hw: &HardwareInfo,
        memory: &MemoryDiagnostics,
        osd: &OsdMetrics,
        limits: &TuningParams,
        foreground_cpu_percent: Option<f32>,
    ) -> DiagnosticsSummary {
        let stale = self.samples.back().is_some_and(|last| {
            telemetry.timestamp_unix_ms < last.telemetry.timestamp_unix_ms
                || telemetry
                    .timestamp_unix_ms
                    .saturating_sub(last.telemetry.timestamp_unix_ms)
                    > 120_000
        });
        if stale || self.foreground_pid != osd.foreground_pid {
            self.samples.clear();
            self.foreground_pid = osd.foreground_pid;
        }
        if self.samples.len() == WINDOW {
            self.samples.pop_front();
        }
        self.samples.push_back(Sample {
            telemetry: telemetry.clone(),
            frame_ms: telemetry
                .frametime_ms
                .or(osd.frametime_ms)
                .filter(|v| positive(*v))
                .or_else(|| {
                    telemetry
                        .fps
                        .or(osd.fps)
                        .filter(|v| positive(*v))
                        .map(|fps| 1000. / fps)
                }),
            fps: telemetry.fps.or(osd.fps).filter(|value| positive(*value)),
            low_fps: telemetry
                .low_1pct_fps
                .or(osd.low_1pct_fps)
                .filter(|value| positive(*value)),
            foreground_cpu_percent: foreground_cpu_percent.and_then(percent),
            near_thermal: near_thermal_limit(telemetry, limits, 95.),
        });
        self.summarize(hw, memory)
    }

    fn summarize(&self, hw: &HardwareInfo, memory: &MemoryDiagnostics) -> DiagnosticsSummary {
        use BottleneckKind::*;
        let last = self
            .samples
            .back()
            .expect("observe always inserts a sample");
        let now = last.telemetry.timestamp_unix_ms;
        let count = self.samples.len();
        let elapsed =
            now.saturating_sub(self.samples[0].telemetry.timestamp_unix_ms) as f32 / 1000.;
        let mut findings = Vec::new();
        let add = |findings: &mut Vec<BottleneckDiagnostic>,
                   kind,
                   score,
                   summary: &str,
                   evidence: Vec<String>,
                   action: &str| {
            findings.push(BottleneckDiagnostic {
                kind,
                confidence: if score >= 0.8 {
                    DiagnosticConfidence::High
                } else if score >= 0.55 {
                    DiagnosticConfidence::Medium
                } else {
                    DiagnosticConfidence::Low
                },
                confidence_score: score,
                summary: summary.into(),
                supporting_measurements: evidence,
                observation_period_s: elapsed,
                suggested_action: action.into(),
                auto_applicable: false,
            });
        };
        let peak_clock = self
            .samples
            .iter()
            .filter_map(|s| s.telemetry.core_avg_clk_mhz)
            .filter(|&clock| positive(clock))
            .reduce(f32::max);
        let mut valid = 0;
        let mut hits = [0; 7];
        let mut measured = [0f32; 10];
        let mut frames = Vec::new();
        let mut low_ratio = 1f32;
        let mut frame_low_hits = 0;
        let integrated = hw.gpus.iter().any(|gpu| !gpu.is_discrete);
        for sample in &self.samples {
            let t = &sample.telemetry;
            let (core, all) = cpu_levels(t);
            let igpu = t.igpu_util_percent.and_then(percent);
            let dgpu = t.dgpu_util_percent.and_then(percent);
            let gpu = [igpu, dgpu, gpu_busy(t, sample.frame_ms)]
                .into_iter()
                .flatten()
                .reduce(f32::max);
            let power = power_limit(t);
            let current = current_limit(t);
            let avg_clock = t.core_avg_clk_mhz.filter(|&clock| positive(clock));
            let max_clock = t.core_max_clk_mhz.filter(|&clock| positive(clock));
            let clock_drop = avg_clock
                .zip(peak_clock)
                .is_some_and(|(clock, peak)| clock < 0.8 * peak)
                || avg_clock
                    .zip(max_clock)
                    .is_some_and(|(avg, max)| all.unwrap_or(0.) >= 60. && avg < 0.65 * max);
            let system_cpu = percent(t.cpu_util_percent);
            let loaded = core.unwrap_or(0.) >= 65.
                || all.or(system_cpu).unwrap_or(0.) >= 50.
                || gpu.unwrap_or(0.) >= 75.;
            let power_capped = loaded && power.unwrap_or(0.) >= 95.;
            let current_capped = loaded && current.unwrap_or(0.) >= 95.;
            let thermal =
                loaded && sample.near_thermal && (clock_drop || power_capped || current_capped);
            let complete_gpu = (!hw.has_dgpu || dgpu.is_some())
                && (!integrated || igpu.is_some())
                && gpu.is_some();
            let complete_cpu = core.is_some() && all.is_some() && avg_clock.or(max_clock).is_some();
            valid += usize::from(complete_cpu && complete_gpu);
            let memory_pressure = t.memory_pressure_percent.and_then(percent).or_else(|| {
                (memory.usable_ram_mb > 0)
                    .then_some(memory.memory_pressure_percent)
                    .and_then(percent)
            });
            let memory_limited = memory_pressure.unwrap_or(0.) >= 85.
                || (igpu.unwrap_or(0.) >= 85.
                    && memory
                        .aggregate_bus_width_bits
                        .is_some_and(|width| width <= 64));
            let cpu_limited = complete_cpu
                && complete_gpu
                && !sample.near_thermal
                && !power_capped
                && !current_capped
                && (core.unwrap_or(0.) >= 85. || all.unwrap_or(0.) >= 75.)
                && gpu.unwrap_or(100.) < 75.;
            let gpu_limited = complete_cpu
                && (gpu.unwrap_or(0.) >= 90.
                    || gpu_busy(t, sample.frame_ms).is_some_and(|busy| busy >= 85.))
                && core.unwrap_or(100.) < 85.
                && all.unwrap_or(100.) < 75.
                && !sample.near_thermal;
            let background = sample
                .foreground_cpu_percent
                .is_some_and(|foreground| foreground <= 10.)
                && sample.frame_ms.is_none()
                && complete_gpu
                && gpu.unwrap_or(100.) < 20.
                && system_cpu.unwrap_or(0.) >= 65.;
            for (hit, found) in hits.iter_mut().zip([
                thermal,
                power_capped,
                current_capped,
                memory_limited,
                cpu_limited,
                gpu_limited,
                background,
            ]) {
                *hit += usize::from(found);
            }
            for (max, value) in measured.iter_mut().zip([
                core,
                all,
                gpu,
                power,
                current,
                memory_pressure,
                avg_clock,
                t.tctl_temp_c,
                system_cpu,
                sample.foreground_cpu_percent,
            ]) {
                *max = max.max(value.unwrap_or(0.));
            }
            frames.extend(sample.frame_ms);
            if let Some((fps, low)) = sample.fps.zip(sample.low_fps) {
                let ratio = low / fps;
                low_ratio = low_ratio.min(ratio);
                frame_low_hits += usize::from(ratio < 0.65);
            }
        }
        if count >= MIN_SAMPLES {
            let recurring = |index: usize| hits[index] * 3 >= count * 2;
            let score = |index: usize| (hits[index] as f32 / count as f32 * 0.9).min(0.9);
            let [
                core,
                all,
                gpu,
                power,
                current,
                pressure,
                clock,
                temp,
                system,
                foreground,
            ] = measured;
            if recurring(0) {
                add(
                    &mut findings,
                    ThermalThrottling,
                    score(0),
                    "Temperature near a limit with throttling indicators",
                    vec![
                        format!("Peak CPU temperature {temp:.1} °C"),
                        format!("Peak average effective clock {clock:.0} MHz"),
                    ],
                    "Inspect cooling and compare clocks under a sustained workload.",
                );
            }
            if recurring(1) {
                add(
                    &mut findings,
                    PowerLimit,
                    score(1),
                    "Package power meets a sustained or burst limit",
                    vec![format!("Peak STAPM/PPT utilization {power:.0}%")],
                    "Compare OEM power profiles under the same workload.",
                );
            }
            if recurring(2) {
                add(
                    &mut findings,
                    CurrentLimit,
                    score(2),
                    "CPU or SoC current meets a firmware limit",
                    vec![format!("Peak TDC/EDC utilization {current:.0}%")],
                    "Compare behavior with the OEM profile.",
                );
            }
            if recurring(3) {
                add(
                    &mut findings,
                    MemoryBandwidth,
                    score(3).min(0.75),
                    "Memory capacity or bandwidth pressure",
                    vec![
                        format!("Peak physical memory pressure {pressure:.0}%"),
                        format!(
                            "Firmware-reported aggregate width: {:?} bits",
                            memory.aggregate_bus_width_bits
                        ),
                    ],
                    "Check memory usage and compare integrated graphics performance with a representative workload.",
                );
            }
            if recurring(6) {
                add(
                    &mut findings,
                    BackgroundCpuActivity,
                    score(6).min(0.65),
                    "System CPU busy while the foreground workload is light",
                    vec![
                        format!("Peak system CPU load {system:.0}%"),
                        format!(
                            "Peak foreground process CPU load {foreground:.0}% of system capacity"
                        ),
                        format!("Peak GPU load {gpu:.0}%"),
                    ],
                    "Check per-process CPU usage in Task Manager.",
                );
            } else if recurring(4) {
                add(
                    &mut findings,
                    CpuBottleneck,
                    score(4),
                    "Sustained CPU core load with GPU headroom",
                    vec![
                        format!("Peak core load {core:.0}%"),
                        format!("Peak average core load {all:.0}%"),
                        format!("Peak GPU load {gpu:.0}%"),
                        format!("Peak average effective clock {clock:.0} MHz"),
                    ],
                    "Compare CPU-intensive settings or workload throughput.",
                );
            }
            if recurring(5) {
                add(
                    &mut findings,
                    GpuBottleneck,
                    score(5),
                    "GPU saturated while CPU has headroom",
                    vec![
                        format!("Peak GPU load or frame busy time {gpu:.0}%"),
                        format!("Peak core load {core:.0}%"),
                    ],
                    "Compare frametimes after reducing resolution or GPU-heavy settings.",
                );
            }
            if frames.len() >= MIN_SAMPLES {
                frames.sort_unstable_by(f32::total_cmp);
                let median = frames[frames.len() / 2];
                let peak = frames[frames.len() - 1];
                let slow = frames.iter().filter(|&&frame| frame > median * 1.3).count();
                if (peak > median * 1.5 && slow >= 2) || frame_low_hits >= 2 {
                    add(
                        &mut findings,
                        FramePacing,
                        0.8,
                        "Intermittent long frames",
                        vec![
                            format!(
                                "Median {median:.1} ms, peak {peak:.1} ms across {} samples",
                                frames.len()
                            ),
                            format!(
                                "{} samples with 1% low FPS below 65% of average (lowest {:.0}%)",
                                frame_low_hits,
                                low_ratio * 100.
                            ),
                        ],
                        "Record a benchmark and inspect frame time spikes.",
                    );
                }
            }
        }
        if findings.is_empty() {
            if count >= MIN_SAMPLES && valid * 3 >= count * 2 {
                add(
                    &mut findings,
                    Balanced,
                    0.7,
                    "No sustained bottleneck in the observation window",
                    vec![format!(
                        "{valid} samples with core, clock and GPU measurements"
                    )],
                    "",
                );
            } else {
                add(
                    &mut findings,
                    Unknown,
                    0.,
                    "Waiting for enough valid telemetry",
                    vec![format!(
                        "{valid}/{count} samples with core, clock and GPU measurements"
                    )],
                    "Collect more telemetry under the target workload.",
                );
            }
        }
        DiagnosticsSummary {
            primary: findings.first().cloned(),
            findings,
            updated_at_unix_ms: now,
            sample_count: count as u32,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(
        change: impl Fn(&mut TelemetrySnapshot, &mut OsdMetrics, usize),
        expected: BottleneckKind,
    ) {
        let mut engine = DiagnosticsEngine::default();
        let mut summary = DiagnosticsSummary::default();
        for index in 0..8 {
            let mut t = TelemetrySnapshot {
                timestamp_unix_ms: index as u64 * 1000,
                per_core_util_percent: vec![45., 35.],
                core_avg_clk_mhz: Some(3000.),
                core_max_clk_mhz: Some(4000.),
                igpu_util_percent: Some(40.),
                ..Default::default()
            };
            let mut osd = OsdMetrics::default();
            change(&mut t, &mut osd, index);
            summary = engine.observe(
                &t,
                &HardwareInfo::default(),
                &MemoryDiagnostics::default(),
                &osd,
                &TuningParams::default(),
                osd.foreground_exe.as_ref().map(|_| 4.),
            );
            if index == 0 {
                assert_eq!(
                    summary.primary.as_ref().unwrap().kind,
                    BottleneckKind::Unknown
                );
            }
        }
        assert_eq!(summary.primary.unwrap().kind, expected);
    }

    #[test]
    fn distinguishes_load_from_missing_telemetry() {
        use BottleneckKind::*;
        run(|_, _, _| {}, Balanced);
        run(
            |t, _, _| {
                t.cpu_util_percent = 98.;
                t.per_core_util_percent.clear();
            },
            Unknown,
        );
        run(|t, _, _| t.per_core_util_percent[0] = 92., CpuBottleneck);
        run(|t, _, _| t.igpu_util_percent = Some(95.), GpuBottleneck);
        run(
            |t, _, _| {
                t.frametime_ms = Some(10.);
                t.gpu_busy_ms = Some(9.5);
            },
            GpuBottleneck,
        );
        run(
            |t, _, _| t.memory_pressure_percent = Some(90.),
            MemoryBandwidth,
        );
    }

    #[test]
    fn detects_thermal_power_current_and_frame_pacing() {
        use BottleneckKind::*;
        run(
            |t, _, i| {
                t.per_core_util_percent = vec![95., 80.];
                if i > 0 {
                    t.tctl_temp_c = Some(95.);
                    t.core_avg_clk_mhz = Some(2100.);
                }
            },
            ThermalThrottling,
        );
        run(
            |t, _, _| {
                t.per_core_util_percent[0] = 92.;
                t.fast_limit_w = Some(40.);
                t.fast_value_w = Some(39.);
            },
            PowerLimit,
        );
        run(
            |t, _, _| {
                t.per_core_util_percent[0] = 92.;
                t.tdc_soc_limit_a = Some(10.);
                t.tdc_soc_a = Some(9.7);
            },
            CurrentLimit,
        );
        run(
            |t, _, i| t.frametime_ms = Some(if i % 3 == 0 { 40. } else { 16. }),
            FramePacing,
        );
        run(
            |t, osd, _| {
                t.cpu_util_percent = 80.;
                t.igpu_util_percent = Some(5.);
                osd.foreground_exe = Some("Explorer.EXE".into());
            },
            BackgroundCpuActivity,
        );
    }
}
