use super::*;
use ryzentunerz_common::{
    CpuPowerHint, CpuTopologyInfo, GpuAdapterInfo, GpuTelemetrySource, GpuVendor, TelemetrySource,
};

pub struct MockHardwareBackend {
    oem: TuningParams,
    current: TuningParams,
    commands: Vec<TuningParamCommand>,
    telemetry: TelemetrySnapshot,
    pub reject_coall: bool,
    pub simulate_firmware_clamp_mw: Option<u32>,
    #[cfg(test)]
    pub(crate) next_write_error: Option<BackendError>,
    #[cfg(test)]
    pub(crate) simulate_firmware_clamp_ma: Option<u32>,
}

impl Default for MockHardwareBackend {
    fn default() -> Self {
        Self::with_oem_limits(TuningParams {
            stapm_limit_mw: Some(45_000),
            fast_limit_mw: Some(65_000),
            slow_limit_mw: Some(54_000),
            tctl_temp_c: Some(95),
            stapm_time_s: Some(275),
            slow_time_s: Some(5),
            ..Default::default()
        })
    }
}

impl MockHardwareBackend {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn hardware_info() -> HardwareInfo {
        HardwareInfo {
            vendor: "AuthenticAMD".into(),
            brand_name: "AMD Ryzen 5 6600H with Radeon Graphics".into(),
            family: RyzenFamily::Rembrandt,
            raw_family: 0x19,
            raw_model: 68,
            stepping: 1,
            logical_cores: 12,
            physical_cores: 6,
            is_amd: true,
            bios_if_ver: Some(7),
            has_dgpu: true,
            topology: Some(CpuTopologyInfo {
                physical_cores: 6,
                logical_cores: 12,
                smt_enabled: true,
                package_count: 1,
                numa_nodes: 1,
                l3_cache_groups: 1,
                primary_core_logical_ids: (0..12).step_by(2).collect(),
            }),
            gpu_pci_device_ids: vec![r"PCI\VEN_1002&DEV_1681".into()],
            gpus: vec![
                GpuAdapterInfo {
                    name: "AMD Radeon 660M".into(),
                    vendor: GpuVendor::Amd,
                    is_discrete: false,
                    driver_version: None,
                },
                GpuAdapterInfo {
                    name: "NVIDIA GeForce RTX 3050 Laptop GPU".into(),
                    vendor: GpuVendor::Nvidia,
                    is_discrete: true,
                    driver_version: None,
                },
            ],
        }
    }

    pub fn with_oem_limits(oem: TuningParams) -> Self {
        let mut backend = Self {
            current: oem.clone(),
            oem,
            commands: Vec::new(),
            reject_coall: false,
            simulate_firmware_clamp_mw: None,
            #[cfg(test)]
            next_write_error: None,
            #[cfg(test)]
            simulate_firmware_clamp_ma: None,
            telemetry: TelemetrySnapshot {
                source: TelemetrySource::Mock,
                gpu_telemetry_source: GpuTelemetrySource::Mock,
                battery_rate_mw: Some(14_000),
                ac_online: true,
                battery_percent: Some(90),
                tctl_temp_c: Some(42.),
                ..Default::default()
            },
        };
        backend.set_simulated_load(12., 5., 42.);
        backend.update();
        backend
    }

    pub fn applied_commands(&self) -> &[TuningParamCommand] {
        &self.commands
    }
    pub fn simulate_sleep_reset(&mut self) {
        self.current = self.oem.clone();
        self.update();
    }
    pub fn set_simulated_load(&mut self, cpu_pct: f32, dgpu_pct: f32, dgpu_temp_c: f32) {
        self.telemetry.cpu_util_percent = cpu_pct.clamp(0., 100.);
        self.telemetry.dgpu_util_percent = Some(dgpu_pct.clamp(0., 100.));
        self.telemetry.dgpu_temp_c = Some(dgpu_temp_c.clamp(0., 120.));
    }

