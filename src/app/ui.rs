use std::collections::HashMap;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender};
use eframe::egui;

use crate::audio::{self, AudioEndpoint, AudioMonitor, AudioMonitorUpdate, TonePlayer};
use crate::battery::{BatteryReport, CachedBattery, read_battery};
use crate::config::AppConfig;
use crate::devices::ble::{BleCommand, BleService, BleUpdate};
use crate::devices::bluetooth::{
    self, index_by_identity, pair_windows_device, scan_windows_bluetooth_devices,
    unpair_windows_device, upsert_ble_device,
};
use crate::devices::gatt::{GattDeviceInfo, read_gatt_device_info};
use crate::devices::model::{DeviceSource, EarbudDevice, connection_badge, normalize_address};
use crate::tasks::{NotifyFn, RefreshSchedule, RequestTracker};

use super::theme::{
    AppTheme, accent_color, install_fallback_fonts, muted_text_color, success_color,
};

const BATTERY_CACHE_TTL: Duration = Duration::from_secs(60);
const STATUS_REFRESH_INTERVAL: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const REQUEST_COOLDOWN: Duration = Duration::from_secs(10);
const WINDOWS_REFRESH_STUCK_AFTER: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Dashboard,
    Devices,
    Audio,
    Anc,
    Equalizer,
    Battery,
    Touch,
    Firmware,
    Settings,
}

enum DeviceAction {
    Pair(String),
    Unpair(String),
    ConnectBle(String),
    DisconnectBle(String),
    OpenBluetoothSettings,
}

struct ActionOutcome {
    label: String,
    result: Result<(), String>,
}

pub struct EarbudsApp {
    theme: AppTheme,
    page: Page,
    repaint: NotifyFn,
    schedule: RefreshSchedule,

    devices: Vec<EarbudDevice>,
    selected_device: usize,

    ble_devices: Vec<EarbudDevice>,
    windows_devices: Vec<EarbudDevice>,
    ble_service: BleService,
    ble_available: bool,
    ble_error: Option<String>,
    ble_scan_pending: bool,
    ble_scan_warning: Option<String>,
    windows_scan_pending: bool,
    windows_scan_error: Option<String>,
    windows_refresh_tx: Sender<Vec<EarbudDevice>>,
    windows_refresh_rx: Receiver<Vec<EarbudDevice>>,
    windows_refresh_started: Option<Instant>,
    windows_refresh_count: u32,

    scanning: bool,
    scan_count: u32,
    scan_status: String,
    windows_scan_tx: Sender<Result<Vec<EarbudDevice>, String>>,
    windows_scan_rx: Receiver<Result<Vec<EarbudDevice>, String>>,

    action_tx: Sender<ActionOutcome>,
    action_rx: Receiver<ActionOutcome>,
    action_busy: bool,
    action_status: String,

    battery_cache: HashMap<String, CachedBattery>,
    battery_requests: RequestTracker,
    battery_notice: Option<String>,
    battery_tx: Sender<(String, u64, BatteryReport)>,
    battery_rx: Receiver<(String, u64, BatteryReport)>,

    firmware_cache: HashMap<String, Option<GattDeviceInfo>>,
    firmware_requests: RequestTracker,
    firmware_notice: Option<String>,
    firmware_tx: Sender<(String, u64, Option<GattDeviceInfo>)>,
    firmware_rx: Receiver<(String, u64, Option<GattDeviceInfo>)>,

    audio_monitor: AudioMonitor,
    output_devices: Vec<AudioEndpoint>,
    input_devices: Vec<AudioEndpoint>,
    selected_output_id: Option<String>,
    selected_input_id: Option<String>,
    volume: f32,
    muted: bool,
    microphone_volume: f32,
    microphone_muted: bool,
    mic_peak: f32,
    audio_status: String,

    test_tone_frequency: f32,
    tone_player: Option<TonePlayer>,
    tone_status: String,

    anc_enabled: bool,
    transparency_enabled: bool,
    bass: f32,
    mid: f32,
    treble: f32,
    eq_preset: String,
    touch_left: String,
    touch_right: String,

    low_battery_threshold: u8,
    notifications: bool,
    startup: bool,
    startup_status: String,
}

