use ryzentunerz_common::TuningParams;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub fn tuning_values(t: &TuningParams) -> [(&'static str, Option<f64>, &'static str); 8] {
    [
        ("STAPM limit", t.stapm_limit_mw.map(f64::from), "mW"),
        ("Fast PPT", t.fast_limit_mw.map(f64::from), "mW"),
        ("Slow PPT", t.slow_limit_mw.map(f64::from), "mW"),
        ("Tctl temperature", t.tctl_temp_c.map(f64::from), "°C"),
        ("STAPM time", t.stapm_time_s.map(f64::from), "s"),
        ("Slow time", t.slow_time_s.map(f64::from), "s"),
        ("iGPU clock", t.igpu_clock_mhz.map(f64::from), "MHz"),
        ("Curve Optimizer", t.co_all_core.map(f64::from), "steps"),
    ]
}