    fn update(&mut self) {
        let t = &mut self.telemetry;
        let watts = |v: u32| v as f32 / 1000.;
        t.stapm_limit_w = self.current.stapm_limit_mw.map(watts);
        t.slow_limit_w = self.current.slow_limit_mw.map(watts);
        t.fast_limit_w = self.current.fast_limit_mw.map(watts);
        let load = t.cpu_util_percent / 100.;
        let sustained = t.stapm_limit_w.unwrap_or(45.);
        let demand = 3. + 55. * load;
        let power = demand
            .min(sustained)
            .min(t.slow_limit_w.unwrap_or(54.))
            .min(t.fast_limit_w.unwrap_or(65.));
        let target = 33. + power * 1.15 + t.dgpu_util_percent.unwrap_or_default() * 0.08;
        let temp = t.tctl_temp_c.unwrap_or(42.);
        t.tctl_temp_c = Some(
            (temp + (target - temp) * 0.35).min(self.current.tctl_temp_c.unwrap_or(95) as f32),
        );
        t.socket_power_w = Some(power);
        t.stapm_value_w = Some(power);
        t.fast_value_w = Some(power);
        t.slow_value_w = Some(power);
        t.soc_power_w = Some(1.5 + load * 3.);
        let clock = 700. + 3500. * load * (power / demand).sqrt();
        t.core_avg_clk_mhz = Some(clock);
        t.core_max_clk_mhz = Some((clock + 700.).min(4500.));
        t.igpu_clk_mhz = Some(
            self.current
                .igpu_clock_mhz
                .map_or(400. + load * 550., |v| v as f32),
        );
        t.igpu_temp_c = t.tctl_temp_c.map(|c| c - 5.);
        t.per_core_util_percent = (0..12)
            .map(|core| (t.cpu_util_percent + (core as f32 - 5.5) * 2.).clamp(0., 100.))
            .collect();
        t.per_core_clk_mhz = (0..6).map(|core| clock + core as f32 * 25.).collect();
        t.igpu_util_percent = Some(3. + load * 34.);
        t.igpu_power_w = Some(0.8 + load * 6.);
        t.tdc_vdd_a = Some(power * 0.9);
        t.tdc_vdd_limit_a = Some(self.current.vrm_current_ma.map_or(65., watts));
        t.edc_vdd_a = Some(power * 1.2);
        t.edc_vdd_limit_a = Some(self.current.vrmmax_current_ma.map_or(90., watts));
        t.tdc_soc_a = Some(2. + load * 8.);
        t.tdc_soc_limit_a = Some(self.current.vrmsoc_current_ma.map_or(20., watts));
        t.edc_soc_a = Some(3. + load * 10.);
        t.edc_soc_limit_a = Some(self.current.vrmsocmax_current_ma.map_or(30., watts));
        let used_mb = 4_096 + (load * 5_120.) as u64;
        t.memory_used_mb = Some(used_mb);
        t.memory_available_mb = Some(16_384 - used_mb);
        t.memory_pressure_percent = Some(used_mb as f32 * 100. / 16_384.);
    }
}

