use super::*;
use std::{path::PathBuf, process::Command};

pub struct RyzenAdjCliBackend {
    path: PathBuf,
    family: RyzenFamily,
    bios: Option<i32>,
    status: BackendStatus,
    cache: Option<BackendTelemetryReadout>,
}

fn argument(cmd: TuningParamCommand) -> String {
    use TuningParamCommand::*;
    match cmd {
        StapmLimitMw(v) => format!("--stapm-limit={v}"),
        FastLimitMw(v) => format!("--fast-limit={v}"),
        SlowLimitMw(v) => format!("--slow-limit={v}"),
        TctlTempC(v) => format!("--tctl-temp={v}"),
        StapmTimeS(v) => format!("--stapm-time={v}"),
        SlowTimeS(v) => format!("--slow-time={v}"),
        VrmCurrentMa(v) => format!("--vrm-current={v}"),
        VrmMaxCurrentMa(v) => format!("--vrmmax-current={v}"),
        VrmSocCurrentMa(v) => format!("--vrmsoc-current={v}"),
        VrmSocMaxCurrentMa(v) => format!("--vrmsocmax-current={v}"),
        ApuSkinTempC(v) => format!("--apu-skin-temp={v}"),
        DgpuSkinTempC(v) => format!("--dgpu-skin-temp={v}"),
        MinGfxClkMhz(v) => format!("--min-gfxclk={v}"),
        MaxGfxClkMhz(v) => format!("--max-gfxclk={v}"),
        MinFclkMhz(v) => format!("--min-fclk-frequency={v}"),
        MaxFclkMhz(v) => format!("--max-fclk-frequency={v}"),
        GfxClkMhz(v) => format!("--gfx-clk={v}"),
        CoAllCoreEncoded(v) => format!("--set-coall={v}"),
        PowerSaving => "--power-saving".into(),
        MaxPerformance => "--max-performance".into(),
    }
}

