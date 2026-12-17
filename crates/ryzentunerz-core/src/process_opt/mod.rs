use ryzentunerz_common::{
    AppBoostOptions, BackgroundEfficiencyConfig, CpuAffinityPolicy, CpuTopologyInfo, ProcessQosMode,
};
use std::collections::BTreeMap;

#[cfg(windows)]
pub(crate) mod win32;

pub(crate) fn protected(pid: u32, exe: &str) -> bool {
    matches!(pid, 0 | 4)
        || pid == std::process::id()
        || [
            "system",
            "registry",
            "smss.exe",
            "csrss.exe",
            "wininit.exe",
            "winlogon.exe",
            "services.exe",
            "lsass.exe",
            "svchost.exe",
            "dwm.exe",
            "explorer.exe",
            "audiodg.exe",
            "msmpeng.exe",
            "securityhealthservice.exe",
            "fontdrvhost.exe",
            "sihost.exe",
            "taskhostw.exe",
            "ryzentunerz.exe",
            "ryzentunerz-ui.exe",
        ]
        .iter()
        .any(|name| exe.eq_ignore_ascii_case(name))
}

pub(crate) fn normalize(config: &mut BackgroundEfficiencyConfig) {
    for exe in &mut config.target_exes {
        *exe = exe.trim().to_ascii_lowercase();
    }
    config.target_exes.retain(|exe| {
        exe.ends_with(".exe")
            && exe.len() > 4
            && !exe.contains(['/', '\\', ':', '*', '?', '\0'])
            && !protected(u32::MAX, exe)
    });
    config.target_exes.sort_unstable();
    config.target_exes.dedup();
}

pub(crate) trait ProcessChange: Send {
    fn alive(&self) -> bool;
    fn restore(&mut self) -> Vec<String>;
}

pub(crate) fn wants_process_policy(options: &AppBoostOptions) -> bool {
    options.qos_mode != ProcessQosMode::Unchanged
        || options.affinity_policy != CpuAffinityPolicy::Unchanged
}

pub(crate) fn affinity_mask(
    options: &AppBoostOptions,
    topology: Option<&CpuTopologyInfo>,
    group: u16,
    allowed: u64,
) -> Option<u64> {
    let mask = match options.affinity_policy {
        CpuAffinityPolicy::Unchanged => return None,
        CpuAffinityPolicy::CustomMask => options.custom_affinity_mask?,
        CpuAffinityPolicy::PreferPhysicalCores => {
            let first = u32::from(group) * 64;
            topology?
                .primary_core_logical_ids
                .iter()
                .copied()
                .filter(|id| (first..first + 64).contains(id))
                .fold(0, |mask, id| mask | (1u64 << (id - first)))
        }
    } & allowed;
    (mask != 0).then_some(mask)
}

trait BackgroundPlatform: Send {
    fn foreground(&self) -> Option<u32>;
    fn processes(&self) -> Vec<(u32, String)>;
    fn apply(
        &self,
        pid: u32,
        expected: &str,
        below_normal: bool,
    ) -> Result<Box<dyn ProcessChange>, String>;
}

struct TrackedProcess {
    change: Box<dyn ProcessChange>,
    restore_pending: bool,
}

#[derive(Default)]
pub struct BackgroundEfficiencyManager {
    platform: Option<Box<dyn BackgroundPlatform>>,
    config: BackgroundEfficiencyConfig,
    changes: BTreeMap<u32, TrackedProcess>,
}

impl BackgroundEfficiencyManager {
    #[cfg(windows)]
    pub fn win32() -> Self {
        Self {
            platform: Some(Box::new(win32::Windows)),
            config: BackgroundEfficiencyConfig::default(),
            changes: BTreeMap::new(),
        }
    }

    pub fn reconcile(
        &mut self,
        config: &BackgroundEfficiencyConfig,
        reported_foreground: Option<u32>,
    ) -> Vec<String> {
        let mut warnings = Vec::new();
        if self.config != *config {
            warnings.extend(self.release());
            self.config = config.clone();
        }
        if !config.enabled {
            warnings.extend(self.release());
            return warnings;
        }
        let Some(platform) = &self.platform else {
            return warnings;
        };
        let foreground = platform.foreground();
        self.changes.retain(|pid, tracked| {
            if !tracked.change.alive() {
                return false;
            }
            if tracked.restore_pending
                || foreground.is_none()
                || Some(*pid) == foreground
                || Some(*pid) == reported_foreground
            {
                let failures = tracked.change.restore();
                tracked.restore_pending = !failures.is_empty();
                warnings.extend(failures);
                return tracked.restore_pending;
            }
            true
        });
        // Without a known foreground window, defer new changes.
        if foreground.is_none() || config.target_exes.is_empty() {
            return warnings;
        }
        for (pid, exe) in platform.processes() {
            if Some(pid) == foreground
                || Some(pid) == reported_foreground
                || protected(pid, &exe)
                || self.changes.contains_key(&pid)
                || !config
                    .target_exes
                    .iter()
                    .any(|target| exe.eq_ignore_ascii_case(target))
            {
                continue;
            }
            match platform.apply(pid, &exe, config.apply_below_normal_priority) {
                Ok(change) => {
                    self.changes.insert(
                        pid,
                        TrackedProcess {
                            change,
                            restore_pending: false,
                        },
                    );
                }
                Err(warning) => warnings.push(format!("{exe} ({pid}): {warning}")),
            }
        }
        warnings
    }

