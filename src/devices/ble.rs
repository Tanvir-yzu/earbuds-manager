//! Persistent BLE service built on `btleplug`.
//!
//! A single background thread owns the Bluetooth manager/adapter and the
//! adapter event stream for the lifetime of the application. Advertisement and
//! connection events update a live registry, which is pushed to the UI so BLE
//! GATT state changes are reflected immediately. BLE GATT connection state is
//! stored separately from the Windows Classic audio connection state.

use std::collections::HashMap;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use btleplug::api::{Central, CentralEvent, Manager as _, Peripheral as _, ScanFilter};
use btleplug::platform::{Adapter, Manager, Peripheral, PeripheralId};
use crossbeam_channel::{Receiver, Sender};
use futures_util::StreamExt;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

use crate::tasks::NotifyFn;

use super::model::{
    EarbudDevice, UNKNOWN_BLE_NAME, is_relevant_ble_advertisement, normalize_address,
};

pub const BLE_SCAN_DURATION: Duration = Duration::from_secs(8);

#[derive(Debug)]
pub enum BleCommand {
    Scan,
    Connect(String),
    Disconnect(String),
    Shutdown,
}

#[derive(Debug)]
pub enum BleUpdate {
    /// Add/update a BLE advertisement entry (includes live `ble_connected`).
    Device(EarbudDevice),
    /// Live GATT connection transition; `address` is normalized uppercase hex
    /// without separators.
    ConnectionChanged { address: String, connected: bool },
    /// A scan completed or failed to start.
    ScanFinished { warning: Option<String> },
    /// A connect/disconnect action completed.
    ActionFinished {
        label: String,
        result: Result<(), String>,
    },
    /// The BLE service could not start or its event stream ended.
    Fatal(String),
}

/// Pure registry of BLE advertisements and live GATT connection state.
/// Kept separate from `btleplug` so state transitions can be unit tested.
#[derive(Default, Debug)]
pub struct BleDeviceRegistry {
    devices: HashMap<String, EarbudDevice>,
}

impl BleDeviceRegistry {
    /// Inserts or refreshes an advertisement snapshot.
    ///
    /// A live connected state (`Some(true)`) is never cleared by a periodic
    /// advertisement refresh; only an explicit disconnect transition changes it.
    pub fn upsert(&mut self, mut device: EarbudDevice) -> EarbudDevice {
        let key = normalize_address(&device.address);
        if let Some(existing) = self.devices.get(&key) {
            if existing.ble_connected == Some(true) && device.ble_connected != Some(true) {
                device.ble_connected = Some(true);
            } else if device.ble_connected.is_none() {
                device.ble_connected = existing.ble_connected;
            }
            if device.name == UNKNOWN_BLE_NAME && existing.name != UNKNOWN_BLE_NAME {
                device.name = existing.name.clone();
                device.brand = existing.brand.clone();
                device.model = existing.model.clone();
                device.capability_note = existing.capability_note.clone();
            }
        }
        self.devices.insert(key, device.clone());
        device
    }

    /// Applies a connection transition for a known device.
    pub fn set_connected(&mut self, address: &str, connected: bool) -> Option<EarbudDevice> {
        let key = normalize_address(address);
        let device = self.devices.get_mut(&key)?;
        device.ble_connected = Some(connected);
        Some(device.clone())
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.devices.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.devices.is_empty()
    }

    #[cfg(test)]
    pub fn get(&self, address: &str) -> Option<&EarbudDevice> {
        self.devices.get(&normalize_address(address))
    }
}

/// Handle to the persistent BLE worker thread.
pub struct BleService {
    cmd_tx: UnboundedSender<BleCommand>,
    update_rx: Receiver<BleUpdate>,
    thread: Option<JoinHandle<()>>,
}

impl BleService {
    pub fn start(repaint: NotifyFn) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (update_tx, update_rx) = crossbeam_channel::unbounded();
        let thread = thread::Builder::new()
            .name("ble-service".into())
            .spawn(move || worker(cmd_rx, update_tx, repaint))
            .ok();
        Self {
            cmd_tx,
            update_rx,
            thread,
        }
    }

    pub fn send(&self, command: BleCommand) -> bool {
        self.cmd_tx.send(command).is_ok()
    }

    pub fn try_recv(&self) -> Option<BleUpdate> {
        self.update_rx.try_recv().ok()
    }
}