fn strip_verbatim_prefix(path: &std::path::Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\")
        && !rest.starts_with(r"UNC\")
    {
        return PathBuf::from(rest);
    }
    path.to_path_buf()
}

// Pass `-i` alongside every tuning flag so RyzenAdj initializes its PM table
// mapping before `cleanup_ryzenadj()`, avoiding v0.17-v0.19's `0xc0000005`
// null-dereference exit crash (`FlyGoat/RyzenAdj` #370 / #386).
fn apply_args(cmd: TuningParamCommand) -> [String; 2] {
    ["-i".into(), argument(cmd)]
}

fn cli_error(output: &str) -> BackendError {
    let msg = output.to_ascii_lowercase();
    if msg.contains("rejected by smu") {
        BackendError::SmuRejected
    } else if msg.contains("not supported on this family") {
        BackendError::FamUnsupported
    } else if msg.contains("not supported on this smu") {
        BackendError::SmuUnsupported
    } else if msg.contains("timeout") || msg.contains("timed out") {
        BackendError::SmuTimeout
    } else if msg.contains("memory access") {
        BackendError::MemoryAccess
    } else {
        BackendError::Cli(output.trim().chars().take(500).collect())
    }
}

#[derive(Default)]
struct Info {
    sample: BackendTelemetryReadout,
    bios: Option<i32>,
    version: Option<u32>,
}

fn parse_current_limit(value: f32) -> Option<u32> {
    // RyzenAdj's PM table prints amperes. Also accept already-normalized mA
    // output, which is at least four digits for a writable limit.
    let scale = if value < 1000. { 1000. } else { 1. };
    rounded_limit(Some(value), scale)
}

fn parse_info(text: &str) -> Result<Info, BackendError> {
    let mut info = Info::default();
    let t = &mut info.sample.telemetry;
    let (mut temp, mut stapm, mut slow) = (None, None, None);
    for line in text.lines().map(str::trim) {
        if let Some(v) = line.strip_prefix("SMU BIOS Interface Version:") {
            info.bios = v.trim().parse().ok();
        } else if let Some(v) = line.strip_prefix("PM Table Version:") {
            info.version = u32::from_str_radix(v.trim().trim_start_matches("0x"), 16).ok();
        }
        let mut fields = line.trim_matches('|').split('|').map(str::trim);
        let (Some(label), Some(raw)) = (fields.next(), fields.next()) else {
            continue;
        };
        let Ok(value) = raw.parse::<f32>() else {
            continue;
        };
        if !value.is_finite() || value < 0. {
            continue;
        }
        let v = Some(value);
        match label {
            "STAPM LIMIT" => t.stapm_limit_w = v,
            "STAPM VALUE" => t.stapm_value_w = v,
            "PPT LIMIT FAST" => t.fast_limit_w = v,
            "PPT VALUE FAST" => t.fast_value_w = v,
            "PPT LIMIT SLOW" => t.slow_limit_w = v,
            "PPT VALUE SLOW" => t.slow_value_w = v,
            "THM LIMIT CORE" => temp = v,
            "THM VALUE CORE" => t.tctl_temp_c = v,
            "StapmTimeConst" => stapm = v,
            "SlowPPTTimeConst" => slow = v,
            "TDC LIMIT VDD" => {
                let limit = parse_current_limit(value);
                info.sample.limits.vrm_current_ma = limit;
                t.tdc_vdd_limit_a = limit.map(|milliamps| milliamps as f32 / 1000.);
            }
            "EDC LIMIT VDD" => {
                let limit = parse_current_limit(value);
                info.sample.limits.vrmmax_current_ma = limit;
                t.edc_vdd_limit_a = limit.map(|milliamps| milliamps as f32 / 1000.);
            }
            "TDC LIMIT SOC" => {
                let limit = parse_current_limit(value);
                info.sample.limits.vrmsoc_current_ma = limit;
                t.tdc_soc_limit_a = limit.map(|milliamps| milliamps as f32 / 1000.);
            }
            "EDC LIMIT SOC" => {
                let limit = parse_current_limit(value);
                info.sample.limits.vrmsocmax_current_ma = limit;
                t.edc_soc_limit_a = limit.map(|milliamps| milliamps as f32 / 1000.);
            }
            "TDC VALUE VDD" => t.tdc_vdd_a = v,
            "EDC VALUE VDD" => t.edc_vdd_a = v,
            "TDC VALUE SOC" => t.tdc_soc_a = v,
            "EDC VALUE SOC" => t.edc_soc_a = v,
            "STT VALUE APU" => t.apu_skin_temp_c = v,
            "STT VALUE dGPU" | "STT VALUE DGPU" => t.dgpu_skin_temp_c = v,
            "MEM CLK" => t.mem_clk_mhz = Some(clock_to_mhz(value)),
            "FCLK" => t.fclk_mhz = Some(clock_to_mhz(value)),
            "STT LIMIT APU" => info.sample.limits.apu_skin_temp_c = rounded_limit(v, 1.),
            "STT LIMIT dGPU" => info.sample.limits.dgpu_skin_temp_c = rounded_limit(v, 1.),
            _ => {}
        }
    }
    info.sample.populate_limits(temp, stapm, slow);
    if info.sample.limits.stapm_limit_mw.is_none() {
        return Err(BackendError::Cli(
            "Missing or invalid STAPM limit in -i output".into(),
        ));
    }
    Ok(info)
}

impl RyzenAdjCliBackend {
    pub fn new(path: &str, family: RyzenFamily) -> Result<Self, BackendError> {
        let mut cli = Self {
            path: strip_verbatim_prefix(&std::fs::canonicalize(path)?),
            family,
            bios: None,
            cache: None,
            status: BackendStatus {
                kind: BackendKind::RyzenAdjCli,
                available: true,
                ..Default::default()
            },
        };
        cli.refresh_table()?;
        Ok(cli)
    }

    fn run(&self, args: &[&str]) -> Result<String, BackendError> {
        let mut command = Command::new(&self.path);
        if let Some(parent) = self.path.parent() {
            command.current_dir(parent);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        let out = command.args(args).output()?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        if !out.status.success() {
            return Err(cli_error(&format!(
                "{}: {stdout}\n{}",
                out.status,
                String::from_utf8_lossy(&out.stderr)
            )));
        }
        Ok(stdout.into_owned())
    }
}

impl HardwareBackend for RyzenAdjCliBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::RyzenAdjCli
    }
    fn status(&self) -> BackendStatus {
        self.status.clone()
    }
    fn family(&self) -> RyzenFamily {
        self.family
    }
    fn bios_if_ver(&self) -> Option<i32> {
        self.bios
    }
    fn refresh_table(&mut self) -> Result<(), BackendError> {
        self.cache = None;
        let result = self.run(&["-i"]).and_then(|text| parse_info(&text));
        self.status.pm_table_ready = result.is_ok();
        self.status.last_error = result.as_ref().err().map(ToString::to_string);
        let info = result?;
        self.status.table_version = info.version;
        self.bios = info.bios;
        self.cache = Some(info.sample);
        Ok(())
    }
    fn read_pm_telemetry(&self) -> Result<BackendTelemetryReadout, BackendError> {
        self.cache.clone().ok_or(BackendError::NotInitialized)
    }
    fn apply_param(&mut self, cmd: TuningParamCommand) -> Result<(), BackendError> {
        self.cache = None;
        let args = apply_args(cmd);
        let result = self.run(&[&args[0], &args[1]]).and_then(|s| {
            if s.contains("Successfully set ") || s.contains("Successfully enable ") {
                Ok(())
            } else {
                Err(cli_error(&s))
            }
        });
        self.status.last_error = result.as_ref().err().map(ToString::to_string);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_019_output_and_keeps_limits_separate() {
        let info = parse_info(
            "SMU BIOS Interface Version: 7\r\nPM Table Version: 400005\n\
            | STAPM LIMIT | 45.025 | stapm-limit |\n| PPT LIMIT FAST | 65.000 | fast-limit |\n\
            | PPT LIMIT SLOW | 54.0 | slow-limit |\n| THM VALUE CORE | 54.500 | |\n\
            | THM LIMIT CORE | 95.000 | tctl-temp |\n| STT VALUE dGPU | nan | |\n\
            | StapmTimeConst | 275.0 | stapm-time |\n| SlowPPTTimeConst | 5.0 | slow-time |",
        )
        .unwrap();
        assert_eq!(info.bios, Some(7));
        assert_eq!(info.version, Some(0x400005));
        assert_eq!(info.sample.limits.stapm_limit_mw, Some(45025));
        assert_eq!(info.sample.limits.tctl_temp_c, Some(95));
        assert_eq!(info.sample.limits.stapm_time_s, Some(275));
        assert_eq!(info.sample.limits.slow_time_s, Some(5));
        assert_eq!(info.sample.telemetry.tctl_temp_c, Some(54.5));
        assert!(parse_info("| STAPM LIMIT | nan |").is_err());
        assert!(parse_info("Unable to refresh power metric table").is_err());
    }
    #[test]
    fn maps_cli_commands_and_errors() {
        assert_eq!(
            argument(TuningParamCommand::CoAllCoreEncoded(0)),
            "--set-coall=0"
        );
        assert!(matches!(
            cli_error("set_coall is rejected by SMU"),
            BackendError::SmuRejected
        ));
        assert!(matches!(
            cli_error("set_gfx_clk is not supported on this SMU"),
            BackendError::SmuUnsupported
        ));
        assert_eq!(
            apply_args(TuningParamCommand::StapmLimitMw(35_000)),
            ["-i".to_owned(), "--stapm-limit=35000".to_owned()]
        );
        assert_eq!(
            apply_args(TuningParamCommand::PowerSaving),
            ["-i".to_owned(), "--power-saving".to_owned()]
        );
    }

    #[test]
    fn parses_vrm_and_skin_limits() {
        let limits = parse_info(
            "| STAPM LIMIT | 45 |\n\
             | TDC LIMIT VDD | 33.25 |\n\
             | TDC LIMIT SOC | 12500 |\n\
             | EDC LIMIT VDD | 50 |\n\
             | EDC LIMIT SOC | 20 |\n\
             | STT LIMIT APU | 44.6 |\n\
             | STT LIMIT dGPU | 55 |",
        )
        .unwrap()
        .sample
        .limits;
        assert_eq!(limits.vrm_current_ma, Some(33_250));
        assert_eq!(limits.vrmsoc_current_ma, Some(12_500));
        assert_eq!(limits.vrmmax_current_ma, Some(50_000));
        assert_eq!(limits.vrmsocmax_current_ma, Some(20_000));
        assert_eq!(limits.apu_skin_temp_c, Some(45));
        assert_eq!(limits.dgpu_skin_temp_c, Some(55));

        let invalid = parse_info(
            "| STAPM LIMIT | 45 |\n| TDC LIMIT VDD | nan |\n\
             | STT LIMIT APU | -1 |\n| STT LIMIT dGPU | invalid |",
        )
        .unwrap()
        .sample
        .limits;
        assert_eq!(invalid.vrm_current_ma, None);
        assert_eq!(invalid.vrmsoc_current_ma, None);
        assert_eq!(invalid.apu_skin_temp_c, None);
        assert_eq!(invalid.dgpu_skin_temp_c, None);
    }

    #[test]
    fn maps_vrm_skin_and_clock_flags() {
        use TuningParamCommand::*;
        for (cmd, flag) in [
            (VrmCurrentMa(30000), "--vrm-current=30000"),
            (VrmMaxCurrentMa(50000), "--vrmmax-current=50000"),
            (VrmSocCurrentMa(15000), "--vrmsoc-current=15000"),
            (VrmSocMaxCurrentMa(20000), "--vrmsocmax-current=20000"),
            (ApuSkinTempC(45), "--apu-skin-temp=45"),
            (DgpuSkinTempC(45), "--dgpu-skin-temp=45"),
            (MinGfxClkMhz(400), "--min-gfxclk=400"),
            (MaxGfxClkMhz(1500), "--max-gfxclk=1500"),
            (MinFclkMhz(400), "--min-fclk-frequency=400"),
            (MaxFclkMhz(1200), "--max-fclk-frequency=1200"),
        ] {
            assert_eq!(apply_args(cmd), ["-i", flag]);
        }
    }

    #[test]
    fn strips_local_verbatim_prefix_but_keeps_unc() {
        assert_eq!(
            strip_verbatim_prefix(std::path::Path::new(r"\\?\D:\foo\ryzenadj.exe")),
            PathBuf::from(r"D:\foo\ryzenadj.exe")
        );
        assert_eq!(
            strip_verbatim_prefix(std::path::Path::new(r"\\?\UNC\server\share\ryzenadj.exe")),
            PathBuf::from(r"\\?\UNC\server\share\ryzenadj.exe")
        );
    }
}