    pub fn release(&mut self) -> Vec<String> {
        let mut warnings = Vec::new();
        self.changes.retain(|_, tracked| {
            if !tracked.change.alive() {
                return false;
            }
            let failures = tracked.change.restore();
            tracked.restore_pending = !failures.is_empty();
            warnings.extend(failures);
            tracked.restore_pending
        });
        warnings
    }
}

impl Drop for BackgroundEfficiencyManager {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    type Policies = Arc<Mutex<BTreeMap<u32, (ProcessQosMode, bool)>>>;

    struct Mock {
        foreground: Arc<Mutex<Option<u32>>>,
        policies: Policies,
    }

    struct Change {
        pid: u32,
        old: Option<(ProcessQosMode, bool)>,
        policies: Policies,
    }

    impl ProcessChange for Change {
        fn alive(&self) -> bool {
            true
        }

        fn restore(&mut self) -> Vec<String> {
            let mut policies = self.policies.lock().unwrap();
            if let Some(old) = self.old.take() {
                policies.insert(self.pid, old);
            } else {
                policies.remove(&self.pid);
            }
            Vec::new()
        }
    }

    impl BackgroundPlatform for Mock {
        fn foreground(&self) -> Option<u32> {
            *self.foreground.lock().unwrap()
        }

        fn processes(&self) -> Vec<(u32, String)> {
            [
                (4, "editor.exe"),
                (23, "Editor.exe"),
                (25, "SVCHOST.EXE"),
                (29, "other.exe"),
            ]
            .into_iter()
            .map(|(pid, exe)| (pid, exe.into()))
            .collect()
        }

        fn apply(
            &self,
            pid: u32,
            _: &str,
            below_normal: bool,
        ) -> Result<Box<dyn ProcessChange>, String> {
            let old = self
                .policies
                .lock()
                .unwrap()
                .insert(pid, (ProcessQosMode::EcoQos, below_normal));
            Ok(Box::new(Change {
                pid,
                old,
                policies: self.policies.clone(),
            }))
        }
    }

    #[test]
    fn only_eligible_background_processes_and_full_rollback() {
        let foreground = Arc::new(Mutex::new(Some(1)));
        let original = BTreeMap::from([(23, (ProcessQosMode::HighQos, false))]);
        let policies = Arc::new(Mutex::new(original.clone()));
        let mut manager = BackgroundEfficiencyManager {
            platform: Some(Box::new(Mock {
                foreground: foreground.clone(),
                policies: policies.clone(),
            })),
            config: BackgroundEfficiencyConfig::default(),
            changes: BTreeMap::new(),
        };
        let mut cfg = BackgroundEfficiencyConfig {
            enabled: true,
            apply_below_normal_priority: true,
            target_exes: vec!["editor.exe".into(), "svchost.exe".into()],
        };
        manager.reconcile(&cfg, Some(1));
        assert_eq!(
            *policies.lock().unwrap(),
            BTreeMap::from([(23, (ProcessQosMode::EcoQos, true))])
        );
        *foreground.lock().unwrap() = Some(23);
        manager.reconcile(&cfg, Some(23));
        assert_eq!(*policies.lock().unwrap(), original);
        *foreground.lock().unwrap() = Some(1);
        manager.reconcile(&cfg, Some(1));
        cfg.apply_below_normal_priority = false;
        manager.reconcile(&cfg, Some(1));
        assert_eq!(
            policies.lock().unwrap().get(&23),
            Some(&(ProcessQosMode::EcoQos, false))
        );
        cfg.enabled = false;
        manager.reconcile(&cfg, Some(1));
        assert_eq!(*policies.lock().unwrap(), original);
        cfg.enabled = true;
        manager.reconcile(&cfg, Some(1));
        drop(manager);
        assert_eq!(*policies.lock().unwrap(), original);
    }

    #[test]
    fn physical_and_custom_masks_respect_topology_and_allowed_cpus() {
        let topology = CpuTopologyInfo {
            primary_core_logical_ids: vec![0, 2, 4, 65, 67],
            ..Default::default()
        };
        let mut options = AppBoostOptions {
            affinity_policy: CpuAffinityPolicy::PreferPhysicalCores,
            ..Default::default()
        };
        assert_eq!(
            affinity_mask(&options, Some(&topology), 0, 0b11100),
            Some(0b10100)
        );
        assert_eq!(
            affinity_mask(&options, Some(&topology), 1, !0),
            Some(0b1010)
        );
        assert_eq!(affinity_mask(&options, Some(&topology), 0, 0b10), None);
        options.affinity_policy = CpuAffinityPolicy::CustomMask;
        options.custom_affinity_mask = Some(0b1100);
        assert_eq!(affinity_mask(&options, None, 0, 0b0110), Some(0b0100));
    }
}
