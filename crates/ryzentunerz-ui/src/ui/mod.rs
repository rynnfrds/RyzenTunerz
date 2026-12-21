mod adaptive;
mod app_profiles;
mod autotune;
mod benchmarks;
mod diagnostics;
mod gpu_tuning;
mod hardware_info;
mod monitoring;
mod overview;
mod power_tuning;
mod settings;
#[cfg(test)]
mod tests;
mod windows_power;

use crate::design::*;
use crate::{
    file_dialog::{self, Dialog},
    ipc_client::{Client, Connect},
};
use egui::{self, RichText, Ui};
use ryzentunerz_common::*;
use std::collections::VecDeque;

fn progress_label(phase: BenchmarkPhase, message: &str) -> String {
    let message = message.trim();
    if message.is_empty() {
        format!("{phase:?}")
    } else {
        format!("{phase:?} / {message}")
    }
}

pub fn run() -> eframe::Result<()> {
    let mut mode = Connect::Live;
    let mut endpoint = PIPE_NAME.to_owned();
    let mut start_core = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--mock" => mode = Connect::Mock,
            "--start-core" => start_core = true,
            "--pipe" => {
                if let Some(pipe) = args.next() {
                    endpoint = pipe;
                }
            }
            _ => {}
        }
    }
    if start_core && mode != Connect::Mock {
        mode = Connect::Launch;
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
    Monitoring,
    Tuning,
    Adaptive,
    Rules,
    WindowsPower,
    Gpu,
    Diagnostics,
    Benchmarks,
    AutoTune,
    Hardware,
    Settings,
}

const PAGES: [(Page, &str); 12] = [
    (Page::Overview, "Overview"),
    (Page::Monitoring, "Live Monitoring"),
    (Page::Tuning, "Power Tuning"),
    (Page::Adaptive, "Adaptive"),
    (Page::Rules, "Game Profiles"),
    (Page::WindowsPower, "Windows Power"),
    (Page::Gpu, "GPU Tuning"),
    (Page::Diagnostics, "Diagnostics"),
    (Page::Benchmarks, "Benchmarks"),
    (Page::AutoTune, "AutoTune"),
    (Page::Hardware, "Hardware Info"),
    (Page::Settings, "Settings"),
];

const NAV_GROUPS: &[(&str, &[Page])] = &[
    ("Workspace", &[Page::Overview, Page::Monitoring]),
    (
        "Performance",
        &[Page::Tuning, Page::Adaptive, Page::AutoTune],
    ),
    ("Apps", &[Page::Rules]),
    (
        "System controls",
        &[Page::WindowsPower, Page::Gpu, Page::Hardware],
    ),
    ("Analysis", &[Page::Diagnostics, Page::Benchmarks]),
    ("Preferences", &[Page::Settings]),
];

