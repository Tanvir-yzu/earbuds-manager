//! Windows Classic/Bluetooth device enumeration, merging with BLE observations
//! and pairing control. BLE scanning/connection lives in [`super::ble`].

use anyhow::{Context, Result};
use std::collections::HashMap;

use super::model::{
    ConnectionBadge, EarbudDevice, UNKNOWN_BLE_NAME, connection_badge, normalize_address,
};

/// Enumerates Bluetooth audio devices known to Windows, with real connection
/// and pairing state. Runs without a BLE scan, so it is safe for periodic
/// status refresh.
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

/// Merges BLE observations with Windows Bluetooth entries.
///
/// * Deduplicates by normalized MAC address.
/// * Also matches a BLE advertisement to a Windows device by advertised name,
///   which merges dual-mode earbuds whose BLE side uses a randomized address.
/// * Windows data wins for audio connection/pairing state; BLE RSSI and the
///   separate BLE GATT connection state are preserved on the merged entry.
/// * Connected devices sort first (audio connection, then BLE connection),
///   then by name and address for deterministic ordering.
pub fn merge_devices(ble: Vec<EarbudDevice>, windows: Vec<EarbudDevice>) -> Vec<EarbudDevice> {
    let mut ble_by_address: HashMap<String, EarbudDevice> = HashMap::new();
    let mut ble_by_name: HashMap<String, String> = HashMap::new();

    for device in ble {
        let key = normalize_address(&device.address);
        if key.is_empty() {
            continue;
        }
        let name_key = meaningful_name_key(&device.name);
        if let Some(name_key) = name_key {
            ble_by_name.entry(name_key).or_insert_with(|| key.clone());
        }
        ble_by_address.insert(key, device);
    }

    let mut merged: Vec<EarbudDevice> = Vec::new();
    let mut seen_windows: HashMap<String, ()> = HashMap::new();

    for mut device in windows {
        let address_key = normalize_address(&device.address);
        if address_key.is_empty() || seen_windows.contains_key(&address_key) {
            continue;
        }
        seen_windows.insert(address_key.clone(), ());

        let matched_ble_key = if ble_by_address.contains_key(&address_key) {
            Some(address_key)
        } else {
            meaningful_name_key(&device.name).and_then(|name| ble_by_name.get(&name).cloned())
        };

        if let Some(ble_key) = matched_ble_key
            && let Some(ble_entry) = ble_by_address.remove(&ble_key)
        {
            if device.rssi.is_none() {
                device.rssi = ble_entry.rssi;
            }
            if device.ble_connected.is_none() {
                device.ble_connected = ble_entry.ble_connected;
            }
            if let Some(name) = meaningful_name_key(&ble_entry.name) {
                ble_by_name.remove(&name);
            }
            if device.name.trim().is_empty() || device.name == UNKNOWN_BLE_NAME {
                device.name = ble_entry.name;
            }
        }

        merged.push(device);
    }

    merged.extend(ble_by_address.into_values());

    merged.sort_by(|a, b| {
        connection_rank(a)
            .cmp(&connection_rank(b))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.address.cmp(&b.address))
    });
    merged
}

fn meaningful_name_key(name: &str) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(UNKNOWN_BLE_NAME) {
        None
    } else {
        Some(trimmed.to_lowercase())
    }
}

fn connection_rank(device: &EarbudDevice) -> u8 {
    match connection_badge(device) {
        ConnectionBadge::AudioConnected => 0,
        ConnectionBadge::BleGattConnected => 1,
        ConnectionBadge::AudioDisconnected => 2,
        ConnectionBadge::AudioUnknown | ConnectionBadge::BleAdvertisement => 3,
    }
}

/// Finds the index of a device matching a stable identity key (`identity_key`).
pub fn index_by_identity(devices: &[EarbudDevice], identity: Option<&str>) -> Option<usize> {
    let identity = identity?;
    devices
        .iter()
        .position(|device| device.identity_key() == identity)
}

