use ryzentunerz_common::{OsdConfig, OsdMetrics, OsdStatus};

#[cfg(windows)]
pub(crate) mod etw;
#[cfg(windows)]
mod win32;

#[cfg(windows)]
use self::{etw::EtwFpsSession, win32::OverlayWindow};

#[derive(Default)]
pub struct OsdController {
    #[cfg(windows)]
    window: Option<OverlayWindow>,
    #[cfg(windows)]
    etw: Option<EtwFpsSession>,
    #[cfg(windows)]
    etw_note: Option<String>,
}

impl OsdController {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn apply_config(&mut self, config: &OsdConfig, allow_window: bool) {
        if !config.enabled || !allow_window {
            self.shutdown();
            return;
        }
        #[cfg(windows)]
        {
            if self
                .window
                .as_ref()
                .is_none_or(|window| !window.is_running())
            {
                self.shutdown();
                self.window = OverlayWindow::start(config).ok();
            }
            let Some(window) = &self.window else { return };

            if config.show_fps || config.show_frametime {
                if self
                    .etw
                    .as_ref()
                    .is_some_and(|session| !session.is_running())
                {
                    self.etw = None;
                    self.etw_note = Some("Live ETW FPS capture stopped".into());
                }
                if self.etw.is_none() && self.etw_note.is_none() {
                    match EtwFpsSession::start() {
                        Ok(session) => self.etw = Some(session),
                        Err(note) => self.etw_note = Some(note),
                    }
                }
            } else {
                self.etw = None;
                self.etw_note = None;
            }
            window.configure(config, self.etw.as_ref().map(EtwFpsSession::capture));
        }
    }

    pub fn update(&mut self, metrics: &OsdMetrics) {
        #[cfg(windows)]
        if let Some(window) = &self.window {
            window.update(metrics);
        }
        #[cfg(not(windows))]
        let _ = metrics;
    }

    #[cfg(windows)]
    pub(crate) fn frame_metrics(&self, pid: u32, exe: Option<&str>) -> Option<(f32, f32, f32)> {
        if pid == 0 || pid == std::process::id() {
            return None;
        }
        let capture = self
            .etw
            .as_ref()
            .filter(|session| session.is_running())?
            .capture();
        capture.select_target(Some(pid), exe);
        let stats = capture.stats()?;
        Some((stats.fps, stats.frametime_ms, stats.low_1pct_fps))
    }

    pub fn status(&self) -> OsdStatus {
        #[cfg(windows)]
        {
            let active = self.window.as_ref().is_some_and(OverlayWindow::is_running);
            if !active {
                return OsdStatus::default();
            }
            let etw_fps_active = self.etw.as_ref().is_some_and(EtwFpsSession::is_running);
            let etw_note = if self.etw.is_some() && !etw_fps_active {
                Some("Live ETW FPS capture stopped".into())
            } else {
                self.etw_note.clone()
            };
            OsdStatus {
                active,
                etw_fps_active,
                etw_note,
            }
        }
        #[cfg(not(windows))]
        OsdStatus::default()
    }

    pub fn shutdown(&mut self) {
        #[cfg(windows)]
        {
            self.window = None;
            self.etw = None;
            self.etw_note = None;
        }
    }
}

impl Drop for OsdController {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inactive_updates_stay_inactive() {
        let mut controller = OsdController::new();
        controller.apply_config(&OsdConfig::default(), true);
        controller.apply_config(
            &OsdConfig {
                enabled: true,
                ..OsdConfig::default()
            },
            false,
        );
        controller.update(&OsdMetrics::default());
        controller.shutdown();
        assert_eq!(controller.status(), OsdStatus::default());
    }
}
