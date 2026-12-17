use crate::values::{now_ms, tuning_values};
use ryzentunerz_common::*;

#[cfg(test)]
mod tests;

pub struct MockUiBackend {
    state: CoreStatusSnapshot,
    tuning: TuningParams,
    baseline_power: PowerState,
    subscribed: bool,
    stopped: bool,
}

impl Default for MockUiBackend {
    fn default() -> Self {
        let mut power = PowerState::default();
        power.available_plans = vec![
            WindowsPowerPlanInfo {
                guid: power.active_plan_guid.clone(),
                name: "Balanced".into(),
                is_active: true,
            },
            WindowsPowerPlanInfo {
                guid: "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c".into(),
                name: "High performance".into(),
                is_active: false,
            },
        ];
        let profiles = [
            ("oem_default", ProfileKind::OemDefault, None),
            ("eco", ProfileKind::Eco, Some(15000)),
            ("balanced", ProfileKind::Balanced, Some(25000)),
            ("performance", ProfileKind::Performance, Some(35000)),
            ("gaming", ProfileKind::Gaming, Some(40000)),
        ]
        .into_iter()
        .map(|(id, kind, limit)| Profile {
            id: id.into(),
            name: kind.display_name().into(),
            kind,
            is_builtin: true,
            description: "Demo preset. Changes stay in memory.".into(),
            tuning: TuningParams {
                stapm_limit_mw: limit,
                ..Default::default()
            },
            windows_power: WindowsPowerConfig::default(),
        })
        .collect();
        let mut mock = Self {
            state: CoreStatusSnapshot {
                version: env!("CARGO_PKG_VERSION").into(),
                is_mock: true,
                power,
                active_profile_id: "oem_default".into(),
                effective_profile_id: "oem_default".into(),
                backend: BackendStatus {
                    kind: BackendKind::Mock,
                    available: true,
                    ..Default::default()
                },
                capabilities: Capabilities {
                    stapm_limit: true,
                    fast_limit: true,
                    slow_limit: true,
                    tctl_temp: true,
                    stapm_time: true,
                    slow_time: true,
                    igpu_clock: true,
                    curve_optimizer_all_core: true,
                    windows_power_plan: true,
                    windows_power_mode: true,
                    cpu_boost_mode: true,
                    ..Default::default()
                },
                config: RyzenTunerzConfig {
                    profiles,
                    ..Default::default()
                },
                ..Default::default()
            },
            tuning: TuningParams::default(),
            baseline_power: PowerState::default(),
            subscribed: false,
            stopped: false,
        };
        mock.capture();
        mock
    }
}

impl MockUiBackend {
    fn capture(&mut self) {
        let p = &self.state.power;
        self.baseline_power.clone_from(p);
        self.state.config.oem_snapshot = Some(OemSnapshot {
            captured_at_unix_s: now_ms() / 1000,
            cpu_brand: "Mock Mode".into(),
            family: RyzenFamily::Unsupported,
            source: OemSnapshotSource::FamilyRatedFallback,
            tuning: self.tuning.clone(),
            verified: false,
            windows_power: WindowsPowerConfig {
                power_plan_guid: Some(p.active_plan_guid.clone()),
                power_mode: Some(p.active_power_mode),
                boost_mode: p.ac_boost_mode,
                min_processor_state: p.ac_min_state,
                max_processor_state: p.ac_max_state,
                max_freq_mhz: p.ac_max_freq_mhz,
                min_parked_cores_pct: p.ac_min_parked_cores_pct,
                dc_boost_mode: p.dc_boost_mode,
                dc_min_processor_state: p.dc_min_state,
                dc_max_processor_state: p.dc_max_state,
                dc_max_freq_mhz: p.dc_max_freq_mhz,
                dc_min_parked_cores_pct: p.dc_min_parked_cores_pct,
                ..Default::default()
            },
        });
        self.state.config.profiles[0].tuning = self.tuning.clone();
        self.state.config.profiles[0].windows_power = self
            .state
            .config
            .oem_snapshot
            .as_ref()
            .unwrap()
            .windows_power
            .clone();
    }

    fn plan(&mut self, guid: String) -> Result<(), String> {
        let p = &mut self.state.power;
        let plan = p
            .available_plans
            .iter()
            .find(|a| a.guid == guid)
            .ok_or("Unknown power plan")?;
        p.active_plan_name.clone_from(&plan.name);
        p.active_plan_guid = guid;
        p.overlay_supported_on_active_plan = p.active_plan_name == "Balanced";
        for a in &mut p.available_plans {
            a.is_active = a.guid == p.active_plan_guid;
        }
        Ok(())
    }

