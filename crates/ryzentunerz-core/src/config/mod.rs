use ryzentunerz_common::{AdaptiveConfig, MIN_POWER_LIMIT_MW, RyzenTunerzConfig};
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("Configuration I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("Cannot encode configuration: {0}")]
    Encode(#[from] toml::ser::Error),
}

#[derive(Debug)]
pub struct ConfigLoadResult {
    pub config: RyzenTunerzConfig,
    pub path: PathBuf,
    pub warning: Option<String>,
    pub recovered_from_corrupt: bool,
}

pub fn resolve_config_path(explicit: Option<&Path>) -> PathBuf {
    if let Some(path) = explicit {
        return path.to_owned();
    }
    let exe = env::current_exe().unwrap_or_else(|_| PathBuf::from("./ryzentunerz.exe"));
    let appdata = env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    default_path(
        &exe,
        &appdata,
        env::args_os().any(|arg| arg == "--portable"),
    )
}

fn default_path(exe: &Path, appdata: &Path, portable: bool) -> PathBuf {
    let local = exe.with_file_name("ryzentunerz.toml");
    if portable || local.is_file() {
        local
    } else {
        appdata.join("RyzenTunerz/config.toml")
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

fn backup_corrupt(path: &Path) -> io::Result<PathBuf> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let mut backup = with_suffix(path, &format!(".corrupt.{timestamp}.bak"));
    // Keep earlier failures even when several launches fail within one second.
    let mut n = 0;
    while backup.try_exists()? {
        n += 1;
        backup = with_suffix(path, &format!(".corrupt.{timestamp}.{n}.bak"));
    }
    fs::rename(path, &backup)?;
    Ok(backup)
}

pub fn load_config(path: &Path) -> ConfigLoadResult {
    let mut result = ConfigLoadResult {
        config: RyzenTunerzConfig::default(),
        path: path.to_owned(),
        warning: None,
        recovered_from_corrupt: false,
    };
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) => {
            if err.kind() != io::ErrorKind::NotFound {
                result.warning = Some(format!("Cannot read {}: {err}", path.display()));
            }
            return result;
        }
    };
    match toml::from_slice(&bytes) {
        Ok(mut config) => {
            normalize_config(&mut config);
            result.config = config;
        }
        Err(err) => {
            result.recovered_from_corrupt = true;
            let backup = match backup_corrupt(path) {
                Ok(file) => format!("Backup saved at {}", file.display()),
                Err(e) => format!("Backup failed ({e}). Original left at {}", path.display()),
            };
            result.warning = Some(format!(
                "Invalid configuration. Using defaults. {backup}. {err}"
            ));
        }
    }
    result
}

pub fn save_config_atomic(path: &Path, config: &RyzenTunerzConfig) -> Result<(), ConfigError> {
    let data = toml::to_string_pretty(config)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = with_suffix(path, ".tmp");
    // Never truncate another writer's staging file, or follow a stale symlink.
    let mut file = fs::File::create_new(&tmp)?;
    let save = (|| {
        file.write_all(data.as_bytes())?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        replace(&tmp, path)
    })();
    if save.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    Ok(save?)
}

