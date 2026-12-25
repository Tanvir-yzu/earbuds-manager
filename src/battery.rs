/// Battery level reported by a Bluetooth device (0..=100).
#[derive(Clone, Copy, Debug)]
pub struct BatteryInfo {
    pub level: u8,
}

/// Reads a real battery level for the given Bluetooth address ("AA:BB:CC:DD:EE:FF").
///
/// Tries the Windows association endpoint battery property first (the value shown in
/// Windows Settings), then falls back to the standard GATT Battery Service (0x180F).
/// Returns `None` when the device does not report battery to Windows.
pub fn read_battery(address: &str) -> Option<BatteryInfo> {
    #[cfg(windows)]
    {
        read_windows_aep_battery(address)
            .or_else(|| parse_bluetooth_address(address).and_then(read_gatt_battery))
            .map(|level| BatteryInfo { level })
    }
    #[cfg(not(windows))]
    {
        let _ = address;
        None
    }
}

#[cfg(windows)]
fn parse_bluetooth_address(address: &str) -> Option<u64> {
    let hex: String = address.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() != 12 {
        return None;
    }
    u64::from_str_radix(&hex, 16).ok()
}

#[cfg(windows)]
fn property_as_u8(value: &windows::core::IInspectable) -> Option<u8> {
    use windows::core::Interface;
    use windows::Foundation::IPropertyValue;

    let property = value.cast::<IPropertyValue>().ok()?;
    property
        .GetUInt8()
        .ok()
        .or_else(|| property.GetInt32().ok().and_then(|v| u8::try_from(v).ok()))
}

#[cfg(windows)]
fn property_as_string(value: &windows::core::IInspectable) -> Option<String> {
    use windows::core::Interface;
    use windows::Foundation::IPropertyValue;

    let property = value.cast::<IPropertyValue>().ok()?;
    property.GetString().ok().map(|s| s.to_string_lossy())
}

/// Reads `System.Devices.BatteryLife` from the Windows association endpoint.
#[cfg(windows)]
fn read_windows_aep_battery(address: &str) -> Option<u8> {
    use windows::core::HSTRING;
    use windows::Devices::Bluetooth::BluetoothDevice;
    use windows::Devices::Enumeration::DeviceInformation;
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

        if is_target {
            if let Some(level) = level.filter(|v| *v <= 100) {
                return Some(level);
            }
        }
    }
    None
}

/// Reads the standard GATT Battery Service (0x180F) / Battery Level characteristic (0x2A19).
#[cfg(windows)]
fn read_gatt_battery(address: u64) -> Option<u8> {
    use windows::Devices::Bluetooth::GenericAttributeProfile::{
        GattCharacteristicUuids, GattCommunicationStatus, GattServiceUuids,
    };
    use windows::Devices::Bluetooth::BluetoothLEDevice;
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
            if let Ok(level) = reader.ReadByte() {
                if level <= 100 {
                    return Some(level);
                }
            }
        }
    }
    None
}
