use super::*;

pub(super) fn adlx_dll_path(ui: &mut Ui, adlx: &AdlxStatus) {
    if adlx.initialized
        && let Some(path) = &adlx.dll_path
    {
        ui.add(
            egui::Label::new(RichText::new(format!("ADLX DLL / {path}")).monospace()).truncate(),
        )
        .on_hover_text(path);
    }
}

impl Workspace {
    pub(super) fn gpu_tuning(&mut self, ui: &mut Ui, s: &CoreStatusSnapshot) {
        let adlx = &s.adlx;
        let gpu = adlx.gpu.as_ref();
        let telemetry = s.telemetry.as_ref();
        panel(ui, "Radeon telemetry", |ui| {
            ui.weak(
                  "Telemetry below is read-only. Values use ADLX when available and fall back to other reported sensor data where present.",
              );
            ui.label(format!(
                "ADLX / {}",
                if adlx.initialized {
                    "Initialized"
                } else if adlx.available {
                    "Driver available"
                } else {
                    "Unavailable"
                }
            ));
            adlx_dll_path(ui, adlx);
            if let Some(error) = &adlx.error {
                ui.colored_label(colors(ui).warning, error);
            }
            if let Some(gpu) = gpu {
                ui.strong(&gpu.gpu_name);
                if let Some(driver) = &gpu.driver_version {
                    ui.monospace(driver);
                }
            }
            let metrics = [
                (
                    "GPU clock",
                    gpu.and_then(|g| g.clock_mhz)
                        .or(telemetry.and_then(|t| t.igpu_clk_mhz)),
                    "MHz",
                ),
                (
                    "GPU temperature",
                    gpu.and_then(|g| g.temp_c)
                        .or(telemetry.and_then(|t| t.igpu_temp_c.or(t.dgpu_temp_c))),
                    "°C",
                ),
                ("Hotspot", gpu.and_then(|g| g.hotspot_temp_c), "°C"),
                (
                    "GPU usage",
                    gpu.and_then(|g| g.usage_percent)
                        .or(telemetry.and_then(|t| t.igpu_util_percent.or(t.dgpu_util_percent))),
                    "%",
                ),
                (
                    "GPU power",
                    gpu.and_then(|g| g.power_w)
                        .or(telemetry.and_then(|t| t.igpu_power_w)),
                    "W",
                ),
                (
                    "VRAM used",
                    gpu.and_then(|g| g.vram_used_mb)
                        .or(telemetry.and_then(|t| t.igpu_vram_used_mb)),
                    "MB",
                ),
                (
                    "Fan speed",
                    gpu.and_then(|g| g.fan_rpm).map(|v| v as f32),
                    "RPM",
                ),
            ];
            for row in metrics.chunks(3) {
                metric_tile_row(
                    ui,
                    3,
                    row.iter()
                        .map(|&(name, value, unit)| (name, name, value, unit)),
                );
            }
        });
        panel(ui, "Radeon 3D settings", |ui| {
            ui.weak(
                  "These controls send setting requests through AMD ADLX. Current values are read from the active adapter; unsupported means the adapter or driver does not expose that command.",
              );
            let c = &adlx.capabilities;
            let enabled = adlx.initialized && gpu.is_some();
            if !enabled {
                ui.colored_label(
                      colors(ui).warning,
                      "3D setting commands are unavailable until ADLX is initialized for a detected adapter.",
                  );
            }
            let actual = gpu.map(|g| &g.settings_3d);
            let settings = self
                .gpu_settings
                .get_or_insert_with(Adlx3DSettings::default);
            for (label, supported, field, readback) in [
                (
                    "Anti-Lag",
                    c.anti_lag,
                    &mut settings.anti_lag,
                    actual.and_then(|a| a.anti_lag),
                ),
                (
                    "Radeon Boost",
                    c.radeon_boost,
                    &mut settings.radeon_boost,
                    actual.and_then(|a| a.radeon_boost),
                ),
                (
                    "Radeon Chill",
                    c.radeon_chill,
                    &mut settings.radeon_chill,
                    actual.and_then(|a| a.radeon_chill),
                ),
                (
                    "FRTC",
                    c.frtc,
                    &mut settings.frtc_enabled,
                    actual.and_then(|a| a.frtc_enabled),
                ),
                (
                    "Image Sharpening",
                    c.image_sharpening,
                    &mut settings.image_sharpening,
                    actual.and_then(|a| a.image_sharpening),
                ),
            ] {
                if !enabled || !supported {
                    *field = None;
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label(label);
                    ui.weak(readback.map_or("Current: Unavailable", |v| {
                        if v { "Current: On" } else { "Current: Off" }
                    }));
                    ui.add_enabled_ui(enabled && supported, |ui| {
                        ui.push_id(label, |ui| {
                            segmented_control(
                                ui,
                                field,
                                &[(None, "Keep"), (Some(false), "Off"), (Some(true), "On")],
                            );
                        })
                    })
                    .response
                    .on_disabled_hover_text(
                        "This feature is unavailable for the active adapter or driver.",
                    );
                    if !supported {
                        capability_badge(ui, false);
                    }
                });
            }
            for (label, supported, readback, field, range) in [
                (
                    "Boost minimum resolution (%)",
                    c.radeon_boost,
                    actual.and_then(|a| a.radeon_boost_min_res_pct),
                    &mut settings.radeon_boost_min_res_pct,
                    50..=100,
                ),
                (
                    "Chill minimum FPS",
                    c.radeon_chill,
                    actual.and_then(|a| a.chill_min_fps),
                    &mut settings.chill_min_fps,
                    30..=300,
                ),
                (
                    "Chill maximum FPS",
                    c.radeon_chill,
                    actual.and_then(|a| a.chill_max_fps),
                    &mut settings.chill_max_fps,
                    30..=300,
                ),
                (
                    "Frame rate target (FPS)",
                    c.frtc,
                    actual.and_then(|a| a.frtc_fps),
                    &mut settings.frtc_fps,
                    30..=300,
                ),
                (
                    "Sharpening intensity (%)",
                    c.image_sharpening,
                    actual.and_then(|a| a.sharpening_pct),
                    &mut settings.sharpening_pct,
                    0..=100,
                ),
            ] {
                if !enabled || !supported {
                    *field = None;
                    continue;
                }
                ui.horizontal_wrapped(|ui| {
                    let mut checked = field.is_some();
                    if ui.checkbox(&mut checked, label).changed() {
                        *field = checked.then(|| readback.unwrap_or(*range.start()));
                    }
                    if let Some(value) = field {
                        ui.add(egui::DragValue::new(value).range(range));
                    }
                    if let Some(value) = readback {
                        ui.weak("Current");
                        ui.monospace(value.to_string());
                    }
                });
            }
            let valid = !settings
                .chill_min_fps
                .or(actual.and_then(|a| a.chill_min_fps))
                .zip(
                    settings
                        .chill_max_fps
                        .or(actual.and_then(|a| a.chill_max_fps)),
                )
                .is_some_and(|(min, max)| min > max);
            if !valid {
                ui.colored_label(
                    colors(ui).warning,
                    "Chill minimum FPS must be at or below its maximum.",
                );
            }
            let dirty = *settings != Adlx3DSettings::default();
            let apply = ui
                .horizontal(|ui| {
                    let apply = ui
                        .add_enabled(
                            enabled && valid && dirty,
                            egui::Button::new("Apply Radeon settings"),
                        )
                        .clicked();
                    if dirty {
                        status(ui, "Settings draft", colors(ui).warning);
                    }
                    if ui
                        .add_enabled(dirty, egui::Button::new("Discard draft"))
                        .clicked()
                    {
                        *settings = Adlx3DSettings::default();
                    }
                    apply
                })
                .inner;
            if apply {
                let request = settings.clone();
                self.queue(IpcRequest::SetAdlx3DSettings { settings: request });
            }
        });
        panel(ui, "Adapter tuning support", |ui| {
            for (label, supported) in [
                ("GPU clock tuning", adlx.capabilities.gpu_tuning),
                ("VRAM tuning", adlx.capabilities.vram_tuning),
                ("Fan control", adlx.capabilities.fan_control),
            ] {
                ui.horizontal(|ui| {
                    ui.label(label);
                    capability_badge(ui, supported);
                });
            }
            if gpu.is_some_and(|g| g.is_apu) {
                ui.weak("The APU driver determines which clock and fan controls it exposes. Integrated graphics uses shared system memory.");
            }
            for note in &adlx.unsupported_notes {
                ui.weak(note);
            }
        });
    }
}