    fn apply(&mut self, id: String, t: TuningParams, w: WindowsPowerConfig) -> Result<(), String> {
        let consent = &self.state.config.consent;
        if (t.igpu_clock_mhz.is_some() && !consent.igpu_clock_accepted)
            || (t.co_all_core.is_some() && !consent.curve_optimizer_accepted)
        {
            return Err("Review advanced tuning consent first".into());
        }
        if let Some(guid) = w.power_plan_guid {
            self.plan(guid)?;
        }
        let p = &mut self.state.power;
        if id == "oem_default" {
            p.clone_from(&self.baseline_power);
        }
        if let Some(mode) = w.power_mode {
            p.active_power_mode = mode;
        }
        let has_dc_fields = w.dc_boost_mode.is_some()
            || w.dc_min_processor_state.is_some()
            || w.dc_max_processor_state.is_some()
            || w.dc_max_freq_mhz.is_some()
            || w.dc_min_parked_cores_pct.is_some();
        if has_dc_fields || p.ac_online {
            p.ac_boost_mode = w.boost_mode.or(p.ac_boost_mode);
            p.ac_min_state = w.min_processor_state.or(p.ac_min_state);
            p.ac_max_state = w.max_processor_state.or(p.ac_max_state);
            p.ac_max_freq_mhz = w.max_freq_mhz.or(p.ac_max_freq_mhz);
            p.ac_min_parked_cores_pct = w.min_parked_cores_pct.or(p.ac_min_parked_cores_pct);
        } else {
            p.dc_boost_mode = w.boost_mode.or(p.dc_boost_mode);
            p.dc_min_state = w.min_processor_state.or(p.dc_min_state);
            p.dc_max_state = w.max_processor_state.or(p.dc_max_state);
            p.dc_max_freq_mhz = w.max_freq_mhz.or(p.dc_max_freq_mhz);
            p.dc_min_parked_cores_pct = w.min_parked_cores_pct.or(p.dc_min_parked_cores_pct);
        }
        p.dc_boost_mode = w.dc_boost_mode.or(p.dc_boost_mode);
        p.dc_min_state = w.dc_min_processor_state.or(p.dc_min_state);
        p.dc_max_state = w.dc_max_processor_state.or(p.dc_max_state);
        p.dc_max_freq_mhz = w.dc_max_freq_mhz.or(p.dc_max_freq_mhz);
        p.dc_min_parked_cores_pct = w.dc_min_parked_cores_pct.or(p.dc_min_parked_cores_pct);
        let mut entries = Vec::new();
        for (name, value, unit) in tuning_values(&t) {
            if let Some(value) = value {
                entries.push(ParamReadback {
                    name: name.into(),
                    requested: Some(value),
                    actual: Some(value),
                    unit: unit.into(),
                    status: ApplyParamStatus::Applied,
                    detail: Some("Demo only. Stored in memory.".into()),
                });
            }
        }
        self.tuning = t;
        self.state.requested_vs_actual = Some(RequestedVsActual {
            profile_id: id.clone(),
            applied_at_unix_ms: now_ms(),
            entries,
            ..Default::default()
        });
        self.state.effective_profile_id = id;
        Ok(())
    }

    pub fn handle(&mut self, req: IpcRequest) -> IpcResponse {
        self.execute(req)
            .unwrap_or_else(|message| IpcResponse::Error {
                code: "mock".into(),
                message,
            })
    }