#[derive(Default)]
struct Workspace {
    page: Page,
    selected: String,
    select_active_on_status: bool,
    profile: Option<Profile>,
    processor: [Option<AdvancedProcessorPowerRequest>; 2],
    dc: bool,
    collapsed: bool,
    history_window: u32,
    paused_history: Option<VecDeque<TelemetrySnapshot>>,
    gpu_settings: Option<Adlx3DSettings>,
    benchmark: Option<BenchmarkConfig>,
    benchmark_selection: String,
    autotune: Option<AutoTuneConfig>,
    recommendation_name: String,
    background: Option<(BackgroundEfficiencyConfig, String)>,
    targets: Vec<RunningAppInfo>,
    adaptive: Option<AdaptiveConfig>,
    osd: Option<OsdConfig>,
    power_automation: Option<PowerAutomationConfig>,
    hotkeys: Option<HotkeyConfig>,
    watchdog: Option<WatchdogConfig>,
    rule: Option<AppRule>,
    running_picker: Option<app_profiles::RunningAppPicker>,
    profile_review_id: Option<String>,
    apply_once_review: Option<Profile>,
    autotune_review_candidate: Option<u32>,
    paths: Option<[String; 3]>,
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
        let (confirmed, closed) = confirm_modal(ui, title, message, confirmation_action(title));
        if confirmed {
            self.request = self.confirmation.take().map(|(_, _, request)| request);
        } else if closed {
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
            IpcRequest::ApplyAutoTuneBest { .. } => self.recommendation_name.clear(),
            IpcRequest::SetAdlx3DSettings { .. } => self.gpu_settings = None,
            IpcRequest::SetBackgroundEfficiencyConfig { .. } => self.background = None,
            IpcRequest::SetAdaptiveConfig { .. } => self.adaptive = None,
            IpcRequest::SetOsdConfig { .. } => self.osd = None,
            IpcRequest::SetPowerAutomation { .. } => self.power_automation = None,
            IpcRequest::SetHotkeyConfig { .. } => self.hotkeys = None,
            IpcRequest::SetWatchdogConfig { .. } => self.watchdog = None,
            IpcRequest::ImportFullConfigToml { .. } => {
                self.select_active_on_status = true;
                self.profile = None;
                self.processor = [None, None];
                self.background = None;
                self.gpu_settings = None;
                self.adaptive = None;
                self.osd = None;
                self.power_automation = None;
                self.hotkeys = None;
                self.watchdog = None;
                self.rule = None;
                self.running_picker = None;
                self.paths = None;
            }
            IpcRequest::SetAdvancedProcessorPower { ac, .. } => {
                self.processor[usize::from(!ac)] = None
            }
            IpcRequest::UpdateSettings {
                ryzenadj_cli_path,
                ryzenadj_dll_path,
                presentmon_path,
                ..
            } if self.paths.as_ref().is_some_and(|paths| {
                paths[0].trim() == ryzenadj_dll_path.as_deref().unwrap_or_default()
                    && paths[1].trim() == ryzenadj_cli_path.as_deref().unwrap_or_default()
                    && paths[2].trim() == presentmon_path.as_deref().unwrap_or_default()
            }) =>
            {
                self.paths = None;
            }
            _ => {}
        }
    }

    fn target_picker(&mut self, ui: &mut Ui, target: &mut String, pid: &mut Option<u32>) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Target executable");
            if ui
                .add(egui::TextEdit::singleline(target).desired_width(156.0))
                .changed()
            {
                *pid = None;
            }
            if ui.button("Find running apps").clicked() {
                self.queue(IpcRequest::ListRunningApps);
            }
            if !self.targets.is_empty() {
                egui::ComboBox::from_id_salt("capture_target")
                    .selected_text("Running apps")
                    .show_ui(ui, |ui| {
                        for app in &self.targets {
                            if ui
                                .selectable_label(
                                    *pid == Some(app.pid),
                                    format!("{} ({})", app.exe_name, app.pid),
                                )
                                .clicked()
                            {
                                target.clone_from(&app.exe_name);
                                *pid = Some(app.pid);
                            }
                        }
                    });
            }
        });
    }

    fn content(&mut self, ui: &mut Ui, s: &CoreStatusSnapshot) {
        let c = colors(ui);
        egui::Panel::left("sidebar")
            .resizable(false)
            .exact_size(if self.collapsed { 52.0 } else { 204.0 })
            .frame(egui::Frame::new().inner_margin(8).fill(c.sidebar))
            .show(ui, |ui| {
                ui.add_space(4.0);
                let toggle = if self.collapsed { ">" } else { "<" };
                if ui.button(toggle).on_hover_text("Toggle sidebar").clicked() {
                    self.collapsed = !self.collapsed;
                }
                if !self.collapsed {
                    ui.label(RichText::new("RyzenTunerz").strong().size(18.0));
                }
                let footer_height = if self.collapsed { 0.0 } else { 56.0 };
                egui::ScrollArea::vertical()
                    .id_salt("sidebar_nav")
                    .auto_shrink([false, false])
                    .max_height((ui.available_height() - footer_height).max(0.0))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 5.0;
                        for (group, pages) in NAV_GROUPS {
                            if !self.collapsed {
                                ui.add_space(4.0);
                                ui.weak(*group);
                            }
                            for page in *pages {
                                let index = *page as usize;
                                let name = PAGES[index].1;
                                if icons::navigation(
                                    ui,
                                    index,
                                    name,
                                    self.collapsed,
                                    self.page == *page,
                                )
                                .clicked()
                                {
                                    self.page = *page;
                                }
                            }
                        }
                    });
                if self.collapsed {
                    return;
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    if !s.version.is_empty() {
                        ui.weak(format!("Core  {}", s.version));
                    }
                    let backend_status = if s.is_mock {
                        ("Mock Mode", c.muted)
                    } else if s.backend.available && s.backend.kind != BackendKind::PowerOnly {
                        ("Connected", c.ok)
                    } else {
                        ("Degraded", c.warning)
                    };
                    status(ui, backend_status.0, backend_status.1);
                    ui.weak(s.backend.kind.display_name());
                    ui.separator();
                });
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(c.canvas).inner_margin(16))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                      ui.heading(PAGES[self.page as usize].1);
                    if let Some(percent) = s.power.battery_percent {
                        let source = if s.power.ac_online { "AC" } else { "Battery" };
                        let rate = s.telemetry.as_ref().and_then(|t| t.battery_rate_mw)
                            .or(s.power.battery_rate_mw);
                        let rate = rate.map(|v| format!(" / {:+.1} W", f64::from(v) / 1000.0)).unwrap_or_default();
                        status(ui, &format!("{source} / {percent}%{rate}"), c.muted);
                    } else if s.power.ac_online {
                        status(ui, "AC", c.muted);
                    }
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
                if let Some((error, msg)) = &self.notice
                    && toast_banner(ui, msg, *error)
                {
                    self.notice = None;
                }
                egui::ScrollArea::vertical()
                    .id_salt(PAGES[self.page as usize].1)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        match self.page {
                            Page::Overview => self.overview(ui, s),
                            Page::Tuning => self.tuning(ui, s),
                            Page::Adaptive => self.adaptive(ui, s),
                            Page::Rules => self.rules(ui, s),
                            Page::Monitoring => self.monitoring(ui, s),
                            Page::WindowsPower => self.windows_power(ui, s),
                            Page::Gpu => self.gpu_tuning(ui, s),
                            Page::Diagnostics => self.diagnostics(ui, s),
                            Page::Benchmarks => self.benchmarks(ui, s),
                            Page::AutoTune => self.autotune(ui, s),
                            Page::Hardware => hardware_info::show(ui, s),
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

fn confirmation_action(title: &str) -> &'static str {
    let title = title.to_ascii_lowercase();
    if title.contains("delete") {
        "Delete"
    } else if title.contains("rollback") {
        "Restore saved values"
    } else if title.contains("recapture") {
        "Replace OEM baseline"
    } else if title.contains("full backup") || title.contains("import") {
        "Restore full backup"
    } else if title.contains("oem settings") {
        "Restore OEM settings"
    } else if title.contains("restore") {
        "Restore settings"
    } else if title.contains("allow") {
        "Grant consent"
    } else if title.contains("apply") {
        "Apply changes"
    } else {
        "Confirm"
    }
}

