use ryzentunerz_common::{OsdConfig, OsdMetrics, OsdStatus};

#[derive(Default)]
pub struct OsdController {
    config: OsdConfig,
    active: bool,
}

impl OsdController {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn apply_config(&mut self, config: &OsdConfig, allow_window: bool) {
        self.config = config.clone();
        self.active = config.enabled && allow_window;
    }

    pub fn update(&mut self, _metrics: &OsdMetrics) {}

    pub fn status(&self) -> OsdStatus {
        OsdStatus {
            active: self.active,
            etw_fps_active: false,
            etw_note: None,
        }
    }

    pub fn shutdown(&mut self) {
        self.active = false;
    }
}
