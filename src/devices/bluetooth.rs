use anyhow::{Context, Result};
use btleplug::api::{Central, Manager as _, Peripheral as _, ScanFilter};
use btleplug::platform::Manager;
use std::collections::HashMap;
use std::time::Duration;
use tokio::time::sleep;

use super::model::EarbudDevice;

pub const BLE_SCAN_DURATION: Duration = Duration::from_secs(8);

pub struct ScanOutcome {
    pub devices: Vec<EarbudDevice>,
    pub warnings: Vec<String>,
}

/// Scans nearby BLE advertisements and independently enumerates the Bluetooth
/// audio devices Windows already knows about (paired / connected).
///
/// BLE and Windows Classic enumeration run as independent sources: if one
/// fails, the other source's results are still returned together with a
/// warning describing the failed source.
pub async fn scan_bluetooth_devices() -> Result<ScanOutcome> {
    let mut warnings = Vec::new();

    let ble_devices = match try_scan_ble_advertisements().await {
        Ok(devices) => devices,
        Err(error) => {
            let message = format!("BLE scan failed: {error:#}");
            crate::logging::warn("bluetooth", &message);
            warnings.push(message);
            Vec::new()
        }
    };

    #[cfg(windows)]
    let windows_devices = match scan_windows_bluetooth_devices() {
        Ok(devices) => devices,
        Err(error) => {
            let message = format!("Windows Bluetooth enumeration failed: {error:#}");
            crate::logging::warn("bluetooth", &message);
            warnings.push(message);
            Vec::new()
        }
    };
    #[cfg(not(windows))]
    let windows_devices: Vec<EarbudDevice> = Vec::new();

    if ble_devices.is_empty() && windows_devices.is_empty() && !warnings.is_empty() {
        anyhow::bail!("{}", warnings.join(" | "));
    }

    Ok(ScanOutcome {
        devices: merge_devices(ble_devices, windows_devices),
        warnings,
    })
}

async fn try_scan_ble_advertisements() -> Result<Vec<EarbudDevice>> {
    let manager = Manager::new()
        .await
        .context("Could not initialize Bluetooth manager")?;
    let adapters = manager
        .adapters()
        .await
        .context("Could not list Bluetooth adapters")?;
    let adapter = adapters.into_iter().next().context(
        "No Bluetooth adapter found. Check that Bluetooth is enabled and its Windows driver is installed.",
    )?;

    adapter.start_scan(ScanFilter::default()).await.context(
        "Could not start BLE scan. Check Windows Bluetooth permissions and adapter state",
    )?;
    sleep(BLE_SCAN_DURATION).await;
    let _ = adapter.stop_scan().await;

    let peripherals = adapter
        .peripherals()
        .await
        .context("Could not read discovered BLE devices")?;
    let mut devices = Vec::new();

    for peripheral in peripherals {
        let properties = match peripheral.properties().await {
            Ok(Some(properties)) => properties,
            _ => continue,
        };
        let address = properties.address.to_string();
        let name = properties
            .local_name
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "Unknown BLE device".to_string());
        devices.push(EarbudDevice::from_ble(name, address, properties.rssi));
    }

    Ok(devices)
}

/// Merges BLE advertisement entries with Windows Bluetooth entries.
///
/// Entries are deduplicated by normalized MAC address; Windows data wins
/// because it carries real connection/pairing state, but BLE signal strength is
/// kept when Windows does not report it. Connected devices sort first, then by
/// name and address for deterministic ordering.
pub fn merge_devices(ble: Vec<EarbudDevice>, windows: Vec<EarbudDevice>) -> Vec<EarbudDevice> {
    let mut found: HashMap<String, EarbudDevice> = HashMap::new();

    for device in ble {
        let key = normalize_address(&device.address);
        if key.is_empty() {
            continue;
        }
        found.insert(key, device);
    }

    for mut device in windows {
        let key = normalize_address(&device.address);
        if key.is_empty() {
            continue;
        }
        if let Some(ble_entry) = found.get(&key)
            && device.rssi.is_none()
        {
            device.rssi = ble_entry.rssi;
        }
        found.insert(key, device);
    }

    let mut devices: Vec<_> = found.into_values().collect();
    devices.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.address.cmp(&b.address))
    });
    devices
}

