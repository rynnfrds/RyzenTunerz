mod adaptive;
mod app_profiles;
mod monitoring;
mod overview;
mod power_tuning;
mod settings;
#[cfg(test)]
mod tests;
mod theme;

use crate::{
    file_dialog::{self, Dialog},
    ipc_client::{Client, Connect},
};
use egui::{self, RichText, Ui};
use ryzentunerz_common::*;
use std::collections::VecDeque;
use theme::*;

pub fn run() -> eframe::Result<()> {
    let mut mode = Connect::Live;
    let mut endpoint = PIPE_NAME.to_owned();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--mock" => mode = Connect::Mock,
            "--pipe" => {
                if let Some(pipe) = args.next() {
                    endpoint = pipe;
                }
            }
            _ => {}
        }
    }
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("RyzenTunerz")
        .with_inner_size([1160.0, 800.0])
        .with_min_inner_size([920.0, 600.0]);
    if let Some(icon) = crate::icon::window_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "RyzenTunerz",
        options,
        Box::new(move |cc| {
            install_fonts(&cc.egui_ctx);
            Ok(Box::new(App::new(&cc.egui_ctx, mode, endpoint)))
        }),
    )
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Page {
    #[default]
    Overview,
    Tuning,
    Adaptive,
    Rules,
    Monitoring,
    Settings,
}

const PAGES: [(Page, &str); 6] = [
    (Page::Overview, "Overview"),
    (Page::Tuning, "Power Tuning"),
    (Page::Adaptive, "Adaptive Performance"),
    (Page::Rules, "Application Profiles"),
    (Page::Monitoring, "Monitoring"),
    (Page::Settings, "Settings"),
];

#[derive(Default)]
struct Workspace {
    page: Page,
    selected: String,
    select_active_on_status: bool,
    profile: Option<Profile>,
    processor: [Option<WindowsPowerConfig>; 2],
    adaptive: Option<AdaptiveConfig>,
    osd: Option<OsdConfig>,
    power_automation: Option<PowerAutomationConfig>,
    hotkeys: Option<HotkeyConfig>,
    watchdog: Option<WatchdogConfig>,
    rule: Option<AppRule>,
    running_picker: Option<app_profiles::RunningAppPicker>,
    paths: Option<[String; 2]>,
    history: VecDeque<TelemetrySnapshot>,
    confirmation: Option<(&'static str, &'static str, IpcRequest)>,
    request: Option<IpcRequest>,
    notice: Option<(bool, String)>,
}

impl Workspace {
    fn queue(&mut self, req: IpcRequest) {
        self.request = Some(req);
    }

    fn file(&mut self, dialog: Dialog) -> Option<std::path::PathBuf> {
        match file_dialog::choose(dialog) {
            Ok(path) => path,
            Err(e) => {
                self.notice = Some((true, e));
                None
            }
        }
    }

