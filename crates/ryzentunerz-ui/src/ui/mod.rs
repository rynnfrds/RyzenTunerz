use eframe::egui;

pub fn run() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("RyzenTunerz")
            .with_inner_size([960.0, 640.0])
            .with_min_inner_size([760.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native(
        "RyzenTunerz",
        options,
        Box::new(|_cc| Ok(Box::new(AppStub))),
    )
}

struct AppStub;

impl eframe::App for AppStub {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading("RyzenTunerz");
        });
    }
}