impl EarbudsApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        install_fallback_fonts(&cc.egui_ctx);
        if let Err(error) = audio::ensure_com_initialized() {
            crate::logging::warn("audio", format!("COM initialization failed: {error}"));
        }
        let config = AppConfig::load();
        let theme = if config.dark_theme {
            AppTheme::Dark
        } else {
            AppTheme::Light
        };
        theme.apply(&cc.egui_ctx);

        let repaint: NotifyFn = {
            let ctx = cc.egui_ctx.clone();
            Arc::new(move || ctx.request_repaint())
        };

        let (windows_scan_tx, windows_scan_rx) = crossbeam_channel::unbounded();
        let (windows_refresh_tx, windows_refresh_rx) = crossbeam_channel::unbounded();
        let (action_tx, action_rx) = crossbeam_channel::unbounded();
        let (battery_tx, battery_rx) = crossbeam_channel::unbounded();
        let (firmware_tx, firmware_rx) = crossbeam_channel::unbounded();

        let ble_service = BleService::start(Arc::clone(&repaint));
        let audio_monitor = AudioMonitor::start(Arc::clone(&repaint));
        let now = Instant::now();

        let mut app = Self {
            theme,
            page: Page::Dashboard,
            repaint,
            schedule: RefreshSchedule::new(now, STATUS_REFRESH_INTERVAL, BATTERY_CACHE_TTL),
            devices: Vec::new(),
            selected_device: 0,
            ble_devices: Vec::new(),
            windows_devices: Vec::new(),
            ble_service,
            ble_available: true,
            ble_error: None,
            ble_scan_pending: false,
            ble_scan_warning: None,
            windows_scan_pending: false,
            windows_scan_error: None,
            windows_refresh_tx,
            windows_refresh_rx,
            windows_refresh_started: None,
            windows_refresh_count: 0,
            scanning: false,
            scan_count: 0,
            scan_status: "No scan performed yet.".into(),
            windows_scan_tx,
            windows_scan_rx,
            action_tx,
            action_rx,
            action_busy: false,
            action_status: String::new(),
            battery_cache: HashMap::new(),
            battery_requests: RequestTracker::default(),
            battery_notice: None,
            battery_tx,
            battery_rx,
            firmware_cache: HashMap::new(),
            firmware_requests: RequestTracker::default(),
            firmware_notice: None,
            firmware_tx,
            firmware_rx,
            audio_monitor,
            output_devices: Vec::new(),
            input_devices: Vec::new(),
            selected_output_id: config.render_device_id.clone(),
            selected_input_id: config.capture_device_id.clone(),
            volume: config.volume_percent,
            muted: config.muted,
            microphone_volume: config.microphone_percent,
            microphone_muted: config.microphone_muted,
            mic_peak: 0.0,
            audio_status: String::new(),
            test_tone_frequency: config.test_tone_frequency,
            tone_player: None,
            tone_status: "No test tone playing.".into(),
            anc_enabled: false,
            transparency_enabled: false,
            bass: 50.0,
            mid: 50.0,
            treble: 50.0,
            eq_preset: config.eq_preset.clone(),
            touch_left: "Play / Pause".into(),
            touch_right: "Next Track".into(),
            low_battery_threshold: config.low_battery_threshold,
            notifications: config.notifications,
            startup: config.startup,
            startup_status: String::new(),
        };

        app.reload_audio_endpoints();
        app.request_windows_refresh();
        crate::logging::info(
            "app",
            format!(
                "Started Earbuds Manager {} ({} output / {} input audio endpoints)",
                env!("CARGO_PKG_VERSION"),
                app.output_devices.len(),
                app.input_devices.len()
            ),
        );
        app
    }

    // ---------------------------------------------------------------------
    // State helpers
    // ---------------------------------------------------------------------

    fn persist(&mut self) {
        let config = AppConfig {
            dark_theme: self.theme == AppTheme::Dark,
            volume_percent: self.volume,
            muted: self.muted,
            microphone_percent: self.microphone_volume,
            microphone_muted: self.microphone_muted,
            render_device_id: self.selected_output_id.clone(),
            capture_device_id: self.selected_input_id.clone(),
            low_battery_threshold: self.low_battery_threshold,
            notifications: self.notifications,
            startup: self.startup,
            test_tone_frequency: self.test_tone_frequency,
            eq_preset: self.eq_preset.clone(),
        };
        if let Err(error) = config.save() {
            crate::logging::error("config", format!("Could not save configuration: {error}"));
        }
    }

    fn selected(&self) -> Option<&EarbudDevice> {
        self.devices.get(self.selected_device)
    }

    fn selected_address(&self) -> Option<String> {
        self.selected().map(|device| device.address.clone())
    }

    /// Re-merges BLE + Windows sources and keeps the selected device by its
    /// stable identity instead of by list index.
    fn rebuild_devices(&mut self) {
        let identity = self.selected().map(|device| device.identity_key());
        self.devices =
            bluetooth::merge_devices(self.ble_devices.clone(), self.windows_devices.clone());
        if let Some(index) = index_by_identity(&self.devices, identity.as_deref()) {
            self.selected_device = index;
        } else if self.devices.is_empty() {
            self.selected_device = 0;
        } else {
            self.selected_device = self.selected_device.min(self.devices.len() - 1);
        }
    }

    fn start_scan(&mut self) {
        if self.scanning {
            return;
        }
        self.scanning = true;
        self.scan_count += 1;
        self.ble_scan_warning = None;
        self.windows_scan_error = None;
        self.ble_error = None;
        self.scan_status =
            "Scanning for nearby BLE advertisements and devices paired with Windows (8 seconds)..."
                .into();
        crate::logging::info("bluetooth", format!("Scan request #{}", self.scan_count));

        self.ble_scan_pending = if self.ble_available && self.ble_service.send(BleCommand::Scan) {
            true
        } else {
            if self.ble_available {
                self.ble_scan_warning = Some("BLE service is not running.".into());
            }
            false
        };

        self.windows_scan_pending = true;
        let tx = self.windows_scan_tx.clone();
        let repaint = Arc::clone(&self.repaint);
        thread::spawn(move || {
            let result = scan_windows_bluetooth_devices().map_err(|error| format!("{error:#}"));
            let _ = tx.send(result);
            repaint();
        });

        self.check_scan_complete();
    }

    /// Receives the Windows enumeration half of a manual scan.
    fn receive_scan_result(&mut self) {
        while let Ok(result) = self.windows_scan_rx.try_recv() {
            self.windows_scan_pending = false;
            match result {
                Ok(devices) => {
                    self.windows_devices = devices;
                }
                Err(error) => {
                    crate::logging::warn("bluetooth", format!("Windows scan failed: {error}"));
                    self.windows_scan_error =
                        Some(format!("Windows Bluetooth scan failed: {error}"));
                }
            }
            self.check_scan_complete();
        }
    }

    fn check_scan_complete(&mut self) {
        if !self.scanning || self.ble_scan_pending || self.windows_scan_pending {
            return;
        }
        self.scanning = false;
        self.rebuild_devices();

        // A fresh scan invalidates cached device data and any in-flight reads
        // from the previous list.
        self.battery_cache.clear();
        self.firmware_cache.clear();
        self.battery_requests.cancel_all();
        self.firmware_requests.cancel_all();
        self.battery_notice = None;
        self.firmware_notice = None;

        let count = self.devices.len();
        let mut warnings = Vec::new();
        if let Some(warning) = self.ble_scan_warning.take() {
            warnings.push(warning);
        }
        if let Some(error) = self.windows_scan_error.take() {
            warnings.push(error);
        }

        let mut status = if count == 0 {
            "Scan completed. No Bluetooth devices were found. Pair your earbuds in Windows or put them in pairing mode, then scan again.".to_string()
        } else {
            format!("Scan completed. Found {count} Bluetooth device(s).")
        };
        if !warnings.is_empty() {
            status.push_str(" Warnings: ");
            status.push_str(&warnings.join(" | "));
        }
        self.scan_status = status;
        crate::logging::info(
            "bluetooth",
            format!(
                "Scan complete: {count} device(s), {} warning(s)",
                warnings.len()
            ),
        );
    }

    fn receive_ble_updates(&mut self) {
        while let Some(update) = self.ble_service.try_recv() {
            match update {
                BleUpdate::Device(device) => {
                    upsert_ble_device(&mut self.ble_devices, device);
                    self.rebuild_devices();
                }
                BleUpdate::ConnectionChanged { address, connected } => {
                    if let Some(device) = self
                        .ble_devices
                        .iter_mut()
                        .find(|device| normalize_address(&device.address) == address)
                    {
                        device.ble_connected = Some(connected);
                    }
                    self.rebuild_devices();
                }
                BleUpdate::ScanFinished { warning } => {
                    if let Some(warning) = warning {
                        self.ble_scan_warning = Some(warning);
                    }
                    self.ble_scan_pending = false;
                    self.check_scan_complete();
                }
                BleUpdate::ActionFinished { label, result } => {
                    self.action_busy = false;
                    match result {
                        Ok(()) => {
                            self.action_status = format!("{label} succeeded.");
                            crate::logging::info("device", format!("{label} succeeded"));
                        }
                        Err(error) => {
                            self.action_status = format!("{label} failed: {error}");
                            crate::logging::error("device", format!("{label} failed: {error}"));
                        }
                    }
                }
                BleUpdate::Fatal(error) => {
                    crate::logging::warn("bluetooth", &error);
                    self.ble_available = false;
                    self.ble_error = Some(error.clone());
                    if self.action_busy {
                        self.action_busy = false;
                        self.action_status = format!("BLE service stopped: {error}");
                    }
                    if self.ble_scan_pending {
                        self.ble_scan_pending = false;
                        self.ble_scan_warning = Some(error);
                        self.check_scan_complete();
                    }
                }
            }
        }
    }

    fn request_windows_refresh(&mut self) {
        let now = Instant::now();
        if let Some(started) = self.windows_refresh_started
            && now.saturating_duration_since(started) < WINDOWS_REFRESH_STUCK_AFTER
        {
            return;
        }
        self.windows_refresh_started = Some(now);
        let tx = self.windows_refresh_tx.clone();
        let repaint = Arc::clone(&self.repaint);
        thread::spawn(move || match scan_windows_bluetooth_devices() {
            Ok(devices) => {
                if tx.send(devices).is_ok() {
                    repaint();
                }
            }
            Err(error) => {
                crate::logging::warn(
                    "bluetooth",
                    format!("Automatic status refresh failed: {error:#}"),
                );
                repaint();
            }
        });
    }

    fn start_action(
        &mut self,
        label: &str,
        job: impl FnOnce() -> Result<(), String> + Send + 'static,
    ) {
        if self.action_busy {
            return;
        }
        self.action_busy = true;
        self.action_status = format!("{label}...");
        let tx = self.action_tx.clone();
        let label = label.to_string();
        let repaint = Arc::clone(&self.repaint);
        thread::spawn(move || {
            let result = job();
            let _ = tx.send(ActionOutcome { label, result });
            repaint();
        });
    }

    fn receive_action_result(&mut self) {
        let mut finished = false;
        while let Ok(outcome) = self.action_rx.try_recv() {
            finished = true;
            self.action_busy = false;
            match outcome.result {
                Ok(()) => {
                    self.action_status = format!("{} succeeded.", outcome.label);
                    crate::logging::info("device", format!("{} succeeded", outcome.label));
                }
                Err(error) => {
                    self.action_status = format!("{} failed: {error}", outcome.label);
                    crate::logging::error("device", format!("{} failed: {error}", outcome.label));
                }
            }
        }
        if finished {
            self.request_windows_refresh();
        }
    }

    fn queue_ble_action(&mut self, label: &str, command: BleCommand) {
        if self.action_busy {
            return;
        }
        if !self.ble_available || !self.ble_service.send(command) {
            self.action_status = format!("{label} failed: BLE service is not available.");
            return;
        }
        self.action_busy = true;
        self.action_status = format!("{label}...");
    }

    fn request_battery(&mut self, address: &str, force: bool) {
        if address.is_empty() {
            return;
        }
        if !force
            && let Some(cached) = self.battery_cache.get(address)
            && !cached.is_stale(BATTERY_CACHE_TTL)
        {
            return;
        }

        let now = Instant::now();
        let Some(generation) = self
            .battery_requests
            .begin(address, now, REQUEST_COOLDOWN, force)
        else {
            return;
        };
        self.battery_notice = None;

        let address = address.to_string();
        let tx = self.battery_tx.clone();
        let repaint = Arc::clone(&self.repaint);
        thread::spawn(move || {
            let report = read_battery(&address);
            let _ = tx.send((address, generation, report));
            repaint();
        });
    }

    fn refresh_battery(&mut self, address: &str) {
        self.battery_cache.remove(address);
        self.battery_requests.cancel(address);
        self.battery_requests.clear_cooldown(address);
        self.battery_notice = None;
        self.request_battery(address, true);
    }

    fn receive_battery_result(&mut self) {
        while let Ok((address, generation, report)) = self.battery_rx.try_recv() {
            if self.battery_requests.accept(&address, generation) {
                self.battery_cache
                    .insert(address, CachedBattery::new(report, Instant::now()));
            }
        }
    }

    fn request_firmware(&mut self, address: &str, force: bool) {
        if address.is_empty() {
            return;
        }
        if !force && self.firmware_cache.contains_key(address) {
            return;
        }
        let now = Instant::now();
        let Some(generation) = self
            .firmware_requests
            .begin(address, now, REQUEST_COOLDOWN, force)
        else {
            return;
        };
        self.firmware_notice = None;

        let address = address.to_string();
        let tx = self.firmware_tx.clone();
        let repaint = Arc::clone(&self.repaint);
        thread::spawn(move || {
            let info = read_gatt_device_info(&address);
            let _ = tx.send((address, generation, info));
            repaint();
        });
    }

    fn refresh_firmware(&mut self, address: &str) {
        self.firmware_cache.remove(address);
        self.firmware_requests.cancel(address);
        self.firmware_requests.clear_cooldown(address);
        self.firmware_notice = None;
        self.request_firmware(address, true);
    }

    fn receive_firmware_result(&mut self) {
        while let Ok((address, generation, info)) = self.firmware_rx.try_recv() {
            if self.firmware_requests.accept(&address, generation) {
                self.firmware_cache.insert(address, info);
            }
        }
    }

    fn expire_requests(&mut self, now: Instant) {
        for address in self.battery_requests.expire(now, REQUEST_TIMEOUT) {
            crate::logging::warn(
                "battery",
                format!("Battery request timed out for {address}"),
            );
            if self.selected_address().as_deref() == Some(address.as_str()) {
                self.battery_notice =
                    Some("Battery read timed out. Click Refresh to retry.".into());
            }
        }
        for address in self.firmware_requests.expire(now, REQUEST_TIMEOUT) {
            crate::logging::warn(
                "firmware",
                format!("Firmware request timed out for {address}"),
            );
            if self.selected_address().as_deref() == Some(address.as_str()) {
                self.firmware_notice = Some(
                    "Firmware information request timed out. Click Refresh Information to retry."
                        .into(),
                );
            }
        }
    }

    fn receive_audio_monitor(&mut self) {
        while let Some(update) = self.audio_monitor.try_recv() {
            match update {
                AudioMonitorUpdate::Endpoints { outputs, inputs } => {
                    self.apply_endpoint_lists(outputs, inputs);
                }
                AudioMonitorUpdate::MicPeak(peak) => {
                    self.mic_peak = peak;
                }
            }
        }
    }

    fn apply_endpoint_lists(&mut self, outputs: Vec<AudioEndpoint>, inputs: Vec<AudioEndpoint>) {
        if outputs != self.output_devices {
            self.output_devices = outputs;
            let still_valid = self
                .selected_output_id
                .as_ref()
                .is_some_and(|id| self.output_devices.iter().any(|device| &device.id == id));
            if !still_valid {
                let next = self
                    .output_devices
                    .iter()
                    .find(|device| device.is_default)
                    .or_else(|| self.output_devices.first())
                    .map(|device| device.id.clone());
                self.select_output_device(next, true);
            }
        }

        if inputs != self.input_devices {
            self.input_devices = inputs;
            let still_valid = self
                .selected_input_id
                .as_ref()
                .is_some_and(|id| self.input_devices.iter().any(|device| &device.id == id));
            if !still_valid {
                let next = self
                    .input_devices
                    .iter()
                    .find(|device| device.is_default)
                    .or_else(|| self.input_devices.first())
                    .map(|device| device.id.clone());
                self.select_input_device(next, true);
            }
        }
    }

    // ---------------------------------------------------------------------
    // Audio helpers (Core Audio / WASAPI)
    // ---------------------------------------------------------------------

    fn reload_audio_endpoints(&mut self) {
        match audio::list_output_devices() {
            Ok(devices) => {
                self.output_devices = devices;
                let current_valid = self
                    .selected_output_id
                    .as_ref()
                    .is_some_and(|id| self.output_devices.iter().any(|device| &device.id == id));
                let next_id = if current_valid {
                    self.selected_output_id.clone()
                } else {
                    self.output_devices
                        .iter()
                        .find(|device| device.is_default)
                        .or_else(|| self.output_devices.first())
                        .map(|device| device.id.clone())
                };
                self.select_output_device(next_id, false);
            }
            Err(error) => {
                self.audio_status = error.clone();
                crate::logging::warn("audio", error);
            }
        }

        match audio::list_input_devices() {
            Ok(devices) => {
                self.input_devices = devices;
                let current_valid = self
                    .selected_input_id
                    .as_ref()
                    .is_some_and(|id| self.input_devices.iter().any(|device| &device.id == id));
                let next_id = if current_valid {
                    self.selected_input_id.clone()
                } else {
                    self.input_devices
                        .iter()
                        .find(|device| device.is_default)
                        .or_else(|| self.input_devices.first())
                        .map(|device| device.id.clone())
                };
                self.select_input_device(next_id, false);
            }
            Err(error) => {
                self.audio_status = error.clone();
                crate::logging::warn("audio", error);
            }
        }
    }

    fn select_output_device(&mut self, id: Option<String>, persist: bool) {
        self.selected_output_id = id;
        if let Some(id) = self.selected_output_id.clone() {
            match audio::get_device_volume(&id) {
                Ok(scalar) => self.volume = (scalar * 100.0).clamp(0.0, 100.0),
                Err(error) => {
                    self.audio_status = error.clone();
                    crate::logging::warn("audio", error);
                }
            }
            match audio::get_device_mute(&id) {
                Ok(muted) => self.muted = muted,
                Err(error) => {
                    self.audio_status = error.clone();
                    crate::logging::warn("audio", error);
                }
            }
        }
        if persist {
            self.persist();
        }
    }

    fn select_input_device(&mut self, id: Option<String>, persist: bool) {
        self.selected_input_id = id;
        if let Some(id) = self.selected_input_id.clone() {
            match audio::get_device_volume(&id) {
                Ok(scalar) => self.microphone_volume = (scalar * 100.0).clamp(0.0, 100.0),
                Err(error) => {
                    self.audio_status = error.clone();
                    crate::logging::warn("audio", error);
                }
            }
            match audio::get_device_mute(&id) {
                Ok(muted) => self.microphone_muted = muted,
                Err(error) => {
                    self.audio_status = error.clone();
                    crate::logging::warn("audio", error);
                }
            }
        }
        if persist {
            self.persist();
        }
    }

    fn apply_output_volume(&mut self) {
        let Some(id) = self.selected_output_id.clone() else {
            self.audio_status = "No output device selected.".into();
            return;
        };
        match audio::set_device_volume(&id, self.volume / 100.0) {
            Ok(()) => {
                self.audio_status = format!("Output volume set to {:.0}%.", self.volume);
            }
            Err(error) => {
                self.audio_status = error.clone();
                crate::logging::warn("audio", error);
            }
        }
    }

    fn apply_output_mute(&mut self) {
        let Some(id) = self.selected_output_id.clone() else {
            return;
        };
        match audio::set_device_mute(&id, self.muted) {
            Ok(()) => {
                self.audio_status = if self.muted {
                    "Output muted.".into()
                } else {
                    "Output unmuted.".into()
                };
            }
            Err(error) => {
                self.audio_status = error.clone();
                crate::logging::warn("audio", error);
            }
        }
    }

    fn apply_microphone_volume(&mut self) {
        let Some(id) = self.selected_input_id.clone() else {
            self.audio_status = "No microphone selected.".into();
            return;
        };
        match audio::set_device_volume(&id, self.microphone_volume / 100.0) {
            Ok(()) => {
                self.audio_status =
                    format!("Microphone level set to {:.0}%.", self.microphone_volume);
            }
            Err(error) => {
                self.audio_status = error.clone();
                crate::logging::warn("audio", error);
            }
        }
    }

    fn apply_microphone_mute(&mut self) {
        let Some(id) = self.selected_input_id.clone() else {
            return;
        };
        match audio::set_device_mute(&id, self.microphone_muted) {
            Ok(()) => {
                self.audio_status = if self.microphone_muted {
                    "Microphone muted.".into()
                } else {
                    "Microphone unmuted.".into()
                };
            }
            Err(error) => {
                self.audio_status = error.clone();
                crate::logging::warn("audio", error);
            }
        }
    }

    fn output_device_name(&self) -> String {
        self.selected_output_id
            .as_ref()
            .and_then(|id| {
                self.output_devices
                    .iter()
                    .find(|device| &device.id == id)
                    .map(|device| device.name.clone())
            })
            .unwrap_or_else(|| "No output device".into())
    }

    fn play_test_tone(&mut self, channel: &str, left: bool, right: bool) {
        let Some(device_id) = self.selected_output_id.clone() else {
            self.tone_status = "No output device selected.".into();
            return;
        };
        // Dropping the previous player stops and joins its render thread first.
        self.tone_player = None;
        let device_name = self.output_device_name();
        match audio::play_test_tone(
            Some(&device_id),
            self.test_tone_frequency,
            1.0,
            left,
            right,
            1.5,
        ) {
            Ok(player) => {
                self.tone_player = Some(player);
                self.tone_status = format!(
                    "Playing {:.0} Hz test tone on {channel} via {device_name} (1.5 s).",
                    self.test_tone_frequency
                );
                crate::logging::info(
                    "audio",
                    format!(
                        "Playing test tone {:.0} Hz on {channel}",
                        self.test_tone_frequency
                    ),
                );
            }
            Err(error) => {
                self.tone_status = format!("Could not play test tone: {error}");
                crate::logging::error("audio", format!("Could not play test tone: {error}"));
            }
        }
    }

    fn stop_test_tone(&mut self, status: &str) {
        self.tone_player = None;
        self.tone_status = status.into();
    }

    // ---------------------------------------------------------------------
    // Theme helpers / widgets
    // ---------------------------------------------------------------------

    fn muted(ui: &egui::Ui) -> egui::Color32 {
        muted_text_color(ui.visuals().dark_mode)
    }

    fn accent(ui: &egui::Ui) -> egui::Color32 {
        accent_color(ui.visuals().dark_mode)
    }

    fn success(ui: &egui::Ui) -> egui::Color32 {
        success_color(ui.visuals().dark_mode)
    }

    fn warning(ui: &egui::Ui) -> egui::Color32 {
        if ui.visuals().dark_mode {
            egui::Color32::from_rgb(251, 191, 36)
        } else {
            egui::Color32::from_rgb(180, 83, 9)
        }
    }

    fn heading(ui: &mut egui::Ui, title: &str, subtitle: &str) {
        ui.label(egui::RichText::new(title).size(24.0).strong());
        ui.add_space(2.0);
        ui.label(
            egui::RichText::new(subtitle)
                .size(13.5)
                .color(Self::muted(ui)),
        );
        ui.add_space(16.0);
    }

    fn card<R>(ui: &mut egui::Ui, title: &str, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
        let visuals = ui.visuals().clone();
        egui::Frame::new()
            .fill(visuals.faint_bg_color)
            .stroke(visuals.widgets.noninteractive.bg_stroke)
            .corner_radius(egui::CornerRadius::same(12))
            .inner_margin(egui::Margin::same(16))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(
                    egui::RichText::new(title)
                        .size(12.5)
                        .strong()
                        .color(Self::muted(ui)),
                );
                ui.add_space(10.0);
                add_contents(ui)
            })
            .inner
    }

    fn alert_banner(ui: &mut egui::Ui, text: &str) {
        let fill = if ui.visuals().dark_mode {
            egui::Color32::from_rgb(48, 38, 16)
        } else {
            egui::Color32::from_rgb(255, 247, 221)
        };
        egui::Frame::new()
            .fill(fill)
            .stroke(egui::Stroke::new(1.0_f32, Self::warning(ui)))
            .corner_radius(egui::CornerRadius::same(12))
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(egui::RichText::new(text).strong().color(Self::warning(ui)));
            });
    }

    fn open_bluetooth_settings() {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "ms-settings:bluetooth"])
            .spawn();
    }

    fn open_sound_settings() {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "ms-settings:sound"])
            .spawn();
    }

    // ---------------------------------------------------------------------
    // SIDEBAR
    // ---------------------------------------------------------------------

    fn sidebar(&mut self, ctx: &egui::Context) {
        let sidebar_fill = ctx.style().visuals.window_fill;

        egui::SidePanel::left("sidebar")
            .resizable(false)
            .exact_width(232.0)
            .frame(
                egui::Frame::new()
                    .fill(sidebar_fill)
                    .inner_margin(egui::Margin {
                        left: 14,
                        right: 14,
                        top: 16,
                        bottom: 14,
                    }),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let badge_fill = if ui.visuals().dark_mode {
                        egui::Color32::from_rgb(34, 52, 86)
                    } else {
                        egui::Color32::from_rgb(224, 235, 255)
                    };
                    egui::Frame::new()
                        .fill(badge_fill)
                        .corner_radius(egui::CornerRadius::same(12))
                        .inner_margin(egui::Margin::symmetric(9, 7))
                        .show(ui, |ui| {
                            ui.label(egui::RichText::new("🎧").size(22.0));
                        });

                    ui.add_space(4.0);

                    ui.vertical(|ui| {
                        ui.add_space(2.0);
                        ui.label(egui::RichText::new("Earbuds").size(18.0).strong());
                        ui.label(
                            egui::RichText::new("MANAGER")
                                .size(10.0)
                                .strong()
                                .color(Self::muted(ui)),
                        );
                    });
                });

                ui.add_space(22.0);

                let section = |ui: &mut egui::Ui, text: &str| {
                    ui.label(
                        egui::RichText::new(text)
                            .size(10.5)
                            .strong()
                            .color(Self::muted(ui)),
                    );
                };

                section(ui, "WORKSPACE");
                ui.add_space(4.0);
                self.nav(ui, "▦", "Dashboard", Page::Dashboard);
                self.nav(ui, "◈", "Devices", Page::Devices);

                ui.add_space(16.0);

                section(ui, "AUDIO CONTROL");
                ui.add_space(4.0);
                self.nav(ui, "♫", "Audio", Page::Audio);
                self.nav(ui, "◉", "ANC & Transparency", Page::Anc);
                self.nav(ui, "≋", "Equalizer", Page::Equalizer);

                ui.add_space(16.0);

                section(ui, "DEVICE MANAGEMENT");
                ui.add_space(4.0);
                self.nav(ui, "▤", "Battery", Page::Battery);
                self.nav(ui, "⌘", "Touch Controls", Page::Touch);
                self.nav(ui, "↻", "Firmware", Page::Firmware);

                ui.add_space(16.0);

                self.nav(ui, "⚙", "Settings", Page::Settings);

                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION")))
                            .size(11.0)
                            .color(Self::muted(ui)),
                    );
                    ui.label(
                        egui::RichText::new("Rust Desktop Edition")
                            .size(12.0)
                            .color(Self::muted(ui)),
                    );
                    ui.add_space(6.0);
                    ui.separator();
                });
            });
    }

    fn nav(&mut self, ui: &mut egui::Ui, icon: &str, label: &str, page: Page) {
        let selected = self.page == page;
        let text = egui::RichText::new(format!("{icon}   {label}")).size(14.0);
        let button = egui::Button::selectable(selected, text);

        if ui.add_sized([ui.available_width(), 36.0], button).clicked() {
            self.page = page;
        }
    }

    // ---------------------------------------------------------------------
    // TOPBAR
    // ---------------------------------------------------------------------

    fn topbar(&mut self, ctx: &egui::Context) {
        let dark = ctx.style().visuals.dark_mode;
        let (connection_text, connection_color) = match self.selected() {
            Some(device) => {
                let badge = connection_badge(device);
                (
                    badge.text(),
                    if badge.is_connected() {
                        success_color(dark)
                    } else {
                        muted_text_color(dark)
                    },
                )
            }
            None => ("● Connection status unknown", muted_text_color(dark)),
        };

        egui::TopBottomPanel::top("topbar")
            .frame(
                egui::Frame::new()
                    .fill(ctx.style().visuals.panel_fill)
                    .inner_margin(egui::Margin {
                        left: 20,
                        right: 20,
                        top: 12,
                        bottom: 12,
                    }),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(self.title()).size(20.0).strong());

                    let badge_fill = if dark {
                        egui::Color32::from_rgb(28, 42, 68)
                    } else {
                        egui::Color32::from_rgb(224, 235, 255)
                    };
                    egui::Frame::new()
                        .fill(badge_fill)
                        .corner_radius(egui::CornerRadius::same(20))
                        .inner_margin(egui::Margin::symmetric(9, 3))
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new("BLUETOOTH SCANNER")
                                    .size(10.0)
                                    .strong()
                                    .color(Self::accent(ui)),
                            );
                        });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("◐  Theme").clicked() {
                            self.theme.toggle();
                            self.theme.apply(ctx);
                            self.persist();
                        }

                        if ui.button("⚙").clicked() {
                            self.page = Page::Settings;
                        }

                        let pill_fill = if dark {
                            egui::Color32::from_rgb(22, 27, 37)
                        } else {
                            egui::Color32::WHITE
                        };
                        egui::Frame::new()
                            .fill(pill_fill)
                            .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                            .corner_radius(egui::CornerRadius::same(20))
                            .inner_margin(egui::Margin::symmetric(12, 5))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new(connection_text)
                                        .size(12.5)
                                        .color(connection_color),
                                );
                            });
                    });
                });
            });
    }

    fn title(&self) -> &'static str {
        match self.page {
            Page::Dashboard => "Dashboard",
            Page::Devices => "Bluetooth Devices",
            Page::Audio => "Audio Settings",
            Page::Anc => "Noise Control",
            Page::Equalizer => "Equalizer",
            Page::Battery => "Battery Status",
            Page::Touch => "Touch Controls",
            Page::Firmware => "Firmware",
            Page::Settings => "Application Settings",
        }
    }

    // ---------------------------------------------------------------------
    // DASHBOARD
    // ---------------------------------------------------------------------

    fn dashboard(&mut self, ui: &mut egui::Ui) {
        Self::heading(
            ui,
            "Welcome to Earbuds Manager",
            "Manage your wireless audio devices from one place.",
        );

        if let Some(alert) = self.low_battery_alert() {
            Self::alert_banner(ui, &alert);
            ui.add_space(12.0);
        }

        let wide = ui.available_width() >= 820.0;
        if wide {
            ui.columns(3, |columns| {
                self.dashboard_selected_card(&mut columns[0]);
                self.dashboard_bluetooth_card(&mut columns[1]);
                self.dashboard_count_card(&mut columns[2]);
            });
        } else {
            self.dashboard_selected_card(ui);
            ui.add_space(12.0);
            self.dashboard_bluetooth_card(ui);
            ui.add_space(12.0);
            self.dashboard_count_card(ui);
        }

        ui.add_space(16.0);

        if wide {
            ui.columns(2, |columns| {
                self.dashboard_earbuds_card(&mut columns[0]);
                self.dashboard_controls_card(&mut columns[1]);
            });
        } else {
            self.dashboard_earbuds_card(ui);
            ui.add_space(12.0);
            self.dashboard_controls_card(ui);
        }

        ui.add_space(16.0);

        let scan_count = self.scan_count;
        let refresh_count = self.windows_refresh_count;
        let scan_status = self.scan_status.clone();
        let action_status = self.action_status.clone();
        Self::card(ui, "Recent Activity", |ui| {
            ui.label("Application started.");
            ui.label(format!("Scan requests: {scan_count}"));
            ui.label(format!("Automatic status refreshes: {refresh_count}"));
            ui.label(scan_status);
            if !action_status.is_empty() {
                ui.label(action_status);
            }
        });
    }

    fn low_battery_alert(&self) -> Option<String> {
        if !self.notifications {
            return None;
        }
        let device = self.selected()?;
        let cached = self.battery_cache.get(&device.address)?;
        if cached.report.is_low(self.low_battery_threshold) {
            Some(format!(
                "Low battery: {} is at {}% (alert threshold {}%).",
                device.name,
                cached.report.lowest_level().unwrap_or(0),
                self.low_battery_threshold
            ))
        } else {
            None
        }
    }

    fn dashboard_selected_card(&self, ui: &mut egui::Ui) {
        let selected_name = self
            .selected()
            .map(|d| d.name.clone())
            .unwrap_or_else(|| "No device".into());
        let selected_connection = self
            .selected()
            .map(|device| connection_badge(device).text())
            .unwrap_or("Connection status unknown");
        Self::card(ui, "Selected Device", |ui| {
            ui.heading(&selected_name);
            ui.label(selected_connection);
        });
    }

    fn dashboard_bluetooth_card(&self, ui: &mut egui::Ui) {
        Self::card(ui, "Bluetooth", |ui| {
            ui.heading("Windows Bluetooth");
            ui.label("System-managed radio");
        });
    }

    fn dashboard_count_card(&self, ui: &mut egui::Ui) {
        Self::card(ui, "Device Count", |ui| {
            ui.heading(self.devices.len().to_string());
            ui.label("Devices found in latest Bluetooth scan");
        });
    }

    fn dashboard_earbuds_card(&self, ui: &mut egui::Ui) {
        Self::card(ui, "My Earbuds", |ui| {
            if let Some(d) = self.selected() {
                ui.heading(&d.name);
                ui.label(format!("Brand: {}", d.brand));
                ui.label(format!("Model: {}", d.model));
                ui.label(format!("Address: {}", d.display_address()));
                ui.label(format!("Transport: {}", d.transport));
                let paired = match d.paired {
                    Some(true) => "Paired",
                    Some(false) => "Not paired",
                    None => "N/A",
                };
                ui.label(format!("Paired: {paired}"));
                ui.label(format!("Signal strength: {}", d.rssi_label()));
                if let Some(secondary) = d.secondary_ble_badge() {
                    ui.label(secondary);
                }

                ui.add_space(8.0);

                let battery = self
                    .battery_cache
                    .get(&d.address)
                    .map(|cached| cached.report.overall_label())
                    .unwrap_or_else(|| "N/A".into());
                ui.label(format!("Battery: {battery}"));
            } else {
                ui.label("No device selected.");
            }
        });
    }

    fn dashboard_controls_card(&mut self, ui: &mut egui::Ui) {
        let has_output = self.selected_output_id.is_some();
        let (supports_anc, supports_transparency) = self
            .selected()
            .map(|d| (d.supports_anc, d.supports_transparency))
            .unwrap_or((false, false));

        Self::card(ui, "Quick Controls", |ui| {
            ui.label(format!("Output Device: {}", self.output_device_name()));

            let mut volume_changed = false;
            let mut persist_volume = false;
            ui.add_enabled_ui(has_output, |ui| {
                let response = ui.add(
                    egui::Slider::new(&mut self.volume, 0.0..=100.0)
                        .text("Output Volume")
                        .suffix("%"),
                );
                volume_changed = response.changed();
                persist_volume = response.drag_stopped();
            });
            if volume_changed {
                self.apply_output_volume();
            }
            if persist_volume {
                self.persist();
            }

            let mut mute_changed = false;
            ui.add_enabled_ui(has_output, |ui| {
                mute_changed = ui.checkbox(&mut self.muted, "Mute output").changed();
            });
            if mute_changed {
                self.apply_output_mute();
                self.persist();
            }

            ui.add_space(8.0);

            let anc_changed = ui
                .add_enabled(
                    supports_anc,
                    egui::Checkbox::new(&mut self.anc_enabled, "Noise Cancellation"),
                )
                .changed();
            let _ = anc_changed;
            let transparency_changed = ui
                .add_enabled(
                    supports_transparency,
                    egui::Checkbox::new(&mut self.transparency_enabled, "Transparency Mode"),
                )
                .changed();
            let _ = transparency_changed;

            ui.label(
                egui::RichText::new(
                    "ANC and transparency stay disabled unless a documented device protocol is available.",
                )
                .small()
                .color(Self::muted(ui)),
            );
        });
    }

    // ---------------------------------------------------------------------
    // DEVICES
    // ---------------------------------------------------------------------

    fn devices_page(&mut self, ui: &mut egui::Ui) {
        Self::heading(ui, "Bluetooth Devices", "Discover and manage your earbuds.");

        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    !self.scanning,
                    egui::Button::new("↻ Scan Bluetooth Devices"),
                )
                .clicked()
            {
                self.start_scan();
            }

            if ui
                .add_enabled(!self.scanning, egui::Button::new("Refresh Status"))
                .clicked()
            {
                self.request_windows_refresh();
            }

            if ui.button("Open Bluetooth Settings").clicked() {
                Self::open_bluetooth_settings();
            }
        });

        ui.add_space(12.0);

        ui.label(
            egui::RichText::new(&self.scan_status)
                .size(13.0)
                .color(if self.scanning {
                    Self::accent(ui)
                } else {
                    Self::muted(ui)
                }),
        );
        if self.scanning {
            ui.spinner();
        }

        if !self.action_status.is_empty() {
            ui.horizontal(|ui| {
                if self.action_busy {
                    ui.spinner();
                }
                ui.label(
                    egui::RichText::new(&self.action_status)
                        .size(13.0)
                        .color(Self::muted(ui)),
                );
            });
        }

        if let Some(error) = &self.ble_error {
            ui.label(
                egui::RichText::new(format!(
                    "{error} — Classic Bluetooth audio devices still refresh from Windows; BLE scan and GATT actions are unavailable."
                ))
                .size(12.5)
                .color(Self::muted(ui)),
            );
        }

        let mut selected = self.selected_device;
        let mut pending_action: Option<DeviceAction> = None;

        if self.devices.is_empty() {
            ui.add_space(12.0);
            ui.label(
                "No Bluetooth devices loaded yet. Click Scan Bluetooth Devices to discover nearby BLE advertisements and devices paired with Windows.",
            );
        }

        for (index, device) in self.devices.iter().enumerate() {
            let badge = connection_badge(device);
            let (status_text, status_color) = (
                badge.text(),
                if badge.is_connected() {
                    Self::success(ui)
                } else {
                    Self::muted(ui)
                },
            );
            let secondary_ble_badge = device.secondary_ble_badge();
            let paired_text = match device.paired {
                Some(true) => "Paired",
                Some(false) => "Not paired",
                None => "N/A",
            };
            let battery_text = self
                .battery_cache
                .get(&device.address)
                .map(|cached| cached.report.overall_label())
                .unwrap_or_else(|| "N/A".into());
            let is_selected = index == self.selected_device;
            let action_busy = self.action_busy;
            let visuals = ui.visuals().clone();

            egui::Frame::new()
                .fill(visuals.faint_bg_color)
                .stroke(if is_selected {
                    egui::Stroke::new(1.5_f32, Self::accent(ui))
                } else {
                    visuals.widgets.noninteractive.bg_stroke
                })
                .corner_radius(egui::CornerRadius::same(12))
                .inner_margin(egui::Margin::same(14))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.heading(format!("🎧 {}", device.name));
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} • {} • {}",
                                    device.brand, device.transport, paired_text
                                ))
                                .color(Self::muted(ui)),
                            );
                            ui.label(egui::RichText::new(device.display_address()).color(Self::muted(ui)));
                            ui.label(
                                egui::RichText::new(format!(
                                    "Signal strength: {}  •  Battery: {}",
                                    device.rssi_label(),
                                    battery_text
                                ))
                                .color(Self::muted(ui)),
                            );
                            if let Some(secondary) = secondary_ble_badge {
                                ui.label(
                                    egui::RichText::new(secondary)
                                        .size(12.0)
                                        .color(Self::muted(ui)),
                                );
                            }
                        });

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(egui::RichText::new(status_text).color(status_color));

                            if is_selected {
                                ui.add_enabled(false, egui::Button::new("Selected"));
                            } else if ui.button("Select").clicked() {
                                selected = index;
                            }
                        });
                    });

                    if is_selected {
                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            match device.source {
                                DeviceSource::Windows => {
                                    if let Some(windows_id) = &device.windows_id {
                                        if device.paired == Some(false)
                                            && ui
                                                .add_enabled(!action_busy, egui::Button::new("Pair"))
                                                .clicked()
                                        {
                                            pending_action =
                                                Some(DeviceAction::Pair(windows_id.clone()));
                                        } else if device.paired == Some(true)
                                            && ui
                                                .add_enabled(!action_busy, egui::Button::new("Unpair"))
                                                .clicked()
                                        {
                                            pending_action =
                                                Some(DeviceAction::Unpair(windows_id.clone()));
                                        }
                                    }

                                    let connect_label = if device.connected == Some(true) {
                                        "Disconnect"
                                    } else {
                                        "Connect"
                                    };
                                    ui.add_enabled(false, egui::Button::new(connect_label))
                                        .on_disabled_hover_text(
                                            "Windows does not expose Classic Bluetooth audio connect/disconnect to desktop apps. Use Pair/Unpair or Windows Bluetooth settings.",
                                        );

                                    if ui.button("Bluetooth Settings").clicked() {
                                        pending_action = Some(DeviceAction::OpenBluetoothSettings);
                                    }

                                    ui.label(
                                        egui::RichText::new(
                                            "Classic audio connection is managed by Windows; pairing is available here.",
                                        )
                                        .color(Self::muted(ui)),
                                    );
                                }
                                DeviceSource::Ble => {
                                    if device.ble_connected == Some(true) {
                                        if ui
                                            .add_enabled(
                                                !action_busy,
                                                egui::Button::new("Disconnect (BLE)"),
                                            )
                                            .clicked()
                                        {
                                            pending_action = Some(DeviceAction::DisconnectBle(
                                                device.address.clone(),
                                            ));
                                        }
                                    } else if ui
                                        .add_enabled(
                                            !action_busy,
                                            egui::Button::new("Connect (BLE)"),
                                        )
                                        .clicked()
                                    {
                                        pending_action = Some(DeviceAction::ConnectBle(
                                            device.address.clone(),
                                        ));
                                    }

                                    ui.label(
                                        egui::RichText::new(
                                            "BLE GATT state is tracked via btleplug events and is separate from Classic Bluetooth audio connections.",
                                        )
                                        .color(Self::muted(ui)),
                                    );
                                }
                            }
                        });
                    }
                });

            ui.add_space(10.0);
        }

        self.selected_device = selected;

        if let Some(action) = pending_action {
            match action {
                DeviceAction::Pair(id) => {
                    self.start_action("Pair device", move || pair_windows_device(&id));
                }
                DeviceAction::Unpair(id) => {
                    self.start_action("Unpair device", move || unpair_windows_device(&id));
                }
                DeviceAction::ConnectBle(address) => {
                    self.queue_ble_action("Connect BLE device", BleCommand::Connect(address));
                }
                DeviceAction::DisconnectBle(address) => {
                    self.queue_ble_action("Disconnect BLE device", BleCommand::Disconnect(address));
                }
                DeviceAction::OpenBluetoothSettings => Self::open_bluetooth_settings(),
            }
        }
    }

    // ---------------------------------------------------------------------
    // AUDIO
    // ---------------------------------------------------------------------

    fn audio_page(&mut self, ui: &mut egui::Ui) {
        Self::heading(
            ui,
            "Audio Settings",
            "Select Windows audio endpoints and control real system volume.",
        );

        // Output device + volume
        Self::card(ui, "Output Device", |ui| {
            let mut chosen_output: Option<String> = None;
            let current_name = self.output_device_name();
            egui::ComboBox::from_id_salt("output_device")
                .width(260.0)
                .selected_text(current_name)
                .show_ui(ui, |ui| {
                    if self.output_devices.is_empty() {
                        ui.label("No output devices found.");
                    }
                    for device in &self.output_devices {
                        let selected =
                            self.selected_output_id.as_deref() == Some(device.id.as_str());
                        let label = if device.is_default {
                            format!("{} (default)", device.name)
                        } else {
                            device.name.clone()
                        };
                        if ui.selectable_label(selected, label).clicked() {
                            chosen_output = Some(device.id.clone());
                        }
                    }
                });
            if let Some(id) = chosen_output {
                self.select_output_device(Some(id), true);
            }

            ui.add_space(8.0);

            let has_output = self.selected_output_id.is_some();
            let mut volume_changed = false;
            let mut persist_volume = false;
            let mut mute_changed = false;

            ui.add_enabled_ui(has_output, |ui| {
                let response = ui.add(
                    egui::Slider::new(&mut self.volume, 0.0..=100.0)
                        .text("Volume")
                        .suffix("%"),
                );
                volume_changed = response.changed();
                persist_volume = response.drag_stopped();
                mute_changed = ui.checkbox(&mut self.muted, "Mute output").changed();
            });

            if volume_changed {
                self.apply_output_volume();
            }
            if mute_changed {
                self.apply_output_mute();
            }
            if persist_volume || mute_changed {
                self.persist();
            }

            if !has_output {
                ui.label(
                    egui::RichText::new("No active Windows output device was found.")
                        .color(Self::muted(ui)),
                );
            }

            if ui.button("↻ Refresh Audio Devices").clicked() {
                self.reload_audio_endpoints();
            }

            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(
                    "Volume and mute are applied through the Windows Core Audio endpoint API.",
                )
                .small()
                .color(Self::muted(ui)),
            );
        });

        ui.add_space(12.0);

        // Sound test
        Self::card(ui, "Sound Test", |ui| {
            ui.label("Play a short tone through the selected output device.");
            ui.add(
                egui::Slider::new(&mut self.test_tone_frequency, 100.0..=4000.0)
                    .text("Frequency")
                    .suffix(" Hz"),
            );
            ui.add_space(8.0);

            let has_output = self.selected_output_id.is_some();
            ui.horizontal(|ui| {
                ui.add_enabled_ui(has_output, |ui| {
                    if ui.button("Play Left").clicked() {
                        self.play_test_tone("Left channel", true, false);
                    }
                    if ui.button("Play Right").clicked() {
                        self.play_test_tone("Right channel", false, true);
                    }
                    if ui.button("Play Both").clicked() {
                        self.play_test_tone("Both channels", true, true);
                    }
                    if ui.button("Stop").clicked() {
                        self.stop_test_tone("Test tone stopped.");
                    }
                });
                if !has_output {
                    ui.label(
                        egui::RichText::new("No output device selected.").color(Self::muted(ui)),
                    );
                }
            });

            ui.label(egui::RichText::new(&self.tone_status).color(Self::muted(ui)));
            ui.label(
                egui::RichText::new("Test tones are rendered with WASAPI (shared mode) directly to the selected output device; loudness follows the device volume.")
                    .small()
                    .color(Self::muted(ui)),
            );
        });

        ui.add_space(12.0);

        // Microphone
        Self::card(ui, "Microphone", |ui| {
            let mut chosen_input: Option<String> = None;
            let current_name = self
                .selected_input_id
                .as_ref()
                .and_then(|id| {
                    self.input_devices
                        .iter()
                        .find(|device| &device.id == id)
                        .map(|device| device.name.clone())
                })
                .unwrap_or_else(|| "No microphone".into());

            egui::ComboBox::from_id_salt("input_device")
                .width(260.0)
                .selected_text(current_name)
                .show_ui(ui, |ui| {
                    if self.input_devices.is_empty() {
                        ui.label("No input devices found.");
                    }
                    for device in &self.input_devices {
                        let selected =
                            self.selected_input_id.as_deref() == Some(device.id.as_str());
                        let label = if device.is_default {
                            format!("{} (default)", device.name)
                        } else {
                            device.name.clone()
                        };
                        if ui.selectable_label(selected, label).clicked() {
                            chosen_input = Some(device.id.clone());
                        }
                    }
                });
            if let Some(id) = chosen_input {
                self.select_input_device(Some(id), true);
            }

            ui.add_space(8.0);

            let has_input = self.selected_input_id.is_some();
            let mut mic_changed = false;
            let mut mic_mute_changed = false;
            let mut persist_mic = false;

            ui.add_enabled_ui(has_input, |ui| {
                let response = ui.add(
                    egui::Slider::new(&mut self.microphone_volume, 0.0..=100.0)
                        .text("Input level")
                        .suffix("%"),
                );
                mic_changed = response.changed();
                persist_mic = response.drag_stopped();
                mic_mute_changed = ui
                    .checkbox(&mut self.microphone_muted, "Mute microphone")
                    .changed();
            });

            if mic_changed {
                self.apply_microphone_volume();
            }
            if mic_mute_changed {
                self.apply_microphone_mute();
            }
            if persist_mic || mic_mute_changed {
                self.persist();
            }

            if !has_input {
                ui.label(
                    egui::RichText::new("No active Windows recording device was found.")
                        .color(Self::muted(ui)),
                );
            } else {
                ui.add_space(8.0);
                let peak = self.mic_peak.clamp(0.0, 1.0);
                ui.horizontal(|ui| {
                    ui.label("Live peak level");
                    ui.add(
                        egui::ProgressBar::new(peak)
                            .desired_width(180.0)
                            .text(format!("{:.0}%", peak * 100.0)),
                    );
                });
            }

            ui.label(
                egui::RichText::new("Input level controls the Windows capture endpoint volume; live peak is read from the Windows Core Audio meter (IAudioMeterInformation) while this page is open.")
                    .small()
                    .color(Self::muted(ui)),
            );
        });

        ui.add_space(12.0);

        if !self.audio_status.is_empty() {
            ui.label(egui::RichText::new(&self.audio_status).color(Self::muted(ui)));
            ui.add_space(8.0);
        }

        Self::card(ui, "Windows Audio", |ui| {
            if ui.button("Open Windows Sound Settings").clicked() {
                Self::open_sound_settings();
            }
        });
    }

    // ---------------------------------------------------------------------
    // ANC
    // ---------------------------------------------------------------------

    fn anc_page(&mut self, ui: &mut egui::Ui) {
        Self::heading(ui, "Noise Control", "Manage ANC and transparency modes.");

        let supports_anc = self.selected().is_some_and(|d| d.supports_anc);
        let supports_transparency = self.selected().is_some_and(|d| d.supports_transparency);
        let capability_note = self
            .selected()
            .map(|d| d.capability_note.clone())
            .unwrap_or_default();

        Self::card(ui, "Noise Cancellation", |ui| {
            ui.add_enabled(
                supports_anc,
                egui::Checkbox::new(&mut self.anc_enabled, "Enable ANC"),
            );

            if !supports_anc {
                ui.label("ANC is unavailable for this device.");
            }
        });

        ui.add_space(12.0);

        Self::card(ui, "Transparency", |ui| {
            ui.add_enabled(
                supports_transparency,
                egui::Checkbox::new(&mut self.transparency_enabled, "Enable Transparency Mode"),
            );

            if !supports_transparency {
                ui.label("Transparency is unavailable for this device.");
            }
        });

        ui.add_space(12.0);

        ui.label(egui::RichText::new(capability_note).color(Self::muted(ui)));
    }

    // ---------------------------------------------------------------------
    // EQUALIZER
    // ---------------------------------------------------------------------

    fn equalizer_page(&mut self, ui: &mut egui::Ui) {
        Self::heading(ui, "Equalizer", "Customize the sound profile.");

        let supports_eq = self.selected().is_some_and(|d| d.supports_eq);
        let capability_note = self
            .selected()
            .map(|d| d.capability_note.clone())
            .unwrap_or_default();

        ui.add_enabled_ui(supports_eq, |ui| {
            Self::card(ui, "Presets", |ui| {
                egui::ComboBox::from_id_salt("eq_preset")
                    .selected_text(&self.eq_preset)
                    .show_ui(ui, |ui| {
                        for preset in [
                            "Balanced",
                            "Bass Boost",
                            "Treble Boost",
                            "Vocal",
                            "Classical",
                            "Custom",
                        ] {
                            ui.selectable_value(&mut self.eq_preset, preset.to_string(), preset);
                        }
                    });
            });

            ui.add_space(12.0);

            Self::card(ui, "Frequency Controls", |ui| {
                ui.add(egui::Slider::new(&mut self.bass, 0.0..=100.0).text("Bass"));
                ui.add(egui::Slider::new(&mut self.mid, 0.0..=100.0).text("Mid"));
                ui.add(egui::Slider::new(&mut self.treble, 0.0..=100.0).text("Treble"));
            });
        });

        if !supports_eq {
            ui.label("Equalizer is unavailable for this device.");
        }

        ui.add_space(12.0);

        ui.label(egui::RichText::new(capability_note).color(Self::muted(ui)));
    }

    // ---------------------------------------------------------------------
    // BATTERY
    // ---------------------------------------------------------------------

    fn battery_page(&mut self, ui: &mut egui::Ui) {
        Self::heading(
            ui,
            "Battery Status",
            "Battery information for the selected device.",
        );

        if let Some(alert) = self.low_battery_alert() {
            Self::alert_banner(ui, &alert);
            ui.add_space(12.0);
        }

        let selected = self
            .selected()
            .map(|d| (d.name.clone(), d.address.clone(), d.connected));

        let mut refresh_address: Option<String> = None;

        if let Some((name, address, connected)) = selected {
            let loading = self.battery_requests.is_in_flight(&address);
            let cached = self.battery_cache.get(&address).copied();
            let notice = self.battery_notice.clone();

            Self::card(ui, "Battery Information", |ui| {
                ui.heading(&name);

                match cached {
                    Some(cached) => {
                        let report = cached.report;
                        if let Some(overall) = report.overall {
                            ui.add(
                                egui::ProgressBar::new(overall as f32 / 100.0)
                                    .text(format!("Overall: {overall}%")),
                            );
                        } else {
                            ui.label(format!("Overall battery: {}", report.overall_label()));
                        }

                        ui.add_space(8.0);

                        egui::Grid::new("battery_components")
                            .num_columns(2)
                            .spacing([24.0, 6.0])
                            .show(ui, |ui| {
                                ui.label("Left earbud");
                                ui.label(report.left_label());
                                ui.end_row();
                                ui.label("Right earbud");
                                ui.label(report.right_label());
                                ui.end_row();
                                ui.label("Charging case");
                                ui.label(report.case_label());
                                ui.end_row();
                                ui.label("Source");
                                ui.label(report.source.label());
                                ui.end_row();
                            });

                        if !report.is_available() {
                            ui.add_space(4.0);
                            ui.label(
                                "This device does not report battery to Windows or through the standard GATT Battery Service.",
                            );
                            if connected == Some(true) {
                                ui.label(
                                    "Classic Bluetooth audio devices usually report left/right/case battery only through a manufacturer-specific protocol.",
                                );
                            }
                        } else if report.left.is_none()
                            && report.right.is_none()
                            && report.case.is_none()
                        {
                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new(
                                    "Left / right / case values are shown as N/A: this device does not expose per-component battery to Windows or GATT.",
                                )
                                .color(Self::muted(ui)),
                            );
                        }
                    }
                    None if loading => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Reading battery level...");
                        });
                    }
                    None => {
                        ui.label("Battery level has not been read yet.");
                    }
                }

                if let Some(notice) = &notice {
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(notice).color(Self::warning(ui)));
                }

                ui.add_space(8.0);

                if ui.button("↻ Refresh").clicked() {
                    refresh_address = Some(address.clone());
                }
            });
        } else {
            ui.label("No device selected.");
        }

        if let Some(address) = refresh_address {
            self.refresh_battery(&address);
        }

        ui.add_space(8.0);

        ui.label(
            egui::RichText::new(
                "N/A means the device does not expose this value; battery values are never fabricated.",
            )
            .color(Self::muted(ui)),
        );
    }

    // ---------------------------------------------------------------------
    // TOUCH CONTROLS
    // ---------------------------------------------------------------------

    fn touch_page(&mut self, ui: &mut egui::Ui) {
        Self::heading(ui, "Touch Controls", "Configure earbud touch gestures.");

        let capability_note = self
            .selected()
            .map(|d| d.capability_note.clone())
            .unwrap_or_default();

        ui.add_enabled_ui(false, |ui| {
            Self::card(ui, "Left Earbud", |ui| {
                ui.label("Single / Double Tap");
                egui::ComboBox::from_id_salt("touch_left")
                    .selected_text(&self.touch_left)
                    .show_ui(ui, |ui| {
                        for action in [
                            "Play / Pause",
                            "Next Track",
                            "Previous Track",
                            "Volume Up",
                            "Volume Down",
                            "Assistant",
                        ] {
                            ui.selectable_value(&mut self.touch_left, action.to_string(), action);
                        }
                    });
            });

            ui.add_space(12.0);

            Self::card(ui, "Right Earbud", |ui| {
                ui.label("Single / Double Tap");
                egui::ComboBox::from_id_salt("touch_right")
                    .selected_text(&self.touch_right)
                    .show_ui(ui, |ui| {
                        for action in [
                            "Play / Pause",
                            "Next Track",
                            "Previous Track",
                            "Volume Up",
                            "Volume Down",
                            "Assistant",
                        ] {
                            ui.selectable_value(&mut self.touch_right, action.to_string(), action);
                        }
                    });
            });
        });

        ui.add_space(12.0);

        ui.label(
            egui::RichText::new("Touch controls are disabled: no documented touch-control protocol is implemented for this device.")
                .color(Self::muted(ui)),
        );
        if !capability_note.is_empty() {
            ui.label(egui::RichText::new(capability_note).color(Self::muted(ui)));
        }
    }

    // ---------------------------------------------------------------------
    // FIRMWARE
    // ---------------------------------------------------------------------

    fn firmware_page(&mut self, ui: &mut egui::Ui) {
        Self::heading(ui, "Firmware", "Device firmware information.");

        let selected = self.selected().map(|d| (d.name.clone(), d.address.clone()));
        let mut refresh_address: Option<String> = None;

        if let Some((name, address)) = selected {
            let loading = self.firmware_requests.is_in_flight(&address);
            let cached = self.firmware_cache.get(&address).cloned();
            let notice = self.firmware_notice.clone();

            Self::card(ui, "Firmware Information", |ui| {
                ui.heading(&name);

                match cached {
                    Some(Some(info)) => {
                        egui::Grid::new("firmware_info")
                            .num_columns(2)
                            .spacing([24.0, 6.0])
                            .show(ui, |ui| {
                                ui.label("Manufacturer");
                                ui.label(info.manufacturer.clone().unwrap_or_else(|| "N/A".into()));
                                ui.end_row();
                                ui.label("Model");
                                ui.label(info.model.clone().unwrap_or_else(|| "N/A".into()));
                                ui.end_row();
                                ui.label("Firmware revision");
                                ui.label(info.firmware_label());
                                ui.end_row();
                                ui.label("Hardware revision");
                                ui.label(info.hardware_label());
                                ui.end_row();
                            });
                    }
                    Some(None) => {
                        ui.label("Firmware version: N/A");
                        ui.label("Hardware revision: N/A");
                        ui.label(
                            egui::RichText::new(
                                "The device does not expose the standard GATT Device Information Service (0x180A) to this PC.",
                            )
                            .color(Self::muted(ui)),
                        );
                    }
                    None if loading => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Reading GATT device information...");
                        });
                    }
                    None => {
                        ui.label("Firmware version: N/A");
                        ui.label("Hardware revision: N/A");
                    }
                }

                if let Some(notice) = &notice {
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(notice).color(Self::warning(ui)));
                }

                ui.add_space(8.0);

                if ui.button("↻ Refresh Information").clicked() {
                    refresh_address = Some(address.clone());
                }

                ui.add_enabled(false, egui::Button::new("Check for Firmware Updates"));

                ui.label("Update status: Not supported");
                ui.label(
                    egui::RichText::new(
                        "Firmware updates are disabled: no documented firmware-update protocol is implemented for this device.",
                    )
                    .color(Self::muted(ui)),
                );
            });
        } else {
            ui.label("No device selected.");
        }

        if let Some(address) = refresh_address {
            self.refresh_firmware(&address);
        }
    }

    // ---------------------------------------------------------------------
    // SETTINGS
    // ---------------------------------------------------------------------

    fn settings_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        Self::heading(ui, "Settings", "Customize your application.");

        let is_dark = self.theme == AppTheme::Dark;
        Self::card(ui, "Appearance", |ui| {
            ui.horizontal(|ui| {
                if ui
                    .add(egui::Button::selectable(is_dark, "Dark Theme"))
                    .clicked()
                    && !is_dark
                {
                    self.theme = AppTheme::Dark;
                    self.theme.apply(ctx);
                    self.persist();
                }

                if ui
                    .add(egui::Button::selectable(!is_dark, "Light Theme"))
                    .clicked()
                    && is_dark
                {
                    self.theme = AppTheme::Light;
                    self.theme.apply(ctx);
                    self.persist();
                }
            });
        });

        ui.add_space(12.0);

        let mut preferences_changed = false;
        let mut startup_toggled: Option<bool> = None;

        Self::card(ui, "Preferences", |ui| {
            preferences_changed |= ui
                .checkbox(&mut self.notifications, "Show in-app low-battery alerts")
                .changed();

            ui.add(
                egui::Slider::new(&mut self.low_battery_threshold, 5..=50)
                    .text("Low-battery threshold")
                    .suffix("%"),
            );

            if ui
                .checkbox(&mut self.startup, "Start application with Windows")
                .changed()
            {
                startup_toggled = Some(self.startup);
            }

            if !self.startup_status.is_empty() {
                ui.label(egui::RichText::new(&self.startup_status).color(Self::muted(ui)));
            }
        });

        if let Some(enabled) = startup_toggled {
            match crate::config::set_startup_enabled(enabled) {
                Ok(()) => {
                    self.startup_status = if enabled {
                        "Windows startup enabled.".into()
                    } else {
                        "Windows startup disabled.".into()
                    };
                    preferences_changed = true;
                }
                Err(error) => {
                    self.startup = !enabled;
                    self.startup_status = error.clone();
                    crate::logging::warn("config", error);
                }
            }
        }

        if preferences_changed {
            self.persist();
        }

        ui.add_space(12.0);

        Self::card(ui, "About", |ui| {
            ui.heading("Earbuds Manager");
            ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
            ui.label("Built with Rust, egui/eframe, btleplug and Windows APIs");
        });
    }

    // ---------------------------------------------------------------------
    // CONTENT ROUTER
    // ---------------------------------------------------------------------

    fn content(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(ctx.style().visuals.panel_fill)
                    .inner_margin(egui::Margin {
                        left: 20,
                        right: 20,
                        top: 16,
                        bottom: 16,
                    }),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    match self.page {
                        Page::Dashboard => self.dashboard(ui),
                        Page::Devices => self.devices_page(ui),
                        Page::Audio => self.audio_page(ui),
                        Page::Anc => self.anc_page(ui),
                        Page::Equalizer => self.equalizer_page(ui),
                        Page::Battery => self.battery_page(ui),
                        Page::Touch => self.touch_page(ui),
                        Page::Firmware => self.firmware_page(ui),
                        Page::Settings => self.settings_page(ui, ctx),
                    }

                    ui.add_space(24.0);
                });
            });
    }
}