    fn execute(&mut self, req: IpcRequest) -> Result<IpcResponse, String> {
        use IpcRequest::*;
        if self.stopped {
            return Err("Mock core stopped".into());
        }
        let s = &mut self.state;
        let c = &mut s.config;
        let message = match req {
            GetStatus { include_telemetry } => {
                let mut status = s.clone();
                if !include_telemetry || !self.subscribed {
                    status.telemetry = None;
                }
                return Ok(IpcResponse::Status(Box::new(status)));
            }
            SetTelemetrySubscription { active } => {
                self.subscribed = active;
                return Ok(IpcResponse::Ok {
                    message: "Subscription updated".into(),
                });
            }
            UpsertProfile { mut profile } => {
                if profile.name.trim().is_empty() || profile.id.is_empty() {
                    return Err("Profile needs a name and ID".into());
                }
                profile.is_builtin = false;
                profile.kind = ProfileKind::Custom;
                if let Some(old) = c.profiles.iter_mut().find(|p| p.id == profile.id) {
                    if old.is_builtin {
                        return Err("Duplicate a built-in profile to edit it".into());
                    }
                    *old = profile;
                } else {
                    c.profiles.push(profile);
                }
                "Profile saved"
            }
            DeleteProfile { profile_id } => {
                if s.active_profile_id == profile_id
                    || c.app_rules.iter().any(|r| r.profile_id == profile_id)
                {
                    return Err("Select another active profile and remove any rules using this profile first".into());
                }
                let i = c
                    .profiles
                    .iter()
                    .position(|p| p.id == profile_id && !p.is_builtin)
                    .ok_or("Custom profile not found")?;
                c.profiles.remove(i);
                "Profile deleted"
            }
            DuplicateProfile {
                source_id,
                new_name,
            } => {
                let mut profile = c
                    .profiles
                    .iter()
                    .find(|p| p.id == source_id)
                    .ok_or("Profile not found")?
                    .clone();
                profile.name = new_name;
                profile.id = unique_id(&c.profiles);
                return self.execute(UpsertProfile { profile });
            }
            ExportProfileToml { profile_id } => {
                let p = c
                    .profiles
                    .iter()
                    .find(|p| p.id == profile_id)
                    .ok_or("Profile not found")?;
                return Ok(IpcResponse::ExportedToml {
                    profile_name: p.name.clone(),
                    toml_content: toml::to_string_pretty(p).map_err(|e| e.to_string())?,
                });
            }
            ImportProfileToml { toml_content } => {
                let mut profile: Profile =
                    toml::from_str(&toml_content).map_err(|e| e.to_string())?;
                profile.id = unique_id(&c.profiles);
                return self.execute(UpsertProfile { profile });
            }
            ApplyProfile { profile_id } => {
                let p = c
                    .profiles
                    .iter()
                    .find(|p| p.id == profile_id)
                    .ok_or("Profile not found")?
                    .clone();
                self.apply(profile_id.clone(), p.tuning, p.windows_power)?;
                self.state.config.active_profile_id.clone_from(&profile_id);
                self.state.active_profile_id = profile_id;
                "Profile applied"
            }
            ApplyAdHocTuning {
                tuning,
                windows_power,
            } => {
                self.apply("Manual".into(), tuning, windows_power)?;
                "Manual tuning applied"
            }
            SetWindowsPowerPlan { guid } => {
                self.plan(guid)?;
                "Power plan changed"
            }
            SetWindowsPowerMode { mode } => {
                s.power.active_power_mode = mode;
                "Power mode changed"
            }
            SetProcessorPowerSettings {
                ac,
                boost_mode,
                min_state,
                max_state,
                max_freq_mhz,
                min_parked_cores_pct,
            } => {
                let p = &mut s.power;
                let (boost, min, max, freq, parking) = if ac {
                    (
                        &mut p.ac_boost_mode,
                        &mut p.ac_min_state,
                        &mut p.ac_max_state,
                        &mut p.ac_max_freq_mhz,
                        &mut p.ac_min_parked_cores_pct,
                    )
                } else {
                    (
                        &mut p.dc_boost_mode,
                        &mut p.dc_min_state,
                        &mut p.dc_max_state,
                        &mut p.dc_max_freq_mhz,
                        &mut p.dc_min_parked_cores_pct,
                    )
                };
                *boost = boost_mode.or(*boost);
                *min = min_state.or(*min);
                *max = max_state.or(*max);
                *freq = max_freq_mhz.or(*freq);
                *parking = min_parked_cores_pct.or(*parking);
                "Processor settings applied"
            }
            SetAdaptiveConfig { config } => {
                s.adaptive_state.active = config.enabled;
                s.adaptive_state.current_interval_ms = config.base_interval_ms;
                c.adaptive = config;
                "Adaptive settings saved"
            }
            UpsertAppRule { rule } => {
                c.app_rules.retain(|r| r.id != rule.id);
                c.app_rules.push(rule);
                "Application rule saved"
            }
            DeleteAppRule { rule_id } => {
                c.app_rules.retain(|r| r.id != rule_id);
                "Application rule deleted"
            }
            GrantConsent {
                curve_optimizer,
                igpu_clock,
            } => {
                if let Some(value) = curve_optimizer {
                    c.consent.curve_optimizer_accepted = value;
                }
                if let Some(value) = igpu_clock {
                    c.consent.igpu_clock_accepted = value;
                }
                "Consent updated"
            }
            RestoreOemSettings => {
                return self.execute(ApplyProfile {
                    profile_id: "oem_default".into(),
                });
            }
            RecaptureOemSnapshot => {
                self.capture();
                "Baseline captured"
            }
            UpdateSettings {
                theme,
                start_with_windows,
                reapply_on_resume,
                apply_profile_on_startup,
                ryzenadj_dll_path,
                ryzenadj_cli_path,
                presentmon_path,
            } => {
                c.theme = theme;
                c.start_with_windows = start_with_windows;
                c.reapply_on_resume = reapply_on_resume;
                c.apply_profile_on_startup = apply_profile_on_startup;
                c.ryzenadj_dll_path = ryzenadj_dll_path;
                c.ryzenadj_cli_path = ryzenadj_cli_path;
                if let Some(path) = presentmon_path {
                    c.presentmon_path = (!path.trim().is_empty()).then_some(path);
                }
                "Settings saved"
            }
            SetOsdConfig { config } => {
                s.osd_status.active = config.enabled;
                c.osd = config;
                "Overlay settings saved"
            }
            ToggleOsd => {
                c.osd.enabled = !c.osd.enabled;
                s.osd_status.active = c.osd.enabled;
                if c.osd.enabled {
                    "Overlay enabled"
                } else {
                    "Overlay disabled"
                }
            }
            SetPowerAutomation { config } => {
                c.power_automation = config;
                "Power switching settings saved"
            }
            SetHotkeyConfig { config } => {
                c.hotkeys = config;
                "Shortcut settings saved"
            }
            SetWatchdogConfig { config } => {
                c.watchdog = config;
                "Limit guard settings saved"
            }
            ListRunningApps => {
                let apps = [
                    (
                        1024,
                        "Cyberpunk2077.exe",
                        r"C:\Games\Cyberpunk 2077\bin\x64\Cyberpunk2077.exe",
                        "Cyberpunk 2077",
                    ),
                    (
                        2180,
                        "chrome.exe",
                        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
                        "Google Chrome",
                    ),
                    (
                        3504,
                        "blender.exe",
                        r"C:\Program Files\Blender Foundation\Blender\blender.exe",
                        "Blender",
                    ),
                ]
                .into_iter()
                .map(|(pid, exe_name, full_path, window_title)| RunningAppInfo {
                    pid,
                    exe_name: exe_name.into(),
                    full_path: full_path.into(),
                    window_title: window_title.into(),
                })
                .collect();
                return Ok(IpcResponse::RunningApps { apps });
            }
            ExportFullConfigToml => {
                let reply = IpcResponse::ExportedConfigToml {
                    toml_content: toml::to_string_pretty(c).map_err(|e| e.to_string())?,
                };
                if encode_json_line(&reply).map_err(|e| e.to_string())?.len() > MAX_IPC_FRAME_BYTES
                {
                    return Err("The full backup is too large to export.".into());
                }
                return Ok(reply);
            }
            ImportFullConfigToml { toml_content } => {
                let mut imported: RyzenTunerzConfig =
                    toml::from_str(&toml_content).map_err(|e| e.to_string())?;
                imported.oem_snapshot.clone_from(&c.oem_snapshot);
                imported.consent.clone_from(&c.consent);
                s.active_profile_id.clone_from(&imported.active_profile_id);
                s.effective_profile_id
                    .clone_from(&imported.active_profile_id);
                s.osd_status.active = imported.osd.enabled;
                s.adaptive_state.active = imported.adaptive.enabled;
                s.adaptive_state.current_interval_ms = imported.adaptive.base_interval_ms;
                *c = imported;
                "Full backup restored"
            }
            SetAdvancedProcessorPower { .. }
            | SetBackgroundEfficiencyConfig { .. }
            | RunMemoryBenchmark
            | SetAdlx3DSettings { .. }
            | StartBenchmark { .. }
            | CancelBenchmark
            | DeleteBenchmark { .. }
            | SetBenchmarkBaseline { .. }
            | StartAutoTune { .. }
            | CancelAutoTune
            | ApplyAutoTuneBest { .. }
            | RollbackAutoTune => {
                return Ok(IpcResponse::Error {
                    code: "not_yet_implemented".into(),
                    message: "This command is unavailable in the UI mock.".into(),
                });
            }
            Shutdown => {
                self.stopped = true;
                "Mock core stopped"
            }
        };
        self.state.recent_events.insert(
            0,
            EventLogEntry {
                timestamp_unix_ms: now_ms(),
                severity: EventSeverity::Info,
                category: "Mock".into(),
                message: message.into(),
            },
        );
        self.state.recent_events.truncate(100);
        Ok(IpcResponse::Ok {
            message: message.into(),
        })
    }
}

fn unique_id(profiles: &[Profile]) -> String {
    let mut n = profiles.len();
    loop {
        let id = format!("custom-{n}");
        if !profiles.iter().any(|p| p.id == id) {
            return id;
        }
        n += 1;
    }
}