fn normalize_address(address: &str) -> String {
    address
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .collect::<String>()
        .to_uppercase()
}

/// Enumerates Bluetooth audio devices known to Windows, with real connection
/// and pairing state. Runs without starting a BLE scan, so it is safe to use
/// for periodic status refresh.
#[cfg(windows)]
pub fn scan_windows_bluetooth_devices() -> Result<Vec<EarbudDevice>> {
    use windows::Devices::Bluetooth::{
        BluetoothConnectionStatus, BluetoothDevice, BluetoothMajorClass,
    };
    use windows::Devices::Enumeration::DeviceInformation;

    let selector = BluetoothDevice::GetDeviceSelector()
        .context("Could not build the Windows Bluetooth device selector")?;
    let infos = DeviceInformation::FindAllAsyncAqsFilter(&selector)
        .context("Could not start Windows Bluetooth device enumeration")?
        .get()
        .context("Windows Bluetooth device enumeration failed")?;

    let mut devices = Vec::new();
    for info in &infos {
        let name = info
            .Name()
            .map(|value| value.to_string_lossy())
            .unwrap_or_default();
        if name.trim().is_empty() {
            continue;
        }

        let Ok(id) = info.Id() else {
            continue;
        };
        let Ok(device) = BluetoothDevice::FromIdAsync(&id).and_then(|operation| operation.get())
        else {
            continue;
        };
        let Ok(address_value) = device.BluetoothAddress() else {
            continue;
        };

        // Only keep audio devices (headphones, earbuds, speakers); skip mice, phones, etc.
        let is_audio = device
            .ClassOfDevice()
            .and_then(|class| class.MajorClass())
            .map(|major| major == BluetoothMajorClass::AudioVideo)
            .unwrap_or(false);
        if !is_audio {
            continue;
        }

        let connected = device
            .ConnectionStatus()
            .map(|status| status == BluetoothConnectionStatus::Connected)
            .unwrap_or(false);
        // `DeviceInformation::Pairing()` on the AEP entry reports false for
        // connected Classic devices; the BluetoothDevice's own DeviceInformation
        // carries the real pairing state.
        let paired = device
            .DeviceInformation()
            .ok()
            .and_then(|device_info| device_info.Pairing().ok())
            .and_then(|pairing| pairing.IsPaired().ok());

        devices.push(EarbudDevice::from_windows(
            name,
            format_bluetooth_address(address_value),
            connected,
            paired,
            Some(id.to_string_lossy()),
            "Bluetooth".into(),
        ));
    }
    Ok(devices)
}

#[cfg(not(windows))]
pub fn scan_windows_bluetooth_devices() -> Result<Vec<EarbudDevice>> {
    Ok(Vec::new())
}

pub fn format_bluetooth_address(address: u64) -> String {
    let hex = format!("{address:012X}");
    hex.as_bytes()
        .chunks(2)
        .map(|chunk| std::str::from_utf8(chunk).unwrap_or(""))
        .collect::<Vec<_>>()
        .join(":")
}

pub fn scan_bluetooth_devices_blocking() -> Result<ScanOutcome> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("Could not create async runtime")?;
    runtime.block_on(scan_bluetooth_devices())
}

/// Pairs (and therefore usually connects) a Windows Bluetooth device.
#[cfg(windows)]
pub fn pair_windows_device(windows_id: &str) -> Result<(), String> {
    use windows::Devices::Bluetooth::BluetoothDevice;
    use windows::Devices::Enumeration::DevicePairingResultStatus;
    use windows::core::HSTRING;

    let id = HSTRING::from(windows_id);
    let device = BluetoothDevice::FromIdAsync(&id)
        .map_err(|error| format!("Could not open Bluetooth device: {error}"))?
        .get()
        .map_err(|error| format!("Could not open Bluetooth device: {error}"))?;
    let info = device
        .DeviceInformation()
        .map_err(|error| format!("Could not read device information: {error}"))?;
    let pairing = info
        .Pairing()
        .map_err(|error| format!("Pairing is not available for this device: {error}"))?;
    if pairing.IsPaired().unwrap_or(false) {
        return Ok(());
    }

    let result = pairing
        .PairAsync()
        .map_err(|error| format!("Could not start pairing: {error}"))?
        .get()
        .map_err(|error| format!("Pairing failed: {error}"))?;
    let status = result
        .Status()
        .map_err(|error| format!("Pairing status unavailable: {error}"))?;

    if status == DevicePairingResultStatus::Paired
        || status == DevicePairingResultStatus::AlreadyPaired
    {
        crate::logging::info("bluetooth", format!("Paired device {windows_id}"));
        Ok(())
    } else {
        Err(describe_pairing_status(status))
    }
}