impl eframe::App for EarbudsApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        self.receive_scan_result();
        self.receive_ble_updates();
        self.receive_action_result();
        self.receive_battery_result();
        self.receive_firmware_result();
        self.receive_audio_monitor();

        while let Ok(windows_devices) = self.windows_refresh_rx.try_recv() {
            self.windows_refresh_started = None;
            self.windows_refresh_count = self.windows_refresh_count.saturating_add(1);
            self.windows_devices = windows_devices;
            self.rebuild_devices();
        }

        self.expire_requests(now);

        // Scheduled wake-ups keep connection state (5 s) and battery (60 s)
        // refreshing even while the user is completely idle.
        let due = self.schedule.take_due(now);
        if due.status {
            self.request_windows_refresh();
        }
        if due.battery
            && let Some(address) = self.selected_address()
            && !address.is_empty()
        {
            self.battery_cache.remove(&address);
            self.battery_requests.clear_cooldown(&address);
            self.request_battery(&address, false);
        }

        // Automatic battery (and firmware when its page is open) refresh for the
        // selected device.
        if let Some(address) = self.selected_address()
            && !address.is_empty()
        {
            self.request_battery(&address, false);
            if self.page == Page::Firmware && !self.firmware_cache.contains_key(&address) {
                self.request_firmware(&address, false);
            }
        }

        // Live microphone metering only while the Audio page is visible.
        let meter_active = self.page == Page::Audio && self.selected_input_id.is_some();
        self.audio_monitor
            .set_metering(meter_active, self.selected_input_id.clone());
        if !meter_active {
            self.mic_peak = 0.0;
        }

        // Test-tone lifecycle: report failures and clear the player when done.
        let mut tone_finished = false;
        let mut tone_error: Option<String> = None;
        if let Some(player) = &self.tone_player {
            if let Some(error) = player.take_error() {
                tone_error = Some(error);
                tone_finished = true;
            } else if player.is_finished() {
                tone_finished = true;
            }
        }
        if tone_finished {
            self.tone_player = None;
            self.tone_status = match tone_error {
                Some(error) => format!("Test tone failed: {error}"),
                None => "Test tone finished.".into(),
            };
        }

        if self.scanning
            || self.action_busy
            || self.battery_requests.in_flight_count() > 0
            || self.firmware_requests.in_flight_count() > 0
            || self.tone_player.is_some()
        {
            ctx.request_repaint_after(Duration::from_millis(150));
        }

        // Wake up at the next scheduled refresh even when nothing else repaints.
        ctx.request_repaint_after(self.schedule.next_due_in(Instant::now()));

        self.sidebar(ctx);
        self.topbar(ctx);
        self.content(ctx);
    }
}

impl Drop for EarbudsApp {
    fn drop(&mut self) {
        self.tone_player = None;
        self.persist();
        crate::logging::info("app", "Shutdown complete");
        // `ble_service` and `audio_monitor` are dropped immediately after this
        // method; their Drop implementations signal shutdown and join threads.
    }
}
