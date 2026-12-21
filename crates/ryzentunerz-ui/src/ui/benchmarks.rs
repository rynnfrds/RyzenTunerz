use super::*;

pub(super) fn native_etw_note(ui: &mut Ui, s: &CoreStatusSnapshot) {
    if !s.is_mock && !s.security.is_elevated && !s.capabilities.presentmon_available {
        ui.weak("Native ETW may require Administrator privileges. You can configure PresentMon in Settings.");
    }
}

pub(super) fn frametime_ceiling(samples: &[f32]) -> f32 {
    let peak = samples
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .fold(0.0, f32::max);
    (peak * 1.15).clamp(25.0, 250.0).ceil().max(peak)
}

fn capture_label(record: &BenchmarkRecord) -> &str {
    let label = record.metadata.notes.trim();
    if label.is_empty() {
        &record.label
    } else {
        label
    }
}

impl Workspace {
    pub(super) fn benchmarks(&mut self, ui: &mut Ui, s: &CoreStatusSnapshot) {
        let active = s.benchmark.phase == BenchmarkPhase::Running;
        let available = s.is_mock
            || s.capabilities.etw_capture_available
            || s.capabilities.presentmon_available;
        let mut draft = self.benchmark.take().unwrap_or_else(|| BenchmarkConfig {
            duration_s: 30,
            prefer_presentmon: s.capabilities.presentmon_available,
            ..Default::default()
        });
        panel(ui, "Frame capture", |ui| {
            ui.weak(
                "Choose a running app or executable, then start a capture. This records frame timing and does not change tuning settings.",
            );
            self.target_picker(ui, &mut draft.target_exe, &mut draft.target_pid);
            interval_picker(
                ui,
                "Duration",
                &mut draft.duration_s,
                &[10, 15, 30, 60],
                "s",
            );
            if s.is_mock {
                ui.weak("Capture backend / Mock");
            } else {
                ui.label(format!(
                    "PresentMon / {}     Native ETW / {}",
                    yes(s.capabilities.presentmon_available),
                    yes(s.capabilities.etw_capture_available)
                ));
                ui.add_enabled(
                    s.capabilities.presentmon_available,
                    egui::Checkbox::new(&mut draft.prefer_presentmon, "Prefer PresentMon"),
                );
            }
            ui.add(
                egui::TextEdit::singleline(&mut draft.notes)
                    .hint_text("Optional label")
                    .desired_width(180.0)
                    .char_limit(64),
            );
            native_etw_note(ui, s);
            let target = draft.target_pid.is_some() || !draft.target_exe.trim().is_empty();
            if !target {
                ui.colored_label(
                    colors(ui).warning,
                    "Blocked: choose a target executable or select a running app before starting.",
                );
            }
            if !available {
                ui.colored_label(
                    colors(ui).warning,
                    "Blocked: no frame capture backend is available. Configure PresentMon in Settings or check elevated access for native ETW capture.",
                );
            }
            if active {
                ui.colored_label(
                    colors(ui).warning,
                    "A capture is already running. Cancel it before starting another.",
                );
            }
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        available && target && !active,
                        egui::Button::new("Start capture"),
                    )
                    .clicked()
                {
                    self.queue(IpcRequest::StartBenchmark {
                        config: draft.clone(),
                    });
                }
                if ui
                    .add_enabled(active, egui::Button::new("Cancel"))
                    .clicked()
                {
                    self.queue(IpcRequest::CancelBenchmark);
                }
            });
        });
        self.benchmark = Some(draft);
        panel(ui, "Capture progress", |ui| {
            let state = &s.benchmark;
            ui.label(progress_label(state.phase, &state.status_message));
            if let Some(config) = &state.config {
                let fraction = state.elapsed_s / config.duration_s.max(1) as f32;
                ui.add(egui::ProgressBar::new(fraction.clamp(0.0, 1.0)).show_percentage());
                ui.monospace(format!(
                    "{:.1} s / {} frames / {}",
                    state.elapsed_s,
                    state.frames_captured,
                    numeric(state.live_fps.map(f64::from), "FPS")
                ));
            }
            if let Some(error) = &state.error {
                ui.colored_label(colors(ui).error, error);
            }
        });
        panel(ui, "Baseline and candidate", |ui| {
            let baseline = s.benchmark_history.iter().find(|r| r.is_baseline);
            let Some(candidate) = s
                .benchmark_history
                .iter()
                .find(|r| r.id == self.benchmark_selection)
                .or_else(|| s.benchmark_history.iter().find(|r| !r.is_baseline))
                .or(baseline)
            else {
                ui.weak("No benchmark captures yet.");
                return;
            };
            egui::ComboBox::from_id_salt("benchmark_record")
                .selected_text(capture_label(candidate))
                .show_ui(ui, |ui| {
                    for record in &s.benchmark_history {
                        ui.selectable_value(
                            &mut self.benchmark_selection,
                            record.id.clone(),
                            capture_label(record),
                        );
                    }
                });
            ui.label(format!(
                "{} / {:?} / {}",
                candidate.metadata.target_exe,
                candidate.metadata.capture_backend,
                if candidate.metadata.ac_online {
                    "AC"
                } else {
                    "DC"
                }
            ));
            if let Some(baseline) = baseline {
                ui.label(format!("Baseline / {}", capture_label(baseline)));
                let target_differs = !baseline
                    .metadata
                    .target_exe
                    .eq_ignore_ascii_case(&candidate.metadata.target_exe);
                let power_source_differs =
                    baseline.metadata.ac_online != candidate.metadata.ac_online;
                let backend_differs =
                    baseline.metadata.capture_backend != candidate.metadata.capture_backend;
                if target_differs || power_source_differs || backend_differs {
                    ui.colored_label(
                        colors(ui).warning,
                        "The executable, capture backend, or power source differs. Treat this comparison with care.",
                    );
                }
            }
            comparison(
                ui,
                baseline.map(|b| &b.metrics),
                Some(&candidate.metrics),
                baseline.is_some_and(|b| b.id == candidate.id),
            );
            ui.weak(&candidate.metrics.stutter_definition);
            let samples = &candidate.metrics.frametime_samples_ms;
            charts::line_chart(
                ui,
                samples
                    .iter()
                    .enumerate()
                    .map(|(i, &v)| (i as u64, Some(v))),
                (0, samples.len().saturating_sub(1) as u64),
                "ms",
                100.0,
                false,
                Some(0.0..=frametime_ceiling(samples)),
            );
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(!candidate.is_baseline, egui::Button::new("Set Baseline"))
                    .clicked()
                {
                    self.queue(IpcRequest::SetBenchmarkBaseline {
                        id: candidate.id.clone(),
                    });
                }
                if ui.button("Delete").clicked() {
                    self.confirmation = Some((
                        "Delete benchmark",
                        "Remove this captured result from benchmark history?",
                        IpcRequest::DeleteBenchmark {
                            id: candidate.id.clone(),
                        },
                    ));
                }
                if ui.button("Export JSON").clicked()
                    && let Some(path) = self.file(Dialog::ExportBenchmark)
                {
                    self.notice = Some(
                        match serde_json::to_vec_pretty(candidate)
                            .map_err(|e| e.to_string())
                            .and_then(|data| std::fs::write(path, data).map_err(|e| e.to_string()))
                        {
                            Ok(()) => (false, "Benchmark exported".into()),
                            Err(error) => (true, error),
                        },
                    );
                }
            });
        });
    }
}

