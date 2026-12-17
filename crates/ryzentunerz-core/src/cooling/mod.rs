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
