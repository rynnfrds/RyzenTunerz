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
    started_at_ms: Option<u64>,
    autotune_baseline: Option<(TuningParams, PowerState)>,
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
        power.ac_online = true;
        power.battery_percent = Some(78);
        power.battery_rate_mw = Some(7200);
        power.ac_epp_percent = Some(32);
        power.dc_epp_percent = Some(65);
        power.windows_capabilities = WindowsPowerCapabilities {
            epp: true,
            boost_mode: true,
            min_max_state: true,
            max_freq: true,
            core_parking_min: true,
            core_parking_max: true,
            core_parking_policies: true,
            perf_policies: true,
            perf_thresholds: true,
            perf_intervals: true,
            autonomous_cppc_enabled: Some(true),
            cppc_explanation: "Firmware manages processor performance with Windows EPP guidance."
                .into(),
        };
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
                hardware: HardwareInfo {
                    vendor: "AuthenticAMD".into(),
                    brand_name: "AMD Ryzen 5 6600H".into(),
                    family: RyzenFamily::Rembrandt,
                    raw_family: 0x19,
                    raw_model: 0x44,
                    stepping: 1,
                    physical_cores: 6,
                    logical_cores: 12,
                    is_amd: true,
                    topology: Some(CpuTopologyInfo {
                        physical_cores: 6,
                        logical_cores: 12,
                        smt_enabled: true,
                        package_count: 1,
                        numa_nodes: 1,
                        l3_cache_groups: 1,
                        primary_core_logical_ids: vec![0, 2, 4, 6, 8, 10],
                    }),
                    gpus: vec![GpuAdapterInfo {
                        name: "AMD Radeon 660M".into(),
                        vendor: GpuVendor::Amd,
                        is_discrete: false,
                        driver_version: Some("32.0.21013.1000".into()),
                    }],
                    gpu_pci_device_ids: vec![r"PCI\VEN_1002&DEV_1681".into()],
                    ..Default::default()
                },
                memory: MemoryDiagnostics {
                    installed_ram_mb: 16384,
                    usable_ram_mb: 15872,
                    available_ram_mb: 9344,
                    used_ram_mb: 6528,
                    memory_pressure_percent: 41.1,
                    uma_reserved_mb: Some(512),
                    technology: "DDR5".into(),
                    configured_speed_mts: Some(4800),
                    effective_transfer_mts: Some(4800),
                    populated_slots: 2,
                    total_slots: Some(2),
                    aggregate_bus_width_bits: Some(128),
                    theoretical_peak_gbps: Some(76.8),
                    topology_note: "Two 64-bit module interfaces populated.".into(),
                    bandwidth_limitation_note:
                        "The Radeon iGPU shares system memory bandwidth with the CPU.".into(),
                    modules: (0..2)
                        .map(|index| MemoryModuleInfo {
                            slot: format!("SODIMM {}", index + 1),
                            bank_label: format!("BANK {index}"),
                            manufacturer: "Micron".into(),
                            part_number: "MTC4C10163S1SC48BA1".into(),
                            capacity_bytes: 8 * 1024 * 1024 * 1024,
                            technology: "DDR5".into(),
                            configured_speed_mts: Some(4800),
                            rated_speed_mts: Some(4800),
                            data_width_bits: Some(64),
                            total_width_bits: Some(64),
                        })
                        .collect(),
                },
                cooling: CoolingStatus {
                    chassis: Some(ChassisInfo {
                        manufacturer: "Demo OEM".into(),
                        model: "6600H notebook".into(),
                        bios_version: "1.12".into(),
                    }),
                    explanation:
                        "The embedded controller manages cooling and exposes no fan controls."
                            .into(),
                    ..Default::default()
                },
                adlx: AdlxStatus {
                    available: true,
                    initialized: true,
                    dll_path: Some(r"C:\Windows\System32mdadlx64.dll".into()),
                    capabilities: AdlxCapabilities {
                        gpu_metrics: true,
                        gpu_usage: true,
                        gpu_clock: true,
                        gpu_temp: true,
                        gpu_power: true,
                        gpu_vram: true,
                        anti_lag: true,
                        radeon_chill: true,
                        image_sharpening: true,
                        ..Default::default()
                    },
                    gpu: Some(AdlxGpuState {
                        gpu_name: "AMD Radeon 660M".into(),
                        driver_version: Some("32.0.21013.1000".into()),
                        is_apu: true,
                        usage_percent: Some(48.0),
                        clock_mhz: Some(1375.0),
                        temp_c: Some(57.0),
                        power_w: Some(7.2),
                        vram_used_mb: Some(384.0),
                        settings_3d: Adlx3DSettings {
                            anti_lag: Some(false),
                            radeon_chill: Some(false),
                            image_sharpening: Some(false),
                            ..Default::default()
                        },
                        ..Default::default()
                    }),
                    unsupported_notes: vec![
                        "Direct GPU clock, VRAM and fan tuning are unavailable on this APU.".into(),
                    ],
                    ..Default::default()
                },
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
                    pm_table_telemetry: true,
                    epp: true,
                    perf_scaling_policies: true,
                    core_parking_policies: true,
                    adlx_available: true,
                    adlx_telemetry: true,
                    adlx_3d_settings: true,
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
            started_at_ms: None,
            autotune_baseline: None,
        };
        mock.capture();
        mock.state.adaptive_state = AdaptiveState {
            workload: WorkloadClass::Mixed,
            confidence: 0.87,
            decision_reason: "CPU demand and graphics activity are both moderate.".into(),
            current_adjustment: Some("OEM limits".into()),
            ..Default::default()
        };
        let finding = BottleneckDiagnostic {
            kind: BottleneckKind::GpuBottleneck,
            summary: "Integrated graphics was the busiest component during the last workload."
                .into(),
            supporting_measurements: vec![
                "GPU utilization reached 97% while CPU utilization stayed below 60%.".into(),
            ],
            observation_period_s: 30.0,
            suggested_action: "Lower render resolution or use a GPU-oriented adaptive strategy."
                .into(),
            ..Default::default()
        };
        mock.state.diagnostics = DiagnosticsSummary {
            primary: Some(finding.clone()),
            findings: vec![finding],
            updated_at_unix_ms: now_ms(),
            sample_count: 30,
        };
        mock.state.benchmark_history.push(mock_record(
            &mock.state,
            "demo-baseline",
            "Demo baseline",
            "game.exe",
            30,
            60.0,
            true,
        ));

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

    fn advance_capture(&mut self) {
        let Some(started) = self.started_at_ms else {
            return;
        };
        let elapsed = now_ms().saturating_sub(started) as f32 / 1000.0;
        let s = &mut self.state;
        if s.benchmark.phase == BenchmarkPhase::Running {
            let Some(config) = &s.benchmark.config else {
                return;
            };
            s.benchmark.elapsed_s = elapsed.min(config.duration_s as f32);
            s.benchmark.frames_captured = (s.benchmark.elapsed_s * 64.0) as u64;
            s.benchmark.live_fps = Some(64.0);
            if elapsed >= config.duration_s as f32 {
                let id = format!("demo-{started}");
                let mut record = mock_record(
                    s,
                    &id,
                    "Demo capture",
                    &config.target_exe,
                    config.duration_s,
                    64.0,
                    false,
                );
                record.metadata.notes.clone_from(&config.notes);
                s.benchmark_history.insert(0, record);
                s.benchmark.phase = BenchmarkPhase::Completed;
                s.benchmark.status_message = "Simulated capture complete".into();
                self.started_at_ms = None;
            }
        } else if s.autotune.phase == BenchmarkPhase::Running {
            let Some(config) = &s.autotune.config else {
                return;
            };
            let step = config.step_duration_s as f32;
            if elapsed >= step && s.autotune.baseline.is_none() {
                s.autotune.baseline = Some(mock_record(
                    s,
                    "autotune-baseline",
                    "AutoTune baseline",
                    &config.target_exe,
                    config.step_duration_s,
                    60.0,
                    false,
                ));
                s.autotune.current_step = 2;
                s.autotune.current_candidate_name = "Balanced candidate".into();
            }
            if elapsed >= step * 2.0 {
                let candidate = mock_record(
                    s,
                    "autotune-candidate",
                    "Balanced candidate",
                    &config.target_exe,
                    config.step_duration_s,
                    64.0,
                    false,
                );
                let delta = 100.0 * (64.0 / 60.0 - 1.0);
                let accepted = delta >= f64::from(config.min_improvement_pct);
                s.autotune.candidates = vec![AutoTuneCandidateResult {
                    index: 1,
                    name: candidate.label,
                    metrics: Some(candidate.metrics),
                    score: 64.0,
                    delta_vs_baseline_pct: delta,
                    accepted,
                    rejection_reason: (!accepted).then(|| "Below minimum improvement".into()),
                    tuning: TuningParams {
                        stapm_limit_mw: Some(28_000),
                        ..self.tuning.clone()
                    },
                    ..Default::default()
                }];
                s.autotune.best_candidate_index = accepted.then_some(1);
                s.autotune.phase = BenchmarkPhase::Completed;
                s.autotune.status_message = "Simulated search complete".into();
                self.started_at_ms = None;
            }
        }
    }

    fn execute(&mut self, req: IpcRequest) -> Result<IpcResponse, String> {
        use IpcRequest::*;
        if self.stopped {
            return Err("Mock core stopped".into());
        }
        self.advance_capture();
        let s = &mut self.state;
        let c = &mut s.config;
        let message = match req {
            GetStatus { include_telemetry } => {
                let mut status = s.clone();
                if include_telemetry && self.subscribed {
                    status.telemetry = Some(mock_telemetry(&s.power));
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
            SetAdvancedProcessorPower { ac, settings } => {
                let p = &mut s.power;
                macro_rules! update {
                    ($($key:ident: $ac:ident, $dc:ident);* $(;)?) => {
                        $(if let Some(value) = settings.$key {
                            if ac { p.$ac = Some(value); } else { p.$dc = Some(value); }
                        })*
                    };
                }
                update! {
                    boost_mode: ac_boost_mode, dc_boost_mode;
                    min_state: ac_min_state, dc_min_state;
                    max_state: ac_max_state, dc_max_state;
                    max_freq_mhz: ac_max_freq_mhz, dc_max_freq_mhz;
                    min_parked_cores_pct: ac_min_parked_cores_pct, dc_min_parked_cores_pct;
                    epp_percent: ac_epp_percent, dc_epp_percent;
                    perf_inc_policy: ac_perf_inc_policy, dc_perf_inc_policy;
                    perf_dec_policy: ac_perf_dec_policy, dc_perf_dec_policy;
                    perf_inc_threshold_pct: ac_perf_inc_threshold_pct, dc_perf_inc_threshold_pct;
                    perf_dec_threshold_pct: ac_perf_dec_threshold_pct, dc_perf_dec_threshold_pct;
                    perf_inc_time: ac_perf_inc_time, dc_perf_inc_time;
                    perf_dec_time: ac_perf_dec_time, dc_perf_dec_time;
                    max_parked_cores_pct: ac_max_parked_cores_pct, dc_max_parked_cores_pct;
                    core_parking_inc_policy: ac_core_parking_inc_policy, dc_core_parking_inc_policy;
                    core_parking_dec_policy: ac_core_parking_dec_policy, dc_core_parking_dec_policy;
                }
                "Processor settings updated"
            }
            SetBackgroundEfficiencyConfig { config } => {
                c.background_efficiency = config;
                "Background efficiency updated"
            }
            RunMemoryBenchmark => {
                s.last_memory_benchmark = Some(MemoryBandwidthResult {
                    measured_at_unix_ms: now_ms(),
                    buffer_size_mb: 256,
                    read_gbps: 50.6,
                    copy_gbps: 37.4,
                    duration_ms: 273,
                });
                "Simulated memory benchmark complete"
            }
            SetAdlx3DSettings { settings } => {
                let current = &mut s.adlx.gpu.as_mut().ok_or("No Radeon adapter")?.settings_3d;
                current.anti_lag = settings.anti_lag.or(current.anti_lag);
                current.radeon_chill = settings.radeon_chill.or(current.radeon_chill);
                current.chill_min_fps = settings.chill_min_fps.or(current.chill_min_fps);
                current.chill_max_fps = settings.chill_max_fps.or(current.chill_max_fps);
                current.sharpening_pct = settings.sharpening_pct.or(current.sharpening_pct);
                current.image_sharpening = settings.image_sharpening.or(current.image_sharpening);
                "Radeon settings updated"
            }
            StartBenchmark { config } => {
                if s.benchmark.phase == BenchmarkPhase::Running
                    || s.autotune.phase == BenchmarkPhase::Running
                {
                    return Err("A simulated capture is already running".into());
                }
                self.started_at_ms = Some(now_ms());
                s.benchmark = BenchmarkSessionState {
                    phase: BenchmarkPhase::Running,
                    config: Some(config),
                    status_message: "Simulating frame capture".into(),
                    ..Default::default()
                };
                "Simulated benchmark started"
            }
            CancelBenchmark => {
                if s.benchmark.phase != BenchmarkPhase::Running {
                    return Err("No benchmark is running".into());
                }
                s.benchmark.phase = BenchmarkPhase::Cancelled;
                s.benchmark.status_message = "Capture cancelled".into();
                self.started_at_ms = None;
                "Benchmark cancelled"
            }
            DeleteBenchmark { id } => {
                s.benchmark_history.retain(|record| record.id != id);
                "Benchmark deleted"
            }
            SetBenchmarkBaseline { id } => {
                if !s.benchmark_history.iter().any(|r| r.id == id) {
                    return Err("Benchmark is missing".into());
                }
                for record in &mut s.benchmark_history {
                    record.is_baseline = record.id == id;
                }
                "Baseline selected"
            }
            StartAutoTune { config } => {
                if s.benchmark.phase == BenchmarkPhase::Running
                    || s.autotune.phase == BenchmarkPhase::Running
                {
                    return Err("A simulated capture is already running".into());
                }
                self.autotune_baseline = Some((self.tuning.clone(), s.power.clone()));
                self.started_at_ms = Some(now_ms());
                s.autotune = AutoTuneState {
                    phase: BenchmarkPhase::Running,
                    config: Some(config),
                    current_step: 1,
                    total_steps: 2,
                    current_candidate_name: "Baseline".into(),
                    status_message: "Simulating AutoTune".into(),
                    candidates: vec![AutoTuneCandidateResult {
                        index: 1,
                        name: "Balanced candidate".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                };
                "Simulated AutoTune started"
            }
            CancelAutoTune => {
                if s.autotune.phase != BenchmarkPhase::Running {
                    return Err("AutoTune is inactive".into());
                }
                s.autotune.phase = BenchmarkPhase::Cancelled;
                s.autotune.status_message = "AutoTune cancelled".into();
                self.started_at_ms = None;
                "AutoTune cancelled"
            }
            ApplyAutoTuneBest { save_profile_name } => {
                let best = s
                    .autotune
                    .candidates
                    .iter()
                    .find(|candidate| Some(candidate.index) == s.autotune.best_candidate_index)
                    .ok_or("No recommendation is available")?;
                let tuning = best.tuning.clone();
                let power = best.windows_power.clone();
                let id = if let Some(name) = save_profile_name {
                    let id = unique_id(&c.profiles);
                    c.profiles.push(Profile {
                        id: id.clone(),
                        name,
                        tuning: tuning.clone(),
                        windows_power: power.clone(),
                        ..Default::default()
                    });
                    s.active_profile_id.clone_from(&id);
                    c.active_profile_id.clone_from(&id);
                    id
                } else {
                    s.active_profile_id.clone()
                };
                self.apply(id, tuning, power)?;
                "Recommendation applied"
            }
            RollbackAutoTune => {
                let (tuning, power) = self
                    .autotune_baseline
                    .clone()
                    .ok_or("No AutoTune baseline is available")?;
                let id = s.active_profile_id.clone();
                self.apply(id, tuning, WindowsPowerConfig::default())?;
                self.state.power = power;
                "AutoTune rolled back"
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

fn mock_record(
    s: &CoreStatusSnapshot,
    id: &str,
    label: &str,
    target: &str,
    seconds: u32,
    fps: f32,
    baseline: bool,
) -> BenchmarkRecord {
    let ms = 1000.0 / fps;
    BenchmarkRecord {
        id: id.into(),
        label: label.into(),
        is_baseline: baseline,
        metadata: BenchmarkMetadata {
            cpu_brand: s.hardware.brand_name.clone(),
            family: s.hardware.family,
            profile_id: s.active_profile_id.clone(),
            profile_name: s
                .config
                .profiles
                .iter()
                .find(|p| p.id == s.active_profile_id)
                .map(|p| p.name.clone())
                .unwrap_or_default(),
            ac_online: s.power.ac_online,
            capture_backend: BenchmarkCaptureBackend::Mock,
            target_exe: target.into(),
            duration_s: seconds,
            recorded_at_unix_ms: now_ms(),
            ..Default::default()
        },
        metrics: BenchmarkMetrics {
            frame_count: (seconds as f32 * fps) as u64,
            avg_fps: fps,
            low_1pct_fps: fps * 0.82,
            low_0_1pct_fps: Some(fps * 0.74),
            frametime_p50_ms: ms,
            frametime_p95_ms: ms * 1.10,
            frametime_p99_ms: ms * 1.22,
            frametime_stddev_ms: 1.5,
            stutter_count: 2,
            stutter_definition: "Simulated frames above twice the rolling median.".into(),
            avg_power_w: Some(26.4),
            peak_power_w: Some(35.2),
            avg_cpu_temp_c: Some(72.1),
            peak_cpu_temp_c: Some(77.0),
            avg_gpu_temp_c: Some(65.4),
            peak_gpu_temp_c: Some(69.2),
            fps_per_watt: Some(fps / 26.4),
            avg_gpu_busy_ms: Some(ms * 0.82),
            frametime_samples_ms: (0..180)
                .map(|i| ms + ((i * 37 % 19) as f32 - 9.0) * 0.21)
                .collect(),
        },
    }
}

fn mock_telemetry(power: &PowerState) -> TelemetrySnapshot {
    let timestamp = now_ms();
    let phase = ((timestamp % 60_000) as f32 / 5000.0).sin();
    TelemetrySnapshot {
        timestamp_unix_ms: timestamp,
        source: TelemetrySource::Mock,
        cpu_util_percent: 43.0 + phase * 12.0,
        tctl_temp_c: Some(68.0 + phase * 5.0),
        core_avg_clk_mhz: Some(3310.0 + phase * 350.0),
        core_max_clk_mhz: Some(4210.0 + phase * 150.0),
        socket_power_w: Some(24.0 + phase * 5.0),
        stapm_value_w: Some(23.0 + phase * 4.0),
        stapm_limit_w: Some(35.0),
        slow_value_w: Some(25.0 + phase * 4.0),
        slow_limit_w: Some(42.0),
        fast_value_w: Some(28.0 + phase * 6.0),
        fast_limit_w: Some(52.0),
        igpu_clk_mhz: Some(1375.0 + phase * 280.0),
        igpu_temp_c: Some(57.0 + phase * 5.0),
        igpu_util_percent: Some(50.0 + phase * 20.0),
        igpu_power_w: Some(7.2 + phase * 1.2),
        igpu_vram_used_mb: Some(384.0),
        ac_online: power.ac_online,
        battery_percent: power.battery_percent,
        battery_rate_mw: power.battery_rate_mw,
        tdc_vdd_a: Some(24.0),
        tdc_vdd_limit_a: Some(52.0),
        edc_vdd_a: Some(38.0),
        edc_vdd_limit_a: Some(70.0),
        per_core_util_percent: (0..12)
            .map(|i| 27.0 + (i % 5) as f32 * 11.0 + phase * 8.0)
            .collect(),
        per_core_clk_mhz: (0..12)
            .map(|i| 2850.0 + (i % 6) as f32 * 170.0 + phase * 190.0)
            .collect(),
        ..Default::default()
    }
}
