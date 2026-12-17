use super::Frame;
use crate::osd::etw::EtwFpsSession;

pub(super) struct Capture(EtwFpsSession);

impl Capture {
    pub(super) fn start(pid: u32, duration: u32) -> Result<Self, String> {
        EtwFpsSession::start_benchmark(pid, duration).map(Self)
    }

    pub(super) fn flush(&self) {
        self.0.flush_benchmark();
    }

    pub(super) fn poll(&self, finishing: bool) -> Result<Vec<Frame>, String> {
        if !self.0.is_running() {
            return Err("Native ETW frame capture stopped early".into());
        }
        Ok(self
            .0
            .drain_benchmark(finishing)?
            .into_iter()
            .filter_map(|ms| Frame::new(ms, None))
            .collect())
    }
}
