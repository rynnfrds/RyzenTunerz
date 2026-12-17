use super::*;
use crate::mock::MockUiBackend;

fn demo() -> Box<CoreStatusSnapshot> {
    let mut mock = MockUiBackend::default();
    let _ = mock.handle(IpcRequest::SetTelemetrySubscription { active: true });
    let IpcResponse::Status(snapshot) = mock.handle(IpcRequest::GetStatus {
        include_telemetry: true,
    }) else {
        panic!()
    };
    snapshot
}

fn frame(
    ctx: &egui::Context,
    screen: &mut Workspace,
    s: &CoreStatusSnapshot,
    key: Option<egui::Key>,
) -> egui::FullOutput {
    let mut input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(920.0, 600.0),
        )),
        ..Default::default()
    };
    if let Some(key) = key {
        input.events.push(egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
    }
    let mut frame = ctx.run_ui(input, |ui| {
        ui.add_enabled_ui(true, |ui| screen.content(ui, s));
    });
    frame.textures_delta.clear();
    frame
}

#[test]
fn all_pages_render_headlessly_in_both_themes_and_power_only() {
    let ctx = egui::Context::default();
    install_fonts(&ctx);
    let mut overflows = vec![];
    for theme in [ThemeMode::Dark, ThemeMode::Light] {
        apply_theme(&ctx, theme);
        let mut snapshot = demo();
        let mut screen = Workspace {
            selected: "balanced".into(),
            ..Default::default()
        };
        for state in 0..3 {
            screen.history.clear();
            if let Some(sample) = &snapshot.telemetry {
                for seconds in (0..10).rev() {
                    let mut sample = sample.clone();
                    sample.timestamp_unix_ms =
                        sample.timestamp_unix_ms.saturating_sub(seconds * 1000);
                    monitoring::record(&mut screen.history, &sample);
                }
            }
            for (page, name) in PAGES {
                screen.page = page;
                for pass in 0..3 {
                    let output = frame(&ctx, &mut screen, &snapshot, None);
                    assert!(!output.shapes.is_empty(), "{name}");
                    assert!(screen.request.is_none(), "rendering {name} sent a command");
                    if pass == 2 {
                        for shape in output.shapes {
                            if let egui::Shape::Text(t) = shape.shape
                                && t.pos.x + t.galley.size().x > 920.0
                            {
                                overflows.push(format!(
                                    "{name} at {}: {}",
                                    t.pos.x,
                                    t.galley.text()
                                ));
                            }
                        }
                    }
                }
            }
            snapshot.is_mock = false;
            snapshot.backend.kind = BackendKind::PowerOnly;
            snapshot.capabilities = Capabilities::default();
            snapshot.power.windows_capabilities = WindowsPowerCapabilities::default();
            snapshot.adlx = AdlxStatus::default();
            if state == 1 {
                snapshot.backend.available = false;
                snapshot.telemetry = None;
            }
            snapshot.config.app_rules.push(AppRule {
                name: "Test".into(),
                exe_pattern: "sample.exe".into(),
                ..Default::default()
            });
            screen.rule = Some(AppRule::default());
            screen.profile = Some(Profile::default());
        }
    }
    assert!(overflows.is_empty(), "{overflows:?}");
}

#[test]
fn escape_cancels_consent_without_dispatching_it() {
    let ctx = egui::Context::default();
    let snapshot = demo();
    let mut screen = Workspace {
        page: Page::Tuning,
        confirmation: Some((
            "Confirm",
            "Review risk",
            IpcRequest::GrantConsent {
                curve_optimizer: Some(true),
                igpu_clock: None,
            },
        )),
        ..Default::default()
    };
    let _ = frame(&ctx, &mut screen, &snapshot, None);
    assert!(screen.confirmation.is_some());
    let _ = frame(&ctx, &mut screen, &snapshot, Some(egui::Key::Escape));
    assert!(screen.confirmation.is_none());
    assert!(screen.request.is_none());
}

#[test]
fn tab_reaches_sidebar_and_enter_navigates() {
    let ctx = egui::Context::default();
    let snapshot = demo();
    let mut screen = Workspace::default();
    let _ = frame(&ctx, &mut screen, &snapshot, None);
    let _ = frame(&ctx, &mut screen, &snapshot, Some(egui::Key::Tab));
    let _ = frame(&ctx, &mut screen, &snapshot, Some(egui::Key::Tab));
    let _ = frame(&ctx, &mut screen, &snapshot, Some(egui::Key::Tab));
    let _ = frame(&ctx, &mut screen, &snapshot, Some(egui::Key::Enter));
    assert!(screen.page == Page::Monitoring);
}