impl HardwareBackend for MockHardwareBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Mock
    }
    fn status(&self) -> BackendStatus {
        BackendStatus {
            kind: self.kind(),
            available: true,
            pm_table_ready: true,
            table_version: Some(0x00400005),
            ..Default::default()
        }
    }
    fn family(&self) -> RyzenFamily {
        RyzenFamily::Rembrandt
    }
    fn bios_if_ver(&self) -> Option<i32> {
        Some(7)
    }
    fn refresh_table(&mut self) -> Result<(), BackendError> {
        self.update();
        Ok(())
    }
    fn read_pm_telemetry(&self) -> Result<BackendTelemetryReadout, BackendError> {
        Ok(BackendTelemetryReadout {
            telemetry: self.telemetry.clone(),
            limits: self.current.clone(),
        })
    }
    fn apply_param(&mut self, cmd: TuningParamCommand) -> Result<(), BackendError> {
        use TuningParamCommand::*;
        #[cfg(test)]
        if let Some(error) = self.next_write_error.take() {
            return Err(error);
        }
        let cap = |v: u32| Some(v.min(self.simulate_firmware_clamp_mw.unwrap_or(u32::MAX)));
        let vrm = |v: u32| {
            #[cfg(test)]
            let v = v.min(self.simulate_firmware_clamp_ma.unwrap_or(u32::MAX));
            Some(v)
        };
        match cmd {
            StapmLimitMw(v) => self.current.stapm_limit_mw = cap(v),
            SlowLimitMw(v) => self.current.slow_limit_mw = cap(v),
            FastLimitMw(v) => self.current.fast_limit_mw = cap(v),
            TctlTempC(v) => self.current.tctl_temp_c = Some(v),
            StapmTimeS(v) => self.current.stapm_time_s = Some(v),
            SlowTimeS(v) => self.current.slow_time_s = Some(v),
            VrmCurrentMa(v) => self.current.vrm_current_ma = vrm(v),
            VrmMaxCurrentMa(v) => self.current.vrmmax_current_ma = vrm(v),
            VrmSocCurrentMa(v) => self.current.vrmsoc_current_ma = vrm(v),
            VrmSocMaxCurrentMa(v) => self.current.vrmsocmax_current_ma = vrm(v),
            ApuSkinTempC(v) => self.current.apu_skin_temp_c = Some(v),
            DgpuSkinTempC(v) => self.current.dgpu_skin_temp_c = Some(v),
            MinGfxClkMhz(v) => self.current.min_gfxclk_mhz = Some(v),
            MaxGfxClkMhz(v) => self.current.max_gfxclk_mhz = Some(v),
            MinFclkMhz(v) => self.current.min_fclk_mhz = Some(v),
            MaxFclkMhz(v) => self.current.max_fclk_mhz = Some(v),
            GfxClkMhz(v) => self.current.igpu_clock_mhz = Some(v),
            CoAllCoreEncoded(v) => {
                if self.reject_coall || !(v == 0 || (0xfffe2..=0xfffff).contains(&v)) {
                    return Err(BackendError::SmuRejected);
                }
                self.current.co_all_core = Some(if v == 0 { 0 } else { v as i32 - 0x100000 });
            }
            PowerSaving => self.current.cpu_boost_hint = Some(CpuPowerHint::PowerSaving),
            MaxPerformance => self.current.cpu_boost_hint = Some(CpuPowerHint::MaxPerformance),
        }
        self.commands.push(cmd);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_vrm_skin_and_clock_commands() {
        use TuningParamCommand::*;
        let mut mock = MockHardwareBackend::new();
        let mut expected = mock.read_current_limits().unwrap();
        let commands = [
            VrmCurrentMa(30000),
            VrmMaxCurrentMa(50000),
            VrmSocCurrentMa(15000),
            VrmSocMaxCurrentMa(20000),
            ApuSkinTempC(45),
            DgpuSkinTempC(45),
            MinGfxClkMhz(400),
            MaxGfxClkMhz(1500),
            MinFclkMhz(400),
            MaxFclkMhz(1200),
        ];
        for cmd in commands {
            mock.apply_param(cmd).unwrap();
        }
        expected.vrm_current_ma = Some(30000);
        expected.vrmmax_current_ma = Some(50000);
        expected.vrmsoc_current_ma = Some(15000);
        expected.vrmsocmax_current_ma = Some(20000);
        expected.apu_skin_temp_c = Some(45);
        expected.dgpu_skin_temp_c = Some(45);
        expected.min_gfxclk_mhz = Some(400);
        expected.max_gfxclk_mhz = Some(1500);
        expected.min_fclk_mhz = Some(400);
        expected.max_fclk_mhz = Some(1200);
        assert_eq!(mock.read_current_limits().unwrap(), expected);
        assert_eq!(mock.applied_commands(), commands);
    }
    #[test]
    fn mock_selection_precedes_discovery() {
        let backend = create_backend(true, &HardwareInfo::default(), &SecurityStatus::default());
        assert_eq!(backend.kind(), BackendKind::Mock);
        assert_eq!(backend.family(), RyzenFamily::Rembrandt);
        assert_eq!(
            backend.read_current_limits().unwrap().fast_limit_mw,
            Some(65000)
        );
    }
    #[test]
    fn simulated_heat_and_power_follow_load() {
        let mut b = MockHardwareBackend::default();
        let idle = b.read_pm_telemetry().unwrap().telemetry;
        b.set_simulated_load(100., 85., 70.);
        b.refresh_table().unwrap();
        let hot = b.read_pm_telemetry().unwrap().telemetry;
        assert!(hot.tctl_temp_c > idle.tctl_temp_c);
        assert_eq!(hot.socket_power_w, Some(45.));
        assert_eq!(hot.dgpu_temp_c, Some(70.));
        assert!(b.applied_commands().is_empty());
    }
}