pub(super) fn tuning_request_summary(tuning: &TuningParams) -> Vec<String> {
    let mut rows = Vec::new();
    for (label, value, unit) in crate::values::tuning_values(tuning) {
        if let Some(value) = value {
            rows.push(format!("{label}: {}", numeric(Some(value), unit)));
        }
    }
    if let Some(value) = tuning.cpu_boost_hint {
        rows.push(format!("CPU power bias: {}", value.display_name()));
    }
    for (label, value, unit) in [
        ("VRM current", tuning.vrm_current_ma.map(f64::from), "mA"),
        (
            "VRM maximum current",
            tuning.vrmmax_current_ma.map(f64::from),
            "mA",
        ),
        (
            "SoC VRM current",
            tuning.vrmsoc_current_ma.map(f64::from),
            "mA",
        ),
        (
            "SoC VRM maximum current",
            tuning.vrmsocmax_current_ma.map(f64::from),
            "mA",
        ),
        (
            "APU skin temperature",
            tuning.apu_skin_temp_c.map(f64::from),
            "°C",
        ),
        (
            "dGPU skin temperature",
            tuning.dgpu_skin_temp_c.map(f64::from),
            "°C",
        ),
        (
            "Minimum GPU clock",
            tuning.min_gfxclk_mhz.map(f64::from),
            "MHz",
        ),
        (
            "Maximum GPU clock",
            tuning.max_gfxclk_mhz.map(f64::from),
            "MHz",
        ),
        ("Minimum FCLK", tuning.min_fclk_mhz.map(f64::from), "MHz"),
        ("Maximum FCLK", tuning.max_fclk_mhz.map(f64::from), "MHz"),
    ] {
        if let Some(value) = value {
            rows.push(format!("{label}: {}", numeric(Some(value), unit)));
        }
    }
    rows
}