#[test]
fn shutdown_response_closes_the_viewport() {
    let ctx = egui::Context::default();
    let mut app = App {
        client: Client::with_test_response(IpcResponse::Shutdown),
        endpoint: PIPE_NAME.into(),
        screen: Workspace::default(),
        snapshot: Some(demo()),
        error: None,
        pending: None,
        theme: ThemeMode::Dark,
    };
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| app.receive(ui.ctx()));
    output.textures_delta.clear();
    assert!(
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .contains(&egui::ViewportCommand::Close)
    );
    assert!(app.error.is_none());
}

#[test]
fn running_app_picker_and_restart_banner_fit_the_minimum_viewport() {
    let ctx = egui::Context::default();
    install_fonts(&ctx);
    let mut snapshot = demo();
    snapshot.is_mock = false;
    snapshot.backend.kind = BackendKind::PowerOnly;
    snapshot.security.is_elevated = false;
    let mut app = App {
        client: Client::with_test_response(IpcResponse::RunningApps {
            apps: vec![RunningAppInfo {
                pid: 42,
                exe_name: format!("{}.exe", "VeryLongExecutableName".repeat(25)),
                full_path: r"C:\Games\test.exe".into(),
                window_title: "A long window title ".repeat(80),
            }],
        }),
        endpoint: PIPE_NAME.into(),
        screen: Workspace {
            page: Page::Rules,
            rule: Some(AppRule::default()),
            running_picker: Some(app_profiles::RunningAppPicker::default()),
            ..Default::default()
        },
        snapshot: Some(snapshot.clone()),
        error: None,
        pending: Some(IpcRequest::ListRunningApps),
        theme: ThemeMode::Dark,
    };
    app.receive(&ctx);
    assert!(app.pending.is_none());
    assert_eq!(app.screen.running_picker.as_ref().unwrap().apps.len(), 1);
    let mut texts = Vec::new();
    for pass in 0..3 {
        let output = frame(&ctx, &mut app.screen, &snapshot, None);
        assert!(app.screen.request.is_none());
        if pass == 2 {
            for shape in output.shapes {
                if let egui::Shape::Text(text) = shape.shape {
                    assert!(
                        text.pos.x + text.galley.size().x <= 920.0,
                        "{}",
                        text.galley.text()
                    );
                    texts.push(text.galley.text().to_owned());
                }
            }
        }
    }
    assert!(texts.iter().any(|t| t == "Restart as Administrator"));
    assert!(texts.iter().any(|t| t == "Running apps"));
    assert!(texts.iter().any(|t| t == "Select"));

    let _ = frame(&ctx, &mut app.screen, &snapshot, Some(egui::Key::Escape));
    assert!(app.screen.running_picker.is_none());
    assert!(app.screen.request.is_none());
}

#[test]
fn ui_source_contains_no_em_dashes() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut dirs = vec![src];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                dirs.push(path);
            } else {
                let content = std::fs::read_to_string(&path).unwrap();
                assert!(!content.contains('\u{2014}'), "{}", path.display());
            }
        }
    }
}

#[test]
fn overview_labels_virtual_integrated_and_discrete_gpus_distinctly() {
    let ctx = egui::Context::default();
    let mut snapshot = demo();
    snapshot.hardware.gpus = vec![
        GpuAdapterInfo {
            name: "AMD Radeon(TM) Graphics".into(),
            vendor: GpuVendor::Amd,
            is_discrete: false,
            driver_version: None,
        },
        GpuAdapterInfo {
            name: "MuMuPlayer Virtual Display Adapter".into(),
            vendor: GpuVendor::Virtual,
            is_discrete: false,
            driver_version: None,
        },
        GpuAdapterInfo {
            name: "NVIDIA GeForce RTX 3060 Laptop GPU".into(),
            vendor: GpuVendor::Nvidia,
            is_discrete: true,
            driver_version: None,
        },
    ];
    let mut screen = Workspace {
        page: Page::Overview,
        ..Default::default()
    };
    let output = frame(&ctx, &mut screen, &snapshot, None);
    let texts: Vec<String> = output
        .shapes
        .into_iter()
        .filter_map(|s| match s.shape {
            egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
            _ => None,
        })
        .collect();
    assert!(texts.iter().any(|t| t == "Integrated GPU"));
    assert!(texts.iter().any(|t| t == "Virtual GPU"));
    assert!(texts.iter().any(|t| t == "Discrete GPU"));
}

