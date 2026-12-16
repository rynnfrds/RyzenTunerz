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

pub fn param_display(key: &str) -> (&str, &'static str) {
    match key {
        "stapm_limit_mw" | "STAPM limit" => (
            "Sustained power",
            "STAPM Limit (stapm_limit_mw): Skin Temperature Aware Power Management. Long-term average CPU+iGPU wattage budget (1000 mW = 1 W).",
        ),
        "slow_limit_mw" | "Slow PPT" => (
            "Medium burst power",
            "Slow PPT Limit (slow_limit_mw): Medium-duration Package Power Tracking limit bridged between short bursts and sustained power.",
        ),
        "fast_limit_mw" | "Fast PPT" => (
            "Short burst power",
            "Fast PPT Limit (fast_limit_mw): Short-duration Package Power Tracking peak limit for brief load spikes.",
        ),
        "tctl_temp_c" | "Tctl temperature" => (
            "Max CPU temp",
            "Tctl Temperature Limit (tctl_temp_c): CPU die thermal ceiling where the SMU begins scaling down power and clocks.",
        ),
        "stapm_time_s" | "STAPM time" => (
            "Sustained window",
            "STAPM Time Constant (stapm_time_s): Time window in seconds governing how long sustained thermal budget accumulates.",
        ),
        "slow_time_s" | "Slow time" => (
            "Burst duration",
            "Slow PPT Time Constant (slow_time_s): Duration in seconds before power tapers from burst limits down to sustained power.",
        ),
        "igpu_clock_mhz" | "iGPU clock" => (
            "Graphics clock",
            "iGPU Clock (igpu_clock_mhz / set_gfx_clk): Fixed frequency target for the integrated Radeon GPU.",
        ),
        "co_all_core" | "Curve Optimizer" => (
            "CPU undervolt",
            "Curve Optimizer All-Core (co_all_core / set_coall): Negative voltage offset in SMU steps (-30 to 0). Locked by BIOS on many laptops.",
        ),
        "cpu_boost_hint" => (
            "CPU power bias",
            "SMU Power Hint (cpu_boost_hint): Firmware bias favoring power saving or maximum performance.",
        ),
        other => (other, "Hardware tuning parameter reported by the backend."),
    }
}