    fn confirmed(&mut self, ui: &Ui) {
        let Some((title, message, _)) = self.confirmation.as_ref() else {
            return;
        };
        let modal = egui::Modal::new(ui.make_persistent_id("confirmation")).show(ui.ctx(), |ui| {
            ui.set_width(400.0);
            ui.heading(*title);
            ui.label(*message);
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    ui.close();
                }
                primary(ui, "Confirm")
            })
            .inner
        });
        if modal.inner {
            self.request = self.confirmation.take().map(|(_, _, request)| request);
        } else if modal.should_close() {
            self.confirmation = None;
        }
    }

    fn success(&mut self, req: IpcRequest) {
        match req {
            IpcRequest::UpsertProfile { profile } => {
                self.selected = profile.id;
                self.profile = None;
            }
            IpcRequest::DuplicateProfile { .. } | IpcRequest::ImportProfileToml { .. } => {
                self.selected.clear()
            }
            IpcRequest::UpsertAppRule {
                rule: AppRule { id, .. },
            }
            | IpcRequest::DeleteAppRule { rule_id: id } => {
                if self.rule.as_ref().is_some_and(|r| r.id == id) {
                    self.rule = None;
                }
            }
            IpcRequest::SetAdaptiveConfig { .. } => self.adaptive = None,
            IpcRequest::SetOsdConfig { .. } => self.osd = None,
            IpcRequest::SetPowerAutomation { .. } => self.power_automation = None,
            IpcRequest::SetHotkeyConfig { .. } => self.hotkeys = None,
            IpcRequest::SetWatchdogConfig { .. } => self.watchdog = None,
            IpcRequest::ImportFullConfigToml { .. } => {
                self.select_active_on_status = true;
                self.profile = None;
                self.processor = [None, None];
                self.adaptive = None;
                self.osd = None;
                self.power_automation = None;
                self.hotkeys = None;
                self.watchdog = None;
                self.rule = None;
                self.running_picker = None;
                self.paths = None;
            }
            IpcRequest::SetProcessorPowerSettings { ac, .. } => {
                self.processor[usize::from(!ac)] = None
            }
            IpcRequest::UpdateSettings {
                ryzenadj_cli_path,
                ryzenadj_dll_path,
                ..
            } if self.paths.as_ref().is_some_and(|paths| {
                paths[0].trim() == ryzenadj_dll_path.as_deref().unwrap_or_default()
                    && paths[1].trim() == ryzenadj_cli_path.as_deref().unwrap_or_default()
            }) =>
            {
                self.paths = None;
            }
            _ => {}
        }
    }

    fn content(&mut self, ui: &mut Ui, s: &CoreStatusSnapshot) {
        let c = colors(ui);
        egui::Panel::left("sidebar")
            .resizable(false)
            .exact_size(208.0)
            .frame(egui::Frame::new().inner_margin(12).fill(c.paper))
            .show(ui, |ui| {
                ui.add_space(8.0);
                ui.label(RichText::new("RyzenTunerz").strong().size(22.0));
                ui.add_space(16.0);
                for (page, name) in PAGES {
                    let active = page == self.page;
                    let b = egui::Button::selectable(
                        active,
                        RichText::new(name).color(if active { c.ink } else { c.muted }),
                    )
                    .sense(egui::Sense::click());
                    if ui.add_sized([ui.available_width(), 36.0], b).clicked() {
                        self.page = page;
                    }
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    if !s.version.is_empty() {
                        ui.weak(format!("Core  {}", s.version));
                    }
                    ui.label(s.backend.kind.display_name());
                    ui.separator();
                });
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(c.canvas).inner_margin(16))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.heading(PAGES[self.page as usize].1);
                    ui.add_space(4.0);
                    if s.is_mock || s.backend.kind == BackendKind::Mock {
                        status(ui, "Mock Mode", c.muted);
                    } else if s.backend.kind == BackendKind::PowerOnly || !s.backend.available {
                        status(ui, "Degraded", c.warning);
                    } else {
                        status(ui, "Connected", c.ok);
                    }
                });
                ui.separator();
                if s.is_mock {
                    ui.weak("Demo only. Changes stay in memory.");
                } else if !s.security.is_elevated {
                    ui.horizontal_wrapped(|ui| {
                        let restart = ui.button("Restart as Administrator").clicked();
                        info_tip(
                            ui,
                            "UAC Elevation: Restarts the background core as Administrator for AMD SMU hardware tuning and live ETW FPS capture.",
                        );
                        ui.weak("Unlock hardware tuning and live frame rate.");
                        if restart {
                            match crate::elevation::restart_core_as_admin() {
                                Ok(()) => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
                                Err(e) => self.notice = Some((true, e)),
                            }
                        }
                    });
                }
                if s.backend.kind == BackendKind::PowerOnly {
                    ui.colored_label(
                        c.warning,
                        "PowerOnly   /   Only Windows power controls are available.",
                    );
                }
                for reason in [&s.backend.degraded_reason, &s.backend.last_error]
                    .into_iter()
                    .flatten()
                {
                    ui.colored_label(c.warning, reason);
                }
                if let Some((error, msg)) = &self.notice {
                    let dismiss = ui
                        .horizontal_wrapped(|ui| {
                            let dismiss = ui.small_button("Dismiss").clicked();
                            ui.colored_label(if *error { c.error } else { c.ok }, msg);
                            dismiss
                        })
                        .inner;
                    if dismiss {
                        self.notice = None;
                    }
                }
                egui::ScrollArea::vertical()
                    .id_salt(PAGES[self.page as usize].1)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        match self.page {
                            Page::Overview => overview::show(ui, s),
                            Page::Tuning => self.tuning(ui, s),
                            Page::Adaptive => self.adaptive(ui, s),
                            Page::Rules => self.rules(ui, s),
                            Page::Monitoring => self.monitoring(ui, s),
                            Page::Settings => self.settings(ui, s),
                        }
                        ui.add_space(12.0);
                    });
            });
        self.confirmed(ui);
        self.pick_running_app(ui);
    }
}

fn profile_name<'a>(s: &'a CoreStatusSnapshot, id: &'a str) -> &'a str {
    s.config
        .profiles
        .iter()
        .find(|p| p.id == id)
        .map(|p| p.name.as_str())
        .unwrap_or(if id.is_empty() { "Unavailable" } else { id })
}

fn interval_picker(ui: &mut Ui, label: &str, current: &mut u32, options: &[u32], unit: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        egui::ComboBox::from_id_salt(label)
            .selected_text(format!("{current} {unit}"))
            .show_ui(ui, |ui| {
                for &interval in options {
                    ui.selectable_value(current, interval, format!("{interval} {unit}"));
                }
            });
    });
}

struct App {
    client: Client,
    endpoint: String,
    screen: Workspace,
    snapshot: Option<Box<CoreStatusSnapshot>>,
    error: Option<String>,
    pending: Option<IpcRequest>,
    theme: ThemeMode,
}