#[test]
fn readback_status_badge_stays_single_line() {
    let ctx = egui::Context::default();
    let mut snapshot = demo();
    snapshot.requested_vs_actual = Some(RequestedVsActual {
        applied_at_unix_ms: 1_700_000_000_000,
        profile_id: "oem-default".into(),
        entries: vec![ParamReadback {
            name: "stapm_limit_mw".into(),
            requested: Some(45000.0),
            actual: Some(45000.0),
            unit: "mW".into(),
            status: ApplyParamStatus::Applied,
            detail: None,
        }],
        ..Default::default()
    });
    let mut screen = Workspace {
        page: Page::Overview,
        ..Default::default()
    };
    let mut last = None;
    for _ in 0..3 {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(920.0, 1200.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            ui.add_enabled_ui(true, |ui| screen.content(ui, &snapshot));
        });
        out.textures_delta.clear();
        last = Some(out);
    }
    let output = last.unwrap();
    let rows: Vec<usize> = output
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == "Applied" => Some(t.galley.rows.len()),
            _ => None,
        })
        .collect();
    let has_friendly_name = output.shapes.iter().any(|s| match &s.shape {
        egui::Shape::Text(t) => t.galley.text() == "Sustained power",
        _ => false,
    });
    assert!(has_friendly_name);
    assert!(!rows.is_empty());
    assert!(rows.into_iter().all(|count| count == 1));
}

#[test]
fn installs_system_segoeui_font_when_present() {
    let ctx = egui::Context::default();
    let installed = install_fonts(&ctx);
    if std::path::Path::new(r"C:\Windows\Fonts\segoeui.ttf").is_file() {
        assert!(installed);
        let snapshot = demo();
        let mut screen = Workspace::default();
        let output = frame(&ctx, &mut screen, &snapshot, None);
        assert!(!output.shapes.is_empty());
    }
}

#[test]
fn rule_editor_app_file_controls_do_not_overlap_match_mode() {
    let ctx = egui::Context::default();
    install_fonts(&ctx);
    let snapshot = demo();
    let mut screen = Workspace {
        page: Page::Rules,
        rule: Some(AppRule::default()),
        ..Default::default()
    };
    let mut last = None;
    for _ in 0..3 {
        last = Some(frame(&ctx, &mut screen, &snapshot, None));
    }
    let output = last.unwrap();
    let pick_bottom = output
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == "Pick running app..." => {
                Some(t.pos.y + t.galley.size().y)
            }
            _ => None,
        })
        .next()
        .expect("Pick running app button text rendered");
    let filename_top = output
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == "Filename" => Some(t.pos.y),
            _ => None,
        })
        .next()
        .expect("Filename radio label rendered");
    assert!(
        pick_bottom < filename_top,
        "Pick running app bottom ({pick_bottom}) overlaps Filename top ({filename_top})"
    );
}

#[test]
fn rule_editor_boost_controls_fit_at_920_pixels() {
    let ctx = egui::Context::default();
    install_fonts(&ctx);
    let snapshot = demo();
    let mut screen = Workspace {
        page: Page::Rules,
        rule: Some(AppRule::default()),
        ..Default::default()
    };
    for _ in 0..2 {
        frame(&ctx, &mut screen, &snapshot, None);
    }
    let output = frame(&ctx, &mut screen, &snapshot, None);
    let controls = [
        "Temporary boost (while app is focused)",
        "Process priority",
        "Unchanged",
        "Disable core parking",
        "High-precision timer (1 ms)",
    ];
    let bounds: Vec<_> = controls
        .iter()
        .map(|label| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == *label => {
                        let bounds = egui::Rect::from_min_size(text.pos, text.galley.size());
                        assert!(bounds.right() <= 920.0, "{label} overflows: {bounds:?}");
                        Some(bounds)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("Missing boost control: {label}"))
        })
        .collect();
    for (index, rect) in bounds.iter().enumerate() {
        for other in &bounds[index + 1..] {
            assert!(
                !rect.intersects(*other),
                "overlapping boost labels: {rect:?}, {other:?}"
            );
        }
    }
}