pub(super) fn windows_power_request_summary(config: &WindowsPowerConfig) -> Vec<String> {
    let mut rows = Vec::new();
    if let Some(value) = config.power_mode {
        rows.push(format!("Power mode: {}", value.display_name()));
    }
    if let Some(value) = config.power_plan_guid.as_deref() {
        rows.push(format!("Power plan: {value}"));
    }
    if let Some(value) = config.boost_mode {
        rows.push(format!("AC boost mode: {}", value.display_name()));
    }
    if let Some(value) = config.dc_boost_mode {
        rows.push(format!("DC boost mode: {}", value.display_name()));
    }
    macro_rules! add_value {
        ($label:expr, $value:expr, $unit:expr) => {
            if let Some(value) = $value {
                rows.push(format!("{}: {} {}", $label, value, $unit));
            }
        };
    }
    add_value!(
        "AC minimum processor state",
        config.min_processor_state,
        "%"
    );
    add_value!(
        "AC maximum processor state",
        config.max_processor_state,
        "%"
    );
    add_value!("AC maximum CPU frequency", config.max_freq_mhz, "MHz");
    add_value!(
        "AC minimum unparked cores",
        config.min_parked_cores_pct,
        "%"
    );
    add_value!(
        "AC maximum unparked cores",
        config.max_parked_cores_pct,
        "%"
    );
    add_value!("AC EPP", config.epp_percent, "%");
    add_value!(
        "DC minimum processor state",
        config.dc_min_processor_state,
        "%"
    );
    add_value!(
        "DC maximum processor state",
        config.dc_max_processor_state,
        "%"
    );
    add_value!("DC maximum CPU frequency", config.dc_max_freq_mhz, "MHz");
    add_value!(
        "DC minimum unparked cores",
        config.dc_min_parked_cores_pct,
        "%"
    );
    add_value!(
        "DC maximum unparked cores",
        config.dc_max_parked_cores_pct,
        "%"
    );
    add_value!("DC EPP", config.dc_epp_percent, "%");
    for (label, value) in [
        (
            "AC performance increase policy",
            config.perf_inc_policy.map(|v| format!("{v:?}")),
        ),
        (
            "AC performance decrease policy",
            config.perf_dec_policy.map(|v| format!("{v:?}")),
        ),
        (
            "AC core parking increase policy",
            config.core_parking_inc_policy.map(|v| format!("{v:?}")),
        ),
        (
            "AC core parking decrease policy",
            config.core_parking_dec_policy.map(|v| format!("{v:?}")),
        ),
        (
            "DC performance increase policy",
            config.dc_perf_inc_policy.map(|v| format!("{v:?}")),
        ),
        (
            "DC performance decrease policy",
            config.dc_perf_dec_policy.map(|v| format!("{v:?}")),
        ),
        (
            "DC core parking increase policy",
            config.dc_core_parking_inc_policy.map(|v| format!("{v:?}")),
        ),
        (
            "DC core parking decrease policy",
            config.dc_core_parking_dec_policy.map(|v| format!("{v:?}")),
        ),
    ] {
        if let Some(value) = value {
            rows.push(format!("{label}: {value}"));
        }
    }
    for (label, value) in [
        (
            "AC performance increase threshold",
            config.perf_inc_threshold_pct,
        ),
        (
            "AC performance decrease threshold",
            config.perf_dec_threshold_pct,
        ),
        (
            "DC performance increase threshold",
            config.dc_perf_inc_threshold_pct,
        ),
        (
            "DC performance decrease threshold",
            config.dc_perf_dec_threshold_pct,
        ),
    ] {
        add_value!(label, value, "%");
    }
    for (label, value) in [
        ("AC performance increase interval", config.perf_inc_time),
        ("AC performance decrease interval", config.perf_dec_time),
        ("DC performance increase interval", config.dc_perf_inc_time),
        ("DC performance decrease interval", config.dc_perf_dec_time),
    ] {
        add_value!(label, value, "ms");
    }
    rows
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
                    if !s
                        .config
                        .profiles
                        .iter()
                        .any(|p| p.id == self.screen.selected)
                    {
                        self.screen.selected.clear();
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
                    self.screen.targets.clone_from(&apps);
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
                        ui.label("Connecting to Core...");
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
