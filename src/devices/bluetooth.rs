use anyhow::{Context, Result};
use btleplug::api::{Central, Manager as _, ScanFilter, Peripheral as _};
use btleplug::platform::Manager;
use std::collections::HashMap;
use std::time::Duration;
use tokio::time::sleep;

use super::model::EarbudDevice;

/// Scans nearby Bluetooth Low Energy advertisements for eight seconds and merges
/// in the Bluetooth devices Windows already knows about (paired/connected earbuds
/// usually show up as Bluetooth Classic devices and never appear in a BLE scan).
pub async fn scan_ble_devices() -> Result<Vec<EarbudDevice>> {
    let manager = Manager::new().await.context("Could not initialize Bluetooth manager")?;
    let adapters = manager.adapters().await.context("Could not list Bluetooth adapters")?;
    let adapter = adapters.into_iter().next().context(
        "No Bluetooth adapter found. Check that Bluetooth is enabled and its Windows driver is installed.",
    )?;

    adapter.start_scan(ScanFilter::default()).await
        .context("Could not start BLE scan. Check Windows Bluetooth permissions and adapter state")?;
    sleep(Duration::from_secs(8)).await;
    let _ = adapter.stop_scan().await;

    let peripherals = adapter.peripherals().await.context("Could not read discovered BLE devices")?;
    let mut found: HashMap<String, EarbudDevice> = HashMap::new();

    for peripheral in peripherals {
        let properties = match peripheral.properties().await {
            Ok(Some(properties)) => properties,
            _ => continue,
        };
        let address = properties.address.to_string();
        let name = properties.local_name
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "Unknown BLE device".to_string());
        let device = EarbudDevice::from_ble(name, address.clone(), properties.rssi);
        found.insert(address, device);
    }

    #[cfg(windows)]
    if let Ok(windows_devices) = scan_windows_bluetooth_devices() {
        for device in windows_devices {
            // Windows entries replace BLE advertisement entries with the same address
            // so the real connection state is kept.
            found.insert(device.address.clone(), device);
        }
    }

    let mut devices: Vec<_> = found.into_values().collect();
    devices.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(devices)
}

#[cfg(windows)]
fn scan_windows_bluetooth_devices() -> Result<Vec<EarbudDevice>> {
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
        let name = info.Name().map(|value| value.to_string_lossy()).unwrap_or_default();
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

        devices.push(EarbudDevice::from_windows(
            name,
            format_bluetooth_address(address_value),
            connected,
            "Bluetooth".into(),
        ));
    }
    Ok(devices)
}

#[cfg(windows)]
fn format_bluetooth_address(address: u64) -> String {
    let hex = format!("{address:012X}");
    hex.as_bytes()
        .chunks(2)
        .map(|chunk| std::str::from_utf8(chunk).unwrap_or(""))
        .collect::<Vec<_>>()
        .join(":")
}

pub fn scan_ble_devices_blocking() -> Result<Vec<EarbudDevice>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("Could not create async runtime")?;
    runtime.block_on(scan_ble_devices())
}