#[test]
fn autotune_renders_pending_running_and_evaluated_candidates() {
    let ctx = egui::Context::default();
    let mut snapshot = demo();
    snapshot.autotune.phase = BenchmarkPhase::Running;
    snapshot.autotune.current_step = 2;
    snapshot.autotune.candidates = vec![
        AutoTuneCandidateResult {
            name: "Active candidate".into(),
            ..Default::default()
        },
        AutoTuneCandidateResult {
            name: "Future candidate".into(),
            ..Default::default()
        },
        AutoTuneCandidateResult {
            name: "Evaluated candidate".into(),
            metrics: Some(BenchmarkMetrics::default()),
            score: 42.5,
            delta_vs_baseline_pct: 3.5,
            accepted: true,
            ..Default::default()
        },
        AutoTuneCandidateResult {
            name: "Failed candidate".into(),
            rejection_reason: Some("Capture failed".into()),
            ..Default::default()
        },
    ];
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        Workspace::default().autotune(ui, &snapshot);
    });
    output.textures_delta.clear();
    let text: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(t) => Some(t.galley.text()),
            _ => None,
        })
        .collect();
    for expected in [
        "Running",
        "Pending",
        "42.50",
        "+3.5%",
        "Accepted",
        "Capture failed",
    ] {
        assert!(text.contains(&expected), "{text:?}");
    }
    assert_eq!(text.iter().filter(|&&value| value == "-").count(), 4);
    assert!(!text.contains(&"Rejected"));
}

#[test]
fn power_only_autotune_requires_capture_and_windows_controls() {
    let mut snapshot = demo();
    snapshot.is_mock = false;
    snapshot.backend.kind = BackendKind::PowerOnly;
    snapshot.backend.available = true;
    snapshot.capabilities = Capabilities::default();
    snapshot.power.windows_capabilities = WindowsPowerCapabilities::default();
    assert!(!autotune::autotune_available(&snapshot));
    snapshot.capabilities.etw_capture_available = true;
    assert!(!autotune::autotune_available(&snapshot));
    snapshot.power.windows_capabilities.epp = true;
    assert!(autotune::autotune_available(&snapshot));
    snapshot.power.windows_capabilities.epp = false;
    snapshot.power.windows_capabilities.boost_mode = true;
    snapshot.backend.available = false;
    assert!(autotune::autotune_available(&snapshot));
    snapshot.capabilities.etw_capture_available = false;
    assert!(!autotune::autotune_available(&snapshot));
    snapshot.capabilities.presentmon_available = true;
    assert!(autotune::autotune_available(&snapshot));
}

#[test]
fn frametime_ceiling_preserves_headroom_and_spikes() {
    use super::benchmarks::frametime_ceiling;
    assert_eq!(frametime_ceiling(&[]), 25.0);
    assert_eq!(
        frametime_ceiling(&[7.0, 16.7, 20.0, f32::NAN, f32::INFINITY]),
        25.0
    );
    assert_eq!(frametime_ceiling(&[16.7, 80.0]), 92.0);
    assert_eq!(frametime_ceiling(&[16.7, 240.0]), 250.0);
    assert_eq!(frametime_ceiling(&[16.7, 300.0]), 300.0);
}

#[test]
fn gpu_tuning_reset_discards_draft_without_dispatch_and_shows_temperature_units() {
    let ctx = egui::Context::default();
    let mut snapshot = demo();
    snapshot.adlx.gpu.as_mut().unwrap().hotspot_temp_c = Some(69.0);
    let mut screen = Workspace {
        gpu_settings: Some(Adlx3DSettings {
            anti_lag: Some(true),
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        screen.gpu_tuning(ui, &snapshot);
    });
    output.textures_delta.clear();
    let text: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(t) => Some(t),
            _ => None,
        })
        .collect();
    assert!(
        text.iter()
            .filter(|t| t.galley.text().ends_with("°C"))
            .count()
            >= 2
    );
    let reset = text.iter().find(|t| t.galley.text() == "Reset").unwrap();
    let pos = reset.pos + reset.galley.size() * 0.5;
    for pressed in [true, false] {
        let input = egui::RawInput {
            events: vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        ctx.run_ui(input, |ui| screen.gpu_tuning(ui, &snapshot))
            .textures_delta
            .clear();
    }
    assert_eq!(screen.gpu_settings, Some(Adlx3DSettings::default()));
    assert!(screen.request.is_none());
}
