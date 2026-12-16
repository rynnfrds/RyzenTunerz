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