pub(super) fn comparison(
    ui: &mut Ui,
    baseline: Option<&BenchmarkMetrics>,
    candidate: Option<&BenchmarkMetrics>,
    same_record: bool,
) {
    type Row = (
        &'static str,
        &'static str,
        fn(&BenchmarkMetrics) -> Option<f32>,
    );
    let rows: &[Row] = &[
        ("Average FPS", "FPS", |m| Some(m.avg_fps)),
        ("1% low", "FPS", |m| Some(m.low_1pct_fps)),
        ("0.1% low", "FPS", |m| m.low_0_1pct_fps),
        ("Frametime p50", "ms", |m| Some(m.frametime_p50_ms)),
        ("Frametime p95", "ms", |m| Some(m.frametime_p95_ms)),
        ("Frametime p99", "ms", |m| Some(m.frametime_p99_ms)),
        ("Stutters", "", |m| Some(m.stutter_count as f32)),
        ("Average package power", "W", |m| m.avg_power_w),
        ("Peak package power", "W", |m| m.peak_power_w),
        ("Average CPU temperature", "°C", |m| m.avg_cpu_temp_c),
        ("Peak CPU temperature", "°C", |m| m.peak_cpu_temp_c),
        ("Average GPU temperature", "°C", |m| m.avg_gpu_temp_c),
        ("Peak GPU temperature", "°C", |m| m.peak_gpu_temp_c),
        ("Efficiency", "FPS/W", |m| m.fps_per_watt),
        ("GPU busy", "ms", |m| m.avg_gpu_busy_ms),
    ];
    compact_table(
        ui,
        "benchmark_comparison",
        &["Measurement", "Baseline", "Candidate", "Change"],
        |ui| {
            for &(label, unit, read) in rows {
                let a = baseline.and_then(read).map(f64::from);
                let b = candidate.and_then(read).map(f64::from);
                let delta = a
                    .zip(b)
                    .filter(|(a, _)| *a != 0.0)
                    .map(|(a, b)| 100.0 * (b - a) / a);
                ui.label(label);
                ui.monospace(numeric(a, unit));
                ui.monospace(numeric(b, unit));
                ui.monospace(if same_record {
                    "Baseline".into()
                } else {
                    delta.map_or_else(|| "Unavailable".into(), |v| format!("{v:+.1}%"))
                });
                ui.end_row();
            }
        },
    );
}
