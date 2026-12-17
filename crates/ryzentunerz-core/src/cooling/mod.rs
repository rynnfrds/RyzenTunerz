use crate::hardware::smbios;
use ryzentunerz_common::{ChassisInfo, CoolingStatus};

pub fn inspect(raw: &[u8]) -> CoolingStatus {
    let mut chassis = ChassisInfo::default();
    for record in smbios::records(raw) {
        match record.fields[0] {
            0 => chassis.bios_version = record.string(5),
            1 => {
                chassis.manufacturer = record.string(4);
                chassis.model = record.string(5);
            }
            _ => {}
        }
    }
    CoolingStatus {
        chassis: (chassis != ChassisInfo::default()).then_some(chassis),
        explanation: "Cooling is managed by OEM firmware. This system has no verified fan RPM monitoring or fan control interface in RyzenTunerz.".into(),
        ..Default::default()
    }
}

pub(crate) fn enrich_adlx(cooling: &mut CoolingStatus, status: &ryzentunerz_common::AdlxStatus) {
    let rpm = status.gpu.as_ref().and_then(|gpu| gpu.fan_rpm);
    cooling.fan_rpm = rpm;
    cooling.fan_telemetry_supported = rpm.is_some();
    cooling.fan_telemetry_source = rpm.map(|_| "AMD ADLX GPU fan".into());
    cooling.fan_control_supported = status.capabilities.fan_control;
    cooling.explanation = match (rpm.is_some(), cooling.fan_control_supported) {
        (true, true) => "AMD ADLX reports GPU fan RPM and manual GPU fan control capability.",
        (true, false) => "AMD ADLX reports GPU fan RPM. OEM firmware manages the fan.",
        (false, true) => "AMD ADLX reports manual GPU fan control capability. GPU fan RPM is unavailable.",
        (false, false) => "Cooling is managed by OEM firmware. No verified fan RPM or control interface is available.",
    }.into();
}