#[cfg(not(windows))]
pub fn pair_windows_device(_windows_id: &str) -> Result<(), String> {
    Err("Pairing requires Windows Bluetooth support.".into())
}

#[cfg(windows)]
fn describe_pairing_status(
    status: windows::Devices::Enumeration::DevicePairingResultStatus,
) -> String {
    use windows::Devices::Enumeration::DevicePairingResultStatus as S;
    let label = if status == S::NotReadyToPair {
        "device is not ready to pair"
    } else if status == S::NotPaired {
        "device was not paired"
    } else if status == S::ConnectionRejected {
        "connection rejected by the device"
    } else if status == S::TooManyConnections {
        "too many connections on the device"
    } else if status == S::HardwareFailure {
        "Bluetooth hardware failure"
    } else if status == S::AuthenticationTimeout {
        "authentication timed out"
    } else if status == S::AuthenticationNotAllowed {
        "authentication not allowed"
    } else if status == S::AuthenticationFailure {
        "authentication failed"
    } else if status == S::NoSupportedProfiles {
        "no supported Bluetooth profiles"
    } else if status == S::AccessDenied {
        "access denied"
    } else if status == S::PairingCanceled {
        "pairing was cancelled"
    } else if status == S::OperationAlreadyInProgress {
        "another pairing operation is already in progress"
    } else {
        "pairing failed"
    };
    format!("Pairing failed: {label}.")
}

/// Removes the pairing for a Windows Bluetooth device.
#[cfg(windows)]
pub fn unpair_windows_device(windows_id: &str) -> Result<(), String> {
    use windows::Devices::Bluetooth::BluetoothDevice;
    use windows::Devices::Enumeration::DeviceUnpairingResultStatus;
    use windows::core::HSTRING;

    let id = HSTRING::from(windows_id);
    let device = BluetoothDevice::FromIdAsync(&id)
        .map_err(|error| format!("Could not open Bluetooth device: {error}"))?
        .get()
        .map_err(|error| format!("Could not open Bluetooth device: {error}"))?;
    let info = device
        .DeviceInformation()
        .map_err(|error| format!("Could not read device information: {error}"))?;
    let pairing = info
        .Pairing()
        .map_err(|error| format!("Unpairing is not available for this device: {error}"))?;
    let result = pairing
        .UnpairAsync()
        .map_err(|error| format!("Could not start unpairing: {error}"))?
        .get()
        .map_err(|error| format!("Unpairing failed: {error}"))?;
    let status = result
        .Status()
        .map_err(|error| format!("Unpairing status unavailable: {error}"))?;

    if status == DeviceUnpairingResultStatus::Unpaired
        || status == DeviceUnpairingResultStatus::AlreadyUnpaired
    {
        crate::logging::info("bluetooth", format!("Unpaired device {windows_id}"));
        Ok(())
    } else if status == DeviceUnpairingResultStatus::AccessDenied {
        Err("Unpairing failed: access denied.".into())
    } else if status == DeviceUnpairingResultStatus::OperationAlreadyInProgress {
        Err("Unpairing failed: another operation is already in progress.".into())
    } else {
        Err("Unpairing failed.".into())
    }
}

#[cfg(not(windows))]
pub fn unpair_windows_device(_windows_id: &str) -> Result<(), String> {
    Err("Unpairing requires Windows Bluetooth support.".into())
}