impl Drop for BleService {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(BleCommand::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn worker(
    mut cmd_rx: UnboundedReceiver<BleCommand>,
    update_tx: Sender<BleUpdate>,
    repaint: NotifyFn,
) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = update_tx.send(BleUpdate::Fatal(format!(
                "Could not create BLE runtime: {error}"
            )));
            repaint();
            return;
        }
    };

    runtime.block_on(async move {
        let adapter = match init_adapter().await {
            Ok(adapter) => adapter,
            Err(error) => {
                crate::logging::warn("bluetooth", format!("BLE unavailable: {error}"));
                let _ = update_tx.send(BleUpdate::Fatal(format!("BLE unavailable: {error}")));
                repaint();
                return;
            }
        };

        let mut events = match adapter.events().await {
            Ok(events) => events,
            Err(error) => {
                let message = format!("BLE event stream unavailable: {error}");
                crate::logging::warn("bluetooth", &message);
                let _ = update_tx.send(BleUpdate::Fatal(message));
                repaint();
                return;
            }
        };

        let mut registry = BleDeviceRegistry::default();
        let mut scan_deadline: Option<tokio::time::Instant> = None;
        let mut initialized = false;

        loop {
            let mut shutdown = false;
            while let Ok(command) = cmd_rx.try_recv() {
                match command {
                    BleCommand::Shutdown => {
                        shutdown = true;
                        break;
                    }
                    BleCommand::Scan => {
                        if scan_deadline.is_none() {
                            match adapter.start_scan(ScanFilter::default()).await {
                                Ok(()) => {
                                    scan_deadline =
                                        Some(tokio::time::Instant::now() + BLE_SCAN_DURATION);
                                }
                                Err(error) => {
                                    let warning = format!("Could not start BLE scan: {error}");
                                    crate::logging::warn("bluetooth", &warning);
                                    let _ = update_tx.send(BleUpdate::ScanFinished {
                                        warning: Some(warning),
                                    });
                                    repaint();
                                }
                            }
                        }
                    }
                    BleCommand::Connect(address) => {
                        crate::logging::info(
                            "bluetooth",
                            format!("Requested BLE connect for {address}"),
                        );
                        handle_connect(
                            &adapter,
                            &mut registry,
                            &address,
                            true,
                            &update_tx,
                            &repaint,
                        )
                        .await;
                    }
                    BleCommand::Disconnect(address) => {
                        crate::logging::info(
                            "bluetooth",
                            format!("Requested BLE disconnect for {address}"),
                        );
                        handle_connect(
                            &adapter,
                            &mut registry,
                            &address,
                            false,
                            &update_tx,
                            &repaint,
                        )
                        .await;
                    }
                }
            }

            if shutdown {
                break;
            }

            if !initialized {
                initialized = true;
                refresh_peripherals(&adapter, &mut registry, &update_tx, &repaint).await;
            }

            if let Some(deadline) = scan_deadline
                && tokio::time::Instant::now() >= deadline
            {
                scan_deadline = None;
                let warning = adapter
                    .stop_scan()
                    .await
                    .err()
                    .map(|error| format!("Could not stop BLE scan cleanly: {error}"));
                refresh_peripherals(&adapter, &mut registry, &update_tx, &repaint).await;
                let _ = update_tx.send(BleUpdate::ScanFinished { warning });
                repaint();
            }

            match tokio::time::timeout(Duration::from_millis(50), events.next()).await {
                Ok(Some(event)) => {
                    handle_event(event, &adapter, &mut registry, &update_tx, &repaint).await;
                }
                Ok(None) => {
                    let message = "BLE event stream ended unexpectedly.".to_string();
                    crate::logging::warn("bluetooth", &message);
                    let _ = update_tx.send(BleUpdate::Fatal(message));
                    repaint();
                    break;
                }
                Err(_) => {}
            }
        }

        let _ = adapter.stop_scan().await;
    });
}

async fn init_adapter() -> Result<Adapter, String> {
    let manager = Manager::new()
        .await
        .map_err(|error| format!("Could not initialize Bluetooth manager: {error}"))?;
    let adapters = manager
        .adapters()
        .await
        .map_err(|error| format!("Could not list Bluetooth adapters: {error}"))?;
    adapters
        .into_iter()
        .next()
        .ok_or_else(|| "No Bluetooth adapter found.".to_string())
}