/// Replaces or inserts a BLE device in a BLE-only list by normalized address.
/// Returns `true` when a new entry was inserted.
pub fn upsert_ble_device(devices: &mut Vec<EarbudDevice>, device: EarbudDevice) -> bool {
    let key = normalize_address(&device.address);
    if let Some(existing) = devices
        .iter_mut()
        .find(|existing| normalize_address(&existing.address) == key)
    {
        // Keep live GATT state if the incoming advertisement snapshot does not
        // carry a connected flag.
        if device.ble_connected.is_some() {
            existing.ble_connected = device.ble_connected;
        }
        existing.name = device.name;
        existing.brand = device.brand;
        existing.model = device.model;
        existing.rssi = device.rssi;
        existing.capability_note = device.capability_note;
        false
    } else {
        devices.push(device);
        true
    }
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
            vec![ble("BLE Name", "AA:BB:CC:DD:EE:FF", Some(-60)).with_ble_connected(true)],
            vec![windows("Real Name", "aa:bb:cc:dd:ee:ff", true)],
        );
        assert_eq!(merged.len(), 1);
        let device = &merged[0];
        assert_eq!(device.name, "Real Name");
        assert_eq!(device.source, DeviceSource::Windows);
        assert_eq!(device.connected, Some(true));
        assert_eq!(device.ble_connected, Some(true));
        assert_eq!(device.rssi, Some(-60));
    }

    #[test]
    fn randomized_ble_address_is_merged_with_windows_device_by_name() {
        // BLE side uses a randomized address and advertises the same name.
        let random_ble =
            ble("QCY MeloBuds N20", "E2:BC:D8:D0:7F:7B", Some(-52)).with_ble_connected(true);
        let win = windows("QCY MeloBuds N20", "84:AC:60:FD:57:52", true);
        let merged = merge_devices(vec![random_ble], vec![win]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].source, DeviceSource::Windows);
        assert_eq!(merged[0].address, "84:AC:60:FD:57:52");
        assert_eq!(merged[0].rssi, Some(-52));
        assert_eq!(merged[0].ble_connected, Some(true));
    }

    #[test]
    fn unnamed_ble_advertisements_are_not_merged_by_name() {
        let merged = merge_devices(
            vec![ble(UNKNOWN_BLE_NAME, "E2:BC:D8:D0:7F:7B", Some(-52))],
            vec![windows(UNKNOWN_BLE_NAME, "84:AC:60:FD:57:52", true)],
        );
        assert_eq!(merged.len(), 2);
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
    fn windows_entry_wins_over_other_windows_duplicate() {
        let merged = merge_devices(
            Vec::new(),
            vec![
                windows("First", "11:22:33:44:55:02", false),
                windows("Second", "11:22:33:44:55:02", true),
            ],
        );
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].name, "First");
    }

    #[test]
    fn sorting_puts_audio_connected_then_ble_connected_first() {
        let merged = merge_devices(
            vec![
                ble("zeta", "11:22:33:44:55:01", None),
                ble("ble-connected", "E2:11:22:33:44:66", Some(-40)).with_ble_connected(true),
            ],
            vec![
                windows("Delta", "11:22:33:44:55:02", false),
                windows("Alpha", "11:22:33:44:55:03", true),
            ],
        );
        let names: Vec<_> = merged.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, vec!["Alpha", "ble-connected", "Delta", "zeta"]);
    }

    #[test]
    fn empty_addresses_are_dropped() {
        let merged = merge_devices(vec![ble("No address", "", None)], Vec::new());
        assert!(merged.is_empty());
    }

    #[test]
    fn periodic_windows_refresh_preserves_rssi_and_ble_state() {
        // Initial BLE snapshot discovered an advertisement with RSSI.
        let ble_snapshot =
            vec![ble("Buds", "11:22:33:44:55:66", Some(-55)).with_ble_connected(false)];
        let first = merge_devices(
            ble_snapshot.clone(),
            vec![windows("Buds", "11:22:33:44:55:66", true)],
        );
        assert_eq!(first[0].rssi, Some(-55));

        // Periodic Windows refresh returns a new Windows entry without RSSI/BLE state.
        let refreshed = merge_devices(
            ble_snapshot,
            vec![windows("Buds", "11:22:33:44:55:66", false)],
        );
        assert_eq!(refreshed[0].rssi, Some(-55));
        assert_eq!(refreshed[0].ble_connected, Some(false));
        assert_eq!(refreshed[0].connected, Some(false));
    }

    #[test]
    fn selection_is_preserved_by_identity_when_order_changes() {
        let before = [
            windows("Alpha", "11:22:33:44:55:03", true),
            windows("QCY MeloBuds N20", "84:AC:60:05:75:25", false),
        ];
        let selected_identity = before[1].identity_key();

        // Rescan returns opposite order and a changed display name.
        let mut after = vec![
            windows("QCY MeloBuds N20 王唐伟", "84:AC:60:05:75:25", true),
            windows("Alpha", "11:22:33:44:55:03", false),
        ];
        assert_eq!(index_by_identity(&after, Some(&selected_identity)), Some(0));

        // Randomized BLE selection keeps identity through name-based key even
        // when the randomized address rotates between scans.
        let ble_selected = ble("My Earbuds", "E2:BC:D8:D0:7F:7B", Some(-50));
        let ble_identity = ble_selected.identity_key();
        after.push(ble("My Earbuds", "C5:11:22:33:44:55", Some(-45)));
        assert_eq!(index_by_identity(&after, Some(&ble_identity)), Some(2));
    }

    #[test]
    fn upsert_ble_device_updates_rssi_and_preserves_connection_state() {
        let mut list = vec![
            EarbudDevice::from_ble("Buds".into(), "11:22:33:44:55:66".into(), Some(-60))
                .with_ble_connected(true),
        ];
        let inserted = upsert_ble_device(
            &mut list,
            EarbudDevice::from_ble("Buds".into(), "11:22:33:44:55:66".into(), Some(-42)),
        );
        assert!(!inserted);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].rssi, Some(-42));
        assert_eq!(list[0].ble_connected, Some(true));

        let inserted_new = upsert_ble_device(
            &mut list,
            EarbudDevice::from_ble("Other".into(), "11:22:33:44:55:77".into(), Some(-80)),
        );
        assert!(inserted_new);
        assert_eq!(list.len(), 2);
    }
}