/// Connects a BLE peripheral that is already in the Windows BLE cache.
/// Classic Bluetooth audio connections cannot be driven through WinRT; their
/// state is controlled by Windows and pairing.
pub fn connect_ble_device_blocking(address: &str) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("Could not create async runtime: {error}"))?;
    runtime.block_on(async {
        let peripheral = find_ble_peripheral(address).await?;
        peripheral
            .connect()
            .await
            .map_err(|error| format!("BLE connection failed: {error}"))?;
        if let Err(error) = peripheral.discover_services().await {
            crate::logging::warn(
                "bluetooth",
                format!("GATT service discovery failed: {error}"),
            );
        }
        crate::logging::info("bluetooth", format!("Connected BLE device {address}"));
        Ok(())
    })
}

pub fn disconnect_ble_device_blocking(address: &str) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("Could not create async runtime: {error}"))?;
    runtime.block_on(async {
        let peripheral = find_ble_peripheral(address).await?;
        peripheral
            .disconnect()
            .await
            .map_err(|error| format!("BLE disconnect failed: {error}"))?;
        crate::logging::info("bluetooth", format!("Disconnected BLE device {address}"));
        Ok(())
    })
}

async fn find_ble_peripheral(address: &str) -> Result<btleplug::platform::Peripheral, String> {
    let wanted = normalize_address(address);
    let manager = Manager::new()
        .await
        .map_err(|error| format!("Could not initialize Bluetooth manager: {error}"))?;
    let adapters = manager
        .adapters()
        .await
        .map_err(|error| format!("Could not list Bluetooth adapters: {error}"))?;
    let adapter = adapters
        .into_iter()
        .next()
        .ok_or_else(|| "No Bluetooth adapter found.".to_string())?;

    for peripheral in adapter
        .peripherals()
        .await
        .map_err(|error| format!("Could not read BLE peripherals: {error}"))?
    {
        if normalize_address(&peripheral.address().to_string()) == wanted {
            return Ok(peripheral);
        }
    }

    Err("Device is not in the Windows BLE cache. Run a Bluetooth scan first, then retry.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::model::DeviceSource;

    fn ble(name: &str, address: &str, rssi: Option<i16>) -> EarbudDevice {
        EarbudDevice::from_ble(name.into(), address.into(), rssi)
    }

    fn windows(name: &str, address: &str, connected: bool) -> EarbudDevice {
        EarbudDevice::from_windows(
            name.into(),
            address.into(),
            connected,
            Some(true),
            Some(format!("id-{address}")),
            "Bluetooth".into(),
        )
    }

    #[test]
    fn windows_entry_replaces_ble_entry_with_same_address() {
        let merged = merge_devices(
            vec![ble("BLE Name", "AA:BB:CC:DD:EE:FF", Some(-60))],
            vec![windows("Real Name", "aa:bb:cc:dd:ee:ff", true)],
        );
        assert_eq!(merged.len(), 1);
        let device = &merged[0];
        assert_eq!(device.name, "Real Name");
        assert_eq!(device.source, DeviceSource::Windows);
        assert_eq!(device.connected, Some(true));
        // BLE signal strength is preserved when Windows does not report it.
        assert_eq!(device.rssi, Some(-60));
    }

    #[test]
    fn deduplicates_multiple_ble_entries_by_address() {
        let merged = merge_devices(
            vec![
                ble("Earbuds", "11:22:33:44:55:66", Some(-70)),
                ble("Earbuds Duplicate", "11:22:33:44:55:66", Some(-50)),
            ],
            Vec::new(),
        );
        assert_eq!(merged.len(), 1);
    }

    #[test]
    fn sorting_puts_connected_first_then_by_name() {
        let merged = merge_devices(
            vec![ble("zeta", "11:22:33:44:55:01", None)],
            vec![
                windows("Delta", "11:22:33:44:55:02", false),
                windows("Alpha", "11:22:33:44:55:03", true),
            ],
        );
        let names: Vec<_> = merged.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, vec!["Alpha", "Delta", "zeta"]);
    }

    #[test]
    fn empty_addresses_are_dropped() {
        let merged = merge_devices(vec![ble("No address", "", None)], Vec::new());
        assert!(merged.is_empty());
    }

    #[test]
    fn address_formatting_matches_windows_style() {
        assert_eq!(
            format_bluetooth_address(0x84AC60FD5752),
            "84:AC:60:FD:57:52"
        );
    }
}
