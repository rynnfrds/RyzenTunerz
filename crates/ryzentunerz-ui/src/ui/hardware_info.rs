use super::*;

pub fn show(ui: &mut Ui, s: &CoreStatusSnapshot) {
    let h = &s.hardware;
    panel(ui, "Hardware readiness", |ui| {
        ui.horizontal_wrapped(|ui| {
            let backend_ready = s.backend.available && s.backend.kind != BackendKind::PowerOnly;
            status(
                ui,
                if s.is_mock {
                    "Mock Mode"
                } else if backend_ready {
                    "Tuning backend ready"
                } else if s.backend.kind == BackendKind::PowerOnly {
                    "Windows controls only"
                } else {
                    "Tuning backend unavailable"
                },
                if s.is_mock {
                    colors(ui).muted
                } else if backend_ready {
                    colors(ui).ok
                } else {
                    colors(ui).warning
                },
            );
            status(
                ui,
                if h.vendor == "Unknown" {
                    "CPU inventory unavailable"
                } else {
                    "CPU inventory ready"
                },
                if h.vendor == "Unknown" {
                    colors(ui).muted
                } else {
                    colors(ui).ok
                },
            );
            status(
                ui,
                if s.telemetry.is_some() {
                    "Live telemetry available"
                } else {
                    "Live telemetry unavailable"
                },
                if s.telemetry.is_some() {
                    colors(ui).ok
                } else {
                    colors(ui).muted
                },
            );
            let adlx_ready = s.adlx.initialized && s.adlx.gpu.is_some();
            status(
                ui,
                if adlx_ready {
                    "ADLX commands ready"
                } else {
                    "ADLX commands unavailable"
                },
                if adlx_ready {
                    colors(ui).ok
                } else {
                    colors(ui).muted
                },
            );
        });
        if !s.is_mock && !s.security.is_elevated {
            ui.weak("Administrator privileges may be required for hardware tuning and native ETW capture.");
        }
        if let Some(reason) = s.backend.degraded_reason.as_deref() {
            ui.colored_label(colors(ui).warning, reason);
        }
    });
    panel(ui, "Processor and topology", |ui| {
        if h.vendor == "Unknown" {
            ui.weak("CPU inventory unavailable");
            return;
        }
        ui.strong(&h.brand_name);
        ui.label(format!("{} / {}", h.vendor, h.family.display_name()));
        ui.monospace(format!(
            "CPUID family {:#x} / model {:#x} / stepping {}",
            h.raw_family, h.raw_model, h.stepping
        ));
        ui.monospace(format!(
            "{} physical / {} logical cores",
            h.physical_cores, h.logical_cores
        ));
        if let Some(t) = &h.topology {
            ui.monospace(format!(
                "SMT {} / {} packages / {} NUMA nodes / {} L3 groups",
                yes(t.smt_enabled),
                t.package_count,
                t.numa_nodes,
                t.l3_cache_groups
            ));
            ui.label("Primary logical CPU IDs");
            ui.monospace(format!("{:?}", t.primary_core_logical_ids));
        }
    });
    panel(ui, "Graphics adapters", |ui| {
        if h.gpus.is_empty() {
            ui.weak("Adapter inventory unavailable");
        }
        for (i, adapter) in h.gpus.iter().enumerate() {
            ui.strong(&adapter.name);
            let kind = if adapter.vendor == GpuVendor::Virtual {
                "Virtual"
            } else if adapter.is_discrete {
                "Discrete"
            } else {
                "Integrated"
            };
            ui.label(format!("{:?} / {kind}", adapter.vendor));
            ui.monospace(format!(
                "Driver {} / PCI {}",
                adapter.driver_version.as_deref().unwrap_or("Unavailable"),
                h.gpu_pci_device_ids
                    .get(i)
                    .map_or("Unavailable", String::as_str)
            ));
        }
        ui.label(format!("ADLX initialized / {}", yes(s.adlx.initialized)));
        super::gpu_tuning::adlx_dll_path(ui, &s.adlx);
    });
    panel(ui, "SMBIOS memory modules", |ui| {
        if s.memory.modules.is_empty() {
            ui.weak("Module inventory unavailable");
        }
        for module in &s.memory.modules {
            ui.strong(
                [module.slot.trim(), module.bank_label.trim()]
                    .into_iter()
                    .filter(|label| !label.is_empty())
                    .collect::<Vec<_>>()
                    .join(" / "),
            );
            ui.label(format!(
                "{} {} / {}",
                module.manufacturer, module.part_number, module.technology
            ));
            ui.monospace(format!(
                "{} MiB / Configured {} / Rated {} / Data width {}",
                module.capacity_bytes / 1_048_576,
                numeric(module.configured_speed_mts.map(f64::from), "MT/s"),
                numeric(module.rated_speed_mts.map(f64::from), "MT/s"),
                numeric(module.data_width_bits.map(f64::from), "bit")
            ));
        }
    });
    diagnostics::cooling(ui, &s.cooling);
    panel(ui, "Security and driver diagnostics", |ui| {
        let a = &s.security;
        ui.label(format!(
            "Elevated {} / HVCI {} / PawnIO installed {} / PawnIO running {}",
            yes(a.is_elevated),
            yes(a.hvci_enabled),
            yes(a.pawnio_installed),
            yes(a.pawnio_service_running)
        ));
        ui.label(format!(
            "Virtualization-based security / {}",
            match a.vbs_status {
                0 => "Off",
                1 => "Enabled",
                2 => "Running",
                _ => "Unavailable",
            }
        ));
        for (label, path) in [
            ("PawnIO", &a.pawnio_lib_path),
            ("RyzenAdj DLL", &a.ryzenadj_dll_found),
            ("RyzenAdj CLI", &a.ryzenadj_cli_found),
        ] {
            ui.label(format!(
                "{label} / {}",
                path.as_deref().unwrap_or("Unavailable")
            ));
        }
        for warning in &a.warnings {
            ui.colored_label(colors(ui).warning, warning);
        }
    });
    panel(ui, "Hardware capability matrix", |ui| {
        let c = &s.capabilities;
        let w = &s.power.windows_capabilities;
        compact_table(
            ui,
            "hardware_capabilities",
            &["Capability", "Status"],
            |ui| {
                for (label, supported) in [
                    ("Stapm limit", c.stapm_limit),
                    ("Fast limit", c.fast_limit),
                    ("Slow limit", c.slow_limit),
                    ("Tctl temp", c.tctl_temp),
                    ("Stapm time", c.stapm_time),
                    ("Slow time", c.slow_time),
                    ("Cpu boost mode", c.cpu_boost_mode),
                    ("Igpu clock", c.igpu_clock),
                    ("Vrm current limits", c.vrm_current_limits),
                    ("Skin temp limits", c.skin_temp_limits),
                    ("Igpu clock range", c.igpu_clock_range),
                    ("Fclk clock range", c.fclk_clock_range),
                    ("Curve optimizer all core", c.curve_optimizer_all_core),
                    ("Curve optimizer per core", c.curve_optimizer_per_core),
                    ("Pm table telemetry", c.pm_table_telemetry),
                    ("Power saving hint", c.power_saving_hint),
                    ("Max performance hint", c.max_performance_hint),
                    ("Windows power plan", c.windows_power_plan),
                    ("Windows power mode", c.windows_power_mode),
                    ("Epp", c.epp),
                    ("Perf scaling policies", c.perf_scaling_policies),
                    ("Core parking policies", c.core_parking_policies),
                    ("Adlx available", c.adlx_available),
                    ("Adlx telemetry", c.adlx_telemetry),
                    ("Adlx 3d settings", c.adlx_3d_settings),
                    ("Adlx gpu tuning", c.adlx_gpu_tuning),
                    ("Presentmon available", c.presentmon_available),
                    ("Etw capture available", c.etw_capture_available),
                    ("Fan telemetry", c.fan_telemetry),
                    ("Fan control", c.fan_control),
                    ("Windows Epp", w.epp),
                    ("Windows Boost mode", w.boost_mode),
                    ("Windows Min max state", w.min_max_state),
                    ("Windows Max freq", w.max_freq),
                    ("Windows Core parking min", w.core_parking_min),
                    ("Windows Core parking max", w.core_parking_max),
                    ("Windows Core parking policies", w.core_parking_policies),
                    ("Windows Perf policies", w.perf_policies),
                    ("Windows Perf thresholds", w.perf_thresholds),
                    ("Windows Perf intervals", w.perf_intervals),
                ] {
                    ui.label(label);
                    capability_badge(ui, supported);
                    ui.end_row();
                }
            },
        );
        for note in &c.notes {
            ui.weak(note);
        }
        ui.weak(&w.cppc_explanation);
    });
}