fn device_from_peripheral_snapshot(
    peripheral: &Peripheral,
    properties: &btleplug::api::PeripheralProperties,
    connected: bool,
) -> Option<EarbudDevice> {
    let name = properties
        .local_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(UNKNOWN_BLE_NAME)
        .to_string();

    if !is_relevant_ble_advertisement(&name, properties.rssi) {
        return None;
    }

    Some(
        EarbudDevice::from_ble(
            name,
            peripheral.address().to_string().to_uppercase(),
            properties.rssi,
        )
        .with_ble_connected(connected),
    )
}

async fn peripheral_device(adapter: &Adapter, id: &PeripheralId) -> Option<EarbudDevice> {
    let peripheral = adapter.peripheral(id).await.ok()?;
    let properties = peripheral.properties().await.ok().flatten()?;
    let connected = peripheral.is_connected().await.unwrap_or(false);
    device_from_peripheral_snapshot(&peripheral, &properties, connected)
}

async fn refresh_peripherals(
    adapter: &Adapter,
    registry: &mut BleDeviceRegistry,
    update_tx: &Sender<BleUpdate>,
    repaint: &NotifyFn,
) {
    let Ok(peripherals) = adapter.peripherals().await else {
        return;
    };
    for peripheral in peripherals {
        let Ok(Some(properties)) = peripheral.properties().await else {
            continue;
        };
        let connected = peripheral.is_connected().await.unwrap_or(false);
        if let Some(device) = device_from_peripheral_snapshot(&peripheral, &properties, connected) {
            let updated = registry.upsert(device);
            let _ = update_tx.send(BleUpdate::Device(updated));
        }
    }
    repaint();
}

async fn handle_event(
    event: CentralEvent,
    adapter: &Adapter,
    registry: &mut BleDeviceRegistry,
    update_tx: &Sender<BleUpdate>,
    repaint: &NotifyFn,
) {
    match event {
        CentralEvent::DeviceDiscovered(id) | CentralEvent::DeviceUpdated(id) => {
            if let Some(device) = peripheral_device(adapter, &id).await {
                let updated = registry.upsert(device);
                let _ = update_tx.send(BleUpdate::Device(updated));
                repaint();
            }
        }
        CentralEvent::DeviceConnected(id) => {
            apply_connection_event(adapter, registry, &id, true, update_tx, repaint).await;
        }
        CentralEvent::DeviceDisconnected(id) => {
            apply_connection_event(adapter, registry, &id, false, update_tx, repaint).await;
        }
        _ => {}
    }
}

async fn apply_connection_event(
    adapter: &Adapter,
    registry: &mut BleDeviceRegistry,
    id: &PeripheralId,
    connected: bool,
    update_tx: &Sender<BleUpdate>,
    repaint: &NotifyFn,
) {
    let Ok(peripheral) = adapter.peripheral(id).await else {
        return;
    };
    let address = normalize_address(&peripheral.address().to_string());
    if address.is_empty() {
        return;
    }

    if let Some(device) = registry.set_connected(&address, connected) {
        let _ = update_tx.send(BleUpdate::Device(device));
    }
    let _ = update_tx.send(BleUpdate::ConnectionChanged {
        address: address.clone(),
        connected,
    });
    crate::logging::info(
        "bluetooth",
        format!("BLE GATT state for {address}: connected={connected}"),
    );
    repaint();
}