impl App {
    fn new(ctx: &egui::Context, mode: Connect, endpoint: String) -> Self {
        apply_theme(ctx, ThemeMode::Dark);
        Self {
            client: Client::connect_to(ctx.clone(), mode, endpoint.clone()),
            endpoint,
            screen: Workspace::default(),
            snapshot: None,
            error: None,
            pending: None,
            theme: ThemeMode::Dark,
        }
    }

    fn receive(&mut self, ctx: &egui::Context) {
        while let Ok(reply) = self.client.replies.try_recv() {
            match reply {
                Err(e) => {
                    self.error = Some(e);
                    self.snapshot = None;
                }
                Ok(IpcResponse::Status(s)) => {
                    if self.theme != s.config.theme {
                        self.theme = s.config.theme;
                        apply_theme(ctx, self.theme);
                    }
                    if let Some(t) = &s.telemetry {
                        monitoring::record(&mut self.screen.history, t);
                    }
                    if std::mem::take(&mut self.screen.select_active_on_status) {
                        self.screen.selected.clone_from(&s.active_profile_id);
                    } else if self.screen.selected.is_empty() {
                        self.screen.selected = s
                            .config
                            .profiles
                            .iter()
                            .find(|p| {
                                self.snapshot.as_ref().is_some_and(|old| {
                                    !old.config.profiles.iter().any(|q| q.id == p.id)
                                })
                            })
                            .map(|p| &p.id)
                            .unwrap_or(&s.active_profile_id)
                            .clone();
                    }
                    self.snapshot = Some(s);
                }
                Ok(IpcResponse::Telemetry(t)) => {
                    monitoring::record(&mut self.screen.history, &t);
                    if let Some(s) = &mut self.snapshot {
                        s.telemetry = Some(t);
                    }
                }
                Ok(IpcResponse::Ok { message }) => {
                    if let Some(req) = self.pending.take() {
                        self.screen.success(req);
                    }
                    self.screen.notice = Some((false, message));
                }
                Ok(IpcResponse::Error { code, message }) => {
                    if matches!(self.pending, Some(IpcRequest::ListRunningApps))
                        && let Some(picker) = &mut self.screen.running_picker
                    {
                        picker.loading = false;
                        picker.error = Some(message.clone());
                    }
                    self.pending = None;
                    self.screen.notice = Some((true, format!("{code}   /   {message}")));
                }
                Ok(IpcResponse::ExportedToml { toml_content, .. }) => {
                    self.pending = None;
                    if let Some(path) = self.screen.file(Dialog::Export) {
                        self.screen.notice = Some(match std::fs::write(path, toml_content) {
                            Ok(()) => (false, "Profile exported".into()),
                            Err(e) => (true, e.to_string()),
                        });
                    }
                }
                Ok(IpcResponse::RunningApps { apps }) => {
                    self.pending = None;
                    if let Some(picker) = &mut self.screen.running_picker {
                        picker.apps = apps;
                        picker.loading = false;
                        picker.error = None;
                    }
                }
                Ok(IpcResponse::ExportedConfigToml { toml_content }) => {
                    self.pending = None;
                    if let Some(path) = self.screen.file(Dialog::ExportConfig) {
                        self.screen.notice = Some(match std::fs::write(path, toml_content) {
                            Ok(()) => (false, "Full backup exported".into()),
                            Err(e) => (true, format!("Could not write the backup ({e}).")),
                        });
                    }
                }
                Ok(IpcResponse::Shutdown) => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    return;
                }
            }
        }
    }

    fn draw(&mut self, ui: &mut Ui) {
        self.receive(ui.ctx());
        if let Some(s) = &self.snapshot {
            ui.add_enabled_ui(self.pending.is_none(), |ui| self.screen.content(ui, s));
            if let Some(req) = self.screen.request.take() {
                if let Err(e) = self.client.send(req.clone()) {
                    self.error = Some(e);
                    self.snapshot = None;
                } else {
                    self.pending = Some(req);
                }
            }
        } else {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.add_space(80.0);
                ui.vertical_centered(|ui| {
                    ui.heading("RyzenTunerz");
                    ui.add_space(12.0);
                    if let Some(e) = &self.error {
                        ui.colored_label(colors(ui).error, "Disconnected from Core");
                        ui.label(e);
                        ui.add_space(12.0);
                        for (text, mode) in [
                            ("Retry", Connect::Live),
                            ("Start Core", Connect::Launch),
                            ("Switch to Mock Demo", Connect::Mock),
                        ] {
                            if ui
                                .add_sized([200.0, 32.0], egui::Button::new(text))
                                .clicked()
                            {
                                let next_endpoint = self.endpoint.clone();
                                *self = Self::new(ui.ctx(), mode, next_endpoint);
                            }
                        }
                    } else {
                        ui.spinner();
                        ui.label("Loading...");
                    }
                });
            });
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }
}
