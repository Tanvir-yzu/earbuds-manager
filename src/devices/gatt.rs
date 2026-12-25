//! Standard GATT Device Information Service (0x180A) queries.
//!
//! Only devices that expose the service are reported; everything else is `None`.

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GattDeviceInfo {
    pub manufacturer: Option<String>,
    pub model: Option<String>,
    pub firmware_revision: Option<String>,
    pub hardware_revision: Option<String>,
}

impl GattDeviceInfo {
    pub fn is_empty(&self) -> bool {
        self.manufacturer.is_none()
            && self.model.is_none()
            && self.firmware_revision.is_none()
            && self.hardware_revision.is_none()
    }

    pub fn firmware_label(&self) -> String {
        self.firmware_revision
            .clone()
            .unwrap_or_else(|| "N/A".into())
    }

    pub fn hardware_label(&self) -> String {
        self.hardware_revision
            .clone()
            .unwrap_or_else(|| "N/A".into())
    }
}

/// Reads the standard GATT Device Information Service for a BLE address.
///
/// Returns `None` when the device cannot be reached over BLE, does not expose
/// the service, or all characteristics are empty.
#[cfg(windows)]
pub fn read_gatt_device_info(address: &str) -> Option<GattDeviceInfo> {
    use windows::Devices::Bluetooth::BluetoothLEDevice;
    use windows::Devices::Bluetooth::GenericAttributeProfile::{
        GattCharacteristicUuids, GattCommunicationStatus, GattServiceUuids,
    };

    let address_value = crate::battery::parse_bluetooth_address(address)?;
    let device = BluetoothLEDevice::FromBluetoothAddressAsync(address_value)
        .ok()?
        .get()
        .ok()?;
    let services = device
        .GetGattServicesForUuidAsync(GattServiceUuids::DeviceInformation().ok()?)
        .ok()?
        .get()
        .ok()?;
    if services.Status().ok()? != GattCommunicationStatus::Success {
        return None;
    }

    let mut info = GattDeviceInfo::default();
    for service in services.Services().ok()? {
        info.manufacturer = read_characteristic_string(
            &service,
            GattCharacteristicUuids::ManufacturerNameString().ok()?,
        );
        info.model = read_characteristic_string(
            &service,
            GattCharacteristicUuids::ModelNumberString().ok()?,
        );
        info.firmware_revision = read_characteristic_string(
            &service,
            GattCharacteristicUuids::FirmwareRevisionString().ok()?,
        );
        info.hardware_revision = read_characteristic_string(
            &service,
            GattCharacteristicUuids::HardwareRevisionString().ok()?,
        );
    }

    if info.is_empty() { None } else { Some(info) }
}

#[cfg(not(windows))]
pub fn read_gatt_device_info(_address: &str) -> Option<GattDeviceInfo> {
    None
}

#[cfg(windows)]
fn read_characteristic_string(
    service: &windows::Devices::Bluetooth::GenericAttributeProfile::GattDeviceService,
    uuid: windows::core::GUID,
) -> Option<String> {
    use windows::Devices::Bluetooth::GenericAttributeProfile::GattCommunicationStatus;
    use windows::Storage::Streams::{DataReader, IBuffer};

    let characteristics = service
        .GetCharacteristicsForUuidAsync(uuid)
        .ok()?
        .get()
        .ok()?;
    if characteristics.Status().ok()? != GattCommunicationStatus::Success {
        return None;
    }

    for characteristic in characteristics.Characteristics().ok()? {
        let read = characteristic.ReadValueAsync().ok()?.get().ok()?;
        if read.Status().ok()? != GattCommunicationStatus::Success {
            continue;
        }
        let Ok(buffer) = read.Value() else {
            continue;
        };
        let length = IBuffer::Length(&buffer).ok()? as usize;
        if length == 0 || length > 512 {
            continue;
        }
        let mut bytes = vec![0u8; length];
        let reader = DataReader::FromBuffer(&buffer).ok()?;
        reader.ReadBytes(&mut bytes).ok()?;
        let text = String::from_utf8_lossy(&bytes)
            .trim_matches(char::from(0))
            .trim()
            .to_string();
        if !text.is_empty() {
            return Some(text);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_info_uses_na_labels() {
        let info = GattDeviceInfo::default();
        assert!(info.is_empty());
        assert_eq!(info.firmware_label(), "N/A");
        assert_eq!(info.hardware_label(), "N/A");
    }

    #[test]
    fn non_empty_info_exposes_values() {
        let info = GattDeviceInfo {
            firmware_revision: Some("1.2.3".into()),
            ..Default::default()
        };
        assert!(!info.is_empty());
        assert_eq!(info.firmware_label(), "1.2.3");
        assert_eq!(info.hardware_label(), "N/A");
    }
}