async fn handle_connect(
    adapter: &Adapter,
    registry: &mut BleDeviceRegistry,
    address: &str,
    connect: bool,
    update_tx: &Sender<BleUpdate>,
    repaint: &NotifyFn,
) {
    let label = if connect {
        "Connect BLE device"
    } else {
        "Disconnect BLE device"
    };
    let wanted = normalize_address(address);

    let peripheral = match adapter.peripherals().await {
        Ok(peripherals) => peripherals
            .into_iter()
            .find(|peripheral| normalize_address(&peripheral.address().to_string()) == wanted),
        Err(error) => {
            let message = format!("Could not enumerate BLE peripherals: {error}");
            let _ = update_tx.send(BleUpdate::ActionFinished {
                label: label.to_string(),
                result: Err(message),
            });
            repaint();
            return;
        }
    };

    let Some(peripheral) = peripheral else {
        let _ = update_tx.send(BleUpdate::ActionFinished {
            label: label.to_string(),
            result: Err(
                "BLE device is not in the Windows BLE cache. Run a Bluetooth scan first."
                    .to_string(),
            ),
        });
        repaint();
        return;
    };

    let result = if connect {
        match peripheral.connect().await {
            Ok(()) => {
                if let Err(error) = peripheral.discover_services().await {
                    crate::logging::warn(
                        "bluetooth",
                        format!("GATT service discovery failed: {error}"),
                    );
                }
                Ok(())
            }
            Err(error) => Err(format!("BLE connection failed: {error}")),
        }
    } else {
        peripheral
            .disconnect()
            .await
            .map_err(|error| format!("BLE disconnect failed: {error}"))
    };

    match result {
        Ok(()) => {
            let connected = peripheral.is_connected().await.unwrap_or(connect);
            if let Some(device) = registry.set_connected(&wanted, connected) {
                let _ = update_tx.send(BleUpdate::Device(device));
            }
            let _ = update_tx.send(BleUpdate::ConnectionChanged {
                address: wanted.clone(),
                connected,
            });
            crate::logging::info(
                "bluetooth",
                format!("{label} succeeded for {wanted} (connected={connected})"),
            );
            let _ = update_tx.send(BleUpdate::ActionFinished {
                label: label.to_string(),
                result: Ok(()),
            });
        }
        Err(error) => {
            crate::logging::error("bluetooth", format!("{label} failed: {error}"));
            let _ = update_tx.send(BleUpdate::ActionFinished {
                label: label.to_string(),
                result: Err(error),
            });
        }
    }
    repaint();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::model::{ConnectionBadge, connection_badge};

    fn advertisement(name: &str, address: &str, rssi: i16, connected: bool) -> EarbudDevice {
        EarbudDevice::from_ble(name.into(), address.into(), Some(rssi))
            .with_ble_connected(connected)
    }

    #[test]
    fn ble_connection_state_transitions_are_tracked_independently_of_audio() {
        let mut registry = BleDeviceRegistry::default();

        // Advertisement arrives while not connected.
        let device = registry.upsert(advertisement("Buds", "E2:AA:BB:CC:DD:01", -60, false));
        assert_eq!(device.ble_connected, Some(false));
        assert_eq!(
            device.connected, None,
            "BLE must never claim Classic audio state"
        );
        assert_eq!(connection_badge(&device), ConnectionBadge::BleAdvertisement);

        // btleplug DeviceConnected event.
        let connected = registry
            .set_connected("e2aabbccdd01", true)
            .expect("known device");
        assert_eq!(connected.ble_connected, Some(true));
        assert_eq!(connected.connected, None);
        assert_eq!(
            connection_badge(&connected),
            ConnectionBadge::BleGattConnected
        );

        // A later advertisement refresh with a stale `is_connected=false` must
        // not clear the live connected state.
        let refreshed = registry.upsert(advertisement("Buds", "E2:AA:BB:CC:DD:01", -48, false));
        assert_eq!(refreshed.ble_connected, Some(true));
        assert_eq!(refreshed.rssi, Some(-48));

        // btleplug DeviceDisconnected event.
        let disconnected = registry.set_connected("E2:AA:BB:CC:DD:01", false).unwrap();
        assert_eq!(disconnected.ble_connected, Some(false));
        assert_eq!(
            connection_badge(&disconnected),
            ConnectionBadge::BleAdvertisement
        );
        assert_eq!(registry.len(), 1);
    }

    #[test]
    fn unknown_address_connection_transition_is_ignored() {
        let mut registry = BleDeviceRegistry::default();
        assert!(registry.set_connected("11:22:33:44:55:66", true).is_none());
        assert!(registry.is_empty());
    }

    #[test]
    fn named_advertisement_survives_unnamed_refresh() {
        let mut registry = BleDeviceRegistry::default();
        registry.upsert(advertisement(
            "QCY MeloBuds N20",
            "E2:AA:BB:CC:DD:02",
            -55,
            false,
        ));
        let refreshed = registry.upsert(advertisement(
            UNKNOWN_BLE_NAME,
            "E2:AA:BB:CC:DD:02",
            -70,
            false,
        ));
        assert_eq!(refreshed.name, "QCY MeloBuds N20");
        assert_eq!(refreshed.brand, "QCY");
        assert_eq!(refreshed.rssi, Some(-70));
    }

    #[test]
    fn duplicate_advertisements_update_existing_entry() {
        let mut registry = BleDeviceRegistry::default();
        registry.upsert(advertisement("Buds", "E2:AA:BB:CC:DD:03", -70, false));
        registry.upsert(advertisement("Buds", "E2:AA:BB:CC:DD:03", -45, false));
        assert_eq!(registry.len(), 1);
        assert_eq!(
            registry.get("E2:AA:BB:CC:DD:03").map(|d| d.rssi),
            Some(Some(-45))
        );
    }
}
