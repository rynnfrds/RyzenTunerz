use super::*;
use crate::mock::MockUiBackend;

fn demo() -> Box<CoreStatusSnapshot> {
    let mut mock = MockUiBackend::default();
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
    let mut overflows = vec![];
    for theme in [ThemeMode::Dark, ThemeMode::Light] {
        apply_theme(&ctx, theme);
        let mut snapshot = demo();
        let mut screen = Workspace {
            selected: "balanced".into(),
            ..Default::default()
        };
        for _ in 0..2 {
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
    let _ = frame(&ctx, &mut screen, &snapshot, Some(egui::Key::Enter));
    assert!(screen.page == Page::Tuning);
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