fn replace(tmp: &Path, path: &Path) -> io::Result<()> {
    let result = fs::rename(tmp, path);
    #[cfg(windows)]
    if result.is_err() && path.is_file() {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
        };
        let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
        let (from, to) = (wide(tmp), wide(path));
        if unsafe {
            MoveFileExW(
                from.as_ptr(),
                to.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        return Ok(());
    }
    result
}

pub fn normalize_config(config: &mut RyzenTunerzConfig) {
    config.schema_version = config.schema_version.max(1);
    if config.active_profile_id.trim().is_empty() {
        config.active_profile_id = "oem_default".into();
    }
    normalize_adaptive(&mut config.adaptive);
}

pub(crate) fn normalize_adaptive(c: &mut AdaptiveConfig) {
    let defaults = AdaptiveConfig::default();
    fn finite(value: f32, fallback: f32) -> f32 {
        if value.is_finite() { value } else { fallback }
    }
    c.base_interval_ms = c.base_interval_ms.clamp(250, 60_000);
    c.idle_interval_ms = c.idle_interval_ms.clamp(c.base_interval_ms, 300_000);
    c.cooldown_ms = c.cooldown_ms.min(600_000);
    c.temp_high_c = finite(c.temp_high_c, defaults.temp_high_c).clamp(50., 95.);
    c.temp_recover_c =
        finite(c.temp_recover_c, defaults.temp_recover_c).clamp(40., c.temp_high_c - 1.);
    c.cpu_high_percent = finite(c.cpu_high_percent, defaults.cpu_high_percent).clamp(1., 100.);
    c.cpu_low_percent =
        finite(c.cpu_low_percent, defaults.cpu_low_percent).clamp(0., c.cpu_high_percent - 1.);
    c.dgpu_temp_threshold_c =
        finite(c.dgpu_temp_threshold_c, defaults.dgpu_temp_threshold_c).clamp(40., 100.);
    c.dgpu_util_threshold_percent = finite(
        c.dgpu_util_threshold_percent,
        defaults.dgpu_util_threshold_percent,
    )
    .clamp(0., 100.);
    c.dgpu_cpu_cap_ratio = finite(c.dgpu_cpu_cap_ratio, defaults.dgpu_cpu_cap_ratio).clamp(0.1, 1.);
    c.max_stapm_mw = c.max_stapm_mw.clamp(MIN_POWER_LIMIT_MW, 120_000);
    c.min_stapm_mw = c.min_stapm_mw.clamp(MIN_POWER_LIMIT_MW, c.max_stapm_mw);
    c.step_mw = c.step_mw.clamp(1, 10_000);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn temp(name: &str) -> PathBuf {
        let root = env::temp_dir().join(format!(
            "ryzentunerz-{}-{name}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        root
    }

    #[test]
    fn explicit_portable_and_appdata_paths() {
        let root = temp("path");
        let exe = root.join("app.exe");
        let local = root.join("ryzentunerz.toml");
        assert_eq!(resolve_config_path(Some(&exe)), exe);
        assert_eq!(
            default_path(&exe, &root, false),
            root.join("RyzenTunerz/config.toml")
        );
        assert_eq!(default_path(&exe, &root, true), local);
        fs::write(&local, "").unwrap();
        assert_eq!(default_path(&exe, &root, false), local);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn save_creates_replaces_and_preserves_on_conflict() {
        let root = temp("save");
        let path = root.join("nested/config.toml");
        assert!(load_config(&path).warning.is_none());
        let mut cfg = RyzenTunerzConfig::default();
        save_config_atomic(&path, &cfg).unwrap();
        cfg.adaptive.enabled = true;
        save_config_atomic(&path, &cfg).unwrap();
        assert_eq!(load_config(&path).config, cfg);
        let tmp = with_suffix(&path, ".tmp");
        assert!(!tmp.exists());
        fs::write(&tmp, "busy").unwrap();
        assert!(save_config_atomic(&path, &RyzenTunerzConfig::default()).is_err());
        assert_eq!(load_config(&path).config, cfg);
        assert_eq!(fs::read_to_string(tmp).unwrap(), "busy");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn malformed_and_invalid_unicode_are_preserved() {
        let root = temp("corrupt");
        let path = root.join("config.toml");
        for bytes in [b"[broken".as_slice(), &[0xff]] {
            fs::write(&path, bytes).unwrap();
            let result = load_config(&path);
            assert!(result.recovered_from_corrupt && result.warning.is_some());
            assert_eq!(result.config, RyzenTunerzConfig::default());
            assert!(!path.exists());
            assert!(
                fs::read_dir(&root)
                    .unwrap()
                    .flatten()
                    .any(|e| fs::read(e.path()).unwrap() == bytes)
            );
        }
        assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn normalize_broken_ranges() {
        let mut cfg: RyzenTunerzConfig = toml::from_str("schema_version=0\nactive_profile_id=' '\n[adaptive]\ntemp_high_c=nan\ntemp_recover_c=99.0\nmax_stapm_mw=0\nbase_interval_ms=0\ndgpu_cpu_cap_ratio=inf").unwrap();
        normalize_config(&mut cfg);
        assert_eq!(cfg.schema_version, 1);
        assert_eq!(cfg.active_profile_id, "oem_default");
        let c = cfg.adaptive;
        assert!(c.temp_high_c > c.temp_recover_c && c.min_stapm_mw <= c.max_stapm_mw);
        assert!(c.base_interval_ms > 0 && c.dgpu_cpu_cap_ratio <= 1.);
    }
}
