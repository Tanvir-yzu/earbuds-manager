//! Real battery reporting with explicit N/A semantics.
//!
//! Sources:
//! 1. Windows association endpoint property `System.Devices.BatteryLife` (the
//!    value Windows Settings uses when a device reports battery to Windows).
//! 2. Standard GATT Battery Service (0x180F) / Battery Level (0x2A19).
//!
//! Per-component values (left / right / charging case) are only populated when
//! a device/protocol exposes them; otherwise they remain `None` and are shown
//! as "N/A". No values are ever synthesized.

use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatterySource {
    WindowsAep,
    Gatt,
    None,
}

impl BatterySource {
    pub fn label(self) -> &'static str {
        match self {
            Self::WindowsAep => "Windows Bluetooth",
            Self::Gatt => "GATT Battery Service",
            Self::None => "N/A",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BatteryReport {
    pub overall: Option<u8>,
    pub left: Option<u8>,
    pub right: Option<u8>,
    pub case: Option<u8>,
    pub source: BatterySource,
}

impl BatteryReport {
    pub fn unavailable() -> Self {
        Self {
            overall: None,
            left: None,
            right: None,
            case: None,
            source: BatterySource::None,
        }
    }

    pub fn from_overall(level: u8, source: BatterySource) -> Self {
        if level > 100 {
            return Self::unavailable();
        }
        Self {
            overall: Some(level),
            left: None,
            right: None,
            case: None,
            source,
        }
    }

    pub fn is_available(&self) -> bool {
        self.overall.is_some() || self.left.is_some() || self.right.is_some() || self.case.is_some()
    }

    pub fn overall_label(&self) -> String {
        percent_label(self.overall)
    }

    pub fn left_label(&self) -> String {
        percent_label(self.left)
    }

    pub fn right_label(&self) -> String {
        percent_label(self.right)
    }

    pub fn case_label(&self) -> String {
        percent_label(self.case)
    }

    /// Lowest reported component (or overall) used for low-battery alerts.
    pub fn lowest_level(&self) -> Option<u8> {
        [self.overall, self.left, self.right, self.case]
            .into_iter()
            .flatten()
            .min()
    }

    pub fn is_low(&self, threshold: u8) -> bool {
        self.lowest_level().is_some_and(|level| level <= threshold)
    }
}

pub fn percent_label(value: Option<u8>) -> String {
    match value {
        Some(value) => format!("{value}%"),
        None => "N/A".to_string(),
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CachedBattery {
    pub report: BatteryReport,
    pub fetched_at: Instant,
}

impl CachedBattery {
    pub fn new(report: BatteryReport, fetched_at: Instant) -> Self {
        Self { report, fetched_at }
    }

    pub fn is_stale(&self, max_age: Duration) -> bool {
        self.fetched_at.elapsed() >= max_age
    }
}

/// Reads a real battery report for the given Bluetooth address ("AA:BB:CC:DD:EE:FF").
pub fn read_battery(address: &str) -> BatteryReport {
    #[cfg(windows)]
    {
        if let Some(level) = read_windows_aep_battery(address) {
            return BatteryReport::from_overall(level, BatterySource::WindowsAep);
        }
        if let Some(address_value) = parse_bluetooth_address(address)
            && let Some(level) = read_gatt_battery(address_value)
        {
            return BatteryReport::from_overall(level, BatterySource::Gatt);
        }
        BatteryReport::unavailable()
    }
    #[cfg(not(windows))]
    {
        let _ = address;
        BatteryReport::unavailable()
    }
}

pub(crate) fn parse_bluetooth_address(address: &str) -> Option<u64> {
    let hex: String = address.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() != 12 {
        return None;
    }
    u64::from_str_radix(&hex, 16).ok()
}

#[cfg(windows)]
fn property_as_u8(value: &windows::core::IInspectable) -> Option<u8> {
    use windows::Foundation::IPropertyValue;
    use windows::core::Interface;

    let property = value.cast::<IPropertyValue>().ok()?;
    property
        .GetUInt8()
        .ok()
        .or_else(|| property.GetInt32().ok().and_then(|v| u8::try_from(v).ok()))
}

#[cfg(windows)]
fn property_as_string(value: &windows::core::IInspectable) -> Option<String> {
    use windows::Foundation::IPropertyValue;
    use windows::core::Interface;

    let property = value.cast::<IPropertyValue>().ok()?;
    property.GetString().ok().map(|s| s.to_string_lossy())
}

/// Reads `System.Devices.BatteryLife` from the Windows association endpoint.
#[cfg(windows)]
fn read_windows_aep_battery(address: &str) -> Option<u8> {
    use windows::Devices::Bluetooth::BluetoothDevice;
    use windows::Devices::Enumeration::DeviceInformation;
    use windows::core::HSTRING;
    use windows_collections::IIterable;

    let selector = BluetoothDevice::GetDeviceSelector().ok()?;
    let extra: IIterable<HSTRING> = vec![
        HSTRING::from("System.Devices.Aep.DeviceAddress"),
        HSTRING::from("System.Devices.BatteryLife"),
    ]
    .into();
    let infos = DeviceInformation::FindAllAsyncAqsFilterAndAdditionalProperties(&selector, &extra)
        .ok()?
        .get()
        .ok()?;
    let wanted = address.replace(':', "").to_lowercase();

    for info in &infos {
        let Ok(properties) = info.Properties() else {
            continue;
        };

        let mut is_target = false;
        let mut level = None;
        for pair in &properties {
            let (Ok(key), Ok(value)) = (pair.Key(), pair.Value()) else {
                continue;
            };
            match key.to_string_lossy().as_str() {
                "System.Devices.Aep.DeviceAddress" => {
                    if let Some(found) = property_as_string(&value) {
                        is_target = found.replace(':', "").eq_ignore_ascii_case(&wanted);
                    }
                }
                "System.Devices.BatteryLife" => level = property_as_u8(&value),
                _ => {}
            }
        }

        if is_target && let Some(level) = level.filter(|v| *v <= 100) {
            return Some(level);
        }
    }
    None
}

/// Reads the standard GATT Battery Service (0x180F) / Battery Level characteristic (0x2A19).
#[cfg(windows)]
fn read_gatt_battery(address: u64) -> Option<u8> {
    use windows::Devices::Bluetooth::BluetoothLEDevice;
    use windows::Devices::Bluetooth::GenericAttributeProfile::{
        GattCharacteristicUuids, GattCommunicationStatus, GattServiceUuids,
    };
    use windows::Storage::Streams::DataReader;

    let device = BluetoothLEDevice::FromBluetoothAddressAsync(address)
        .ok()?
        .get()
        .ok()?;
    let services = device
        .GetGattServicesForUuidAsync(GattServiceUuids::Battery().ok()?)
        .ok()?
        .get()
        .ok()?;
    if services.Status().ok()? != GattCommunicationStatus::Success {
        return None;
    }

    for service in services.Services().ok()? {
        let characteristics = service
            .GetCharacteristicsForUuidAsync(GattCharacteristicUuids::BatteryLevel().ok()?)
            .ok()?
            .get()
            .ok()?;
        if characteristics.Status().ok()? != GattCommunicationStatus::Success {
            continue;
        }

        for characteristic in characteristics.Characteristics().ok()? {
            let read = characteristic.ReadValueAsync().ok()?.get().ok()?;
            if read.Status().ok()? != GattCommunicationStatus::Success {
                continue;
            }
            let Ok(buffer) = read.Value() else {
                continue;
            };
            let Ok(reader) = DataReader::FromBuffer(&buffer) else {
                continue;
            };
            if let Ok(level) = reader.ReadByte()
                && level <= 100
            {
                return Some(level);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_report_uses_na_labels() {
        let report = BatteryReport::unavailable();
        assert!(!report.is_available());
        assert_eq!(report.overall_label(), "N/A");
        assert_eq!(report.left_label(), "N/A");
        assert_eq!(report.right_label(), "N/A");
        assert_eq!(report.case_label(), "N/A");
        assert_eq!(report.source.label(), "N/A");
    }

    #[test]
    fn invalid_percentages_are_rejected() {
        let report = BatteryReport::from_overall(101, BatterySource::Gatt);
        assert!(!report.is_available());
    }

    #[test]
    fn overall_report_keeps_component_values_unknown() {
        let report = BatteryReport::from_overall(85, BatterySource::WindowsAep);
        assert_eq!(report.overall_label(), "85%");
        assert_eq!(report.left_label(), "N/A");
        assert_eq!(report.right_label(), "N/A");
        assert_eq!(report.case_label(), "N/A");
        assert_eq!(report.source.label(), "Windows Bluetooth");
    }

    #[test]
    fn low_battery_detection_uses_lowest_reported_value() {
        let report = BatteryReport {
            overall: Some(80),
            left: Some(15),
            right: Some(70),
            case: None,
            source: BatterySource::Gatt,
        };
        assert!(report.is_low(20));
        assert!(!report.is_low(10));
        assert_eq!(report.lowest_level(), Some(15));
    }

    #[test]
    fn cache_entries_report_staleness() {
        let fresh = CachedBattery::new(BatteryReport::unavailable(), Instant::now());
        assert!(!fresh.is_stale(Duration::from_secs(60)));
        let old = CachedBattery::new(
            BatteryReport::unavailable(),
            Instant::now() - Duration::from_secs(120),
        );
        assert!(old.is_stale(Duration::from_secs(60)));
    }

    #[test]
    fn parses_mac_address() {
        assert_eq!(
            parse_bluetooth_address("84:AC:60:FD:57:52"),
            Some(0x84AC60FD5752)
        );
        assert_eq!(parse_bluetooth_address("invalid"), None);
    }
}
