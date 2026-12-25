use eframe::egui;

use crate::battery::BatteryInfo;
use crate::devices::bluetooth::scan_ble_devices_blocking;
use crate::devices::model::EarbudDevice;
use crossbeam_channel::{Receiver, Sender};
use std::collections::HashMap;
use std::thread;
use std::time::{Duration, Instant};

use super::theme::{
    accent_color, install_fallback_fonts, muted_text_color, success_color, AppTheme,
};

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

pub struct EarbudsApp {
    theme: AppTheme,
    page: Page,

    devices: Vec<EarbudDevice>,
    selected_device: usize,

    scanning: bool,
    scan_count: u32,
    scan_status: String,
    scan_tx: Sender<Result<Vec<EarbudDevice>, String>>,
    scan_rx: Receiver<Result<Vec<EarbudDevice>, String>>,

    battery_cache: HashMap<String, Option<BatteryInfo>>,
    battery_loading: Option<String>,
    battery_tx: Sender<(String, Option<BatteryInfo>)>,
    battery_rx: Receiver<(String, Option<BatteryInfo>)>,

    volume: f32,
    microphone_volume: f32,

    test_tone_frequency: f32,
    test_tone_buffer: Option<Vec<u8>>,
    test_tone_until: Option<Instant>,
    test_tone_status: String,

    anc_enabled: bool,
    transparency_enabled: bool,

    bass: f32,
    mid: f32,
    treble: f32,

    eq_preset: String,

    touch_left: String,
    touch_right: String,

    notifications: bool,
    startup: bool,
}

impl EarbudsApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        install_fallback_fonts(&cc.egui_ctx);
        let theme = AppTheme::Dark;
        theme.apply(&cc.egui_ctx);

        let (scan_tx, scan_rx) = crossbeam_channel::unbounded();
        let (battery_tx, battery_rx) = crossbeam_channel::unbounded();

        Self {
            theme,
            page: Page::Dashboard,

            devices: Vec::new(),
            selected_device: 0,

            scanning: false,
            scan_count: 0,
            scan_status: "No scan performed yet.".into(),
            scan_tx,
            scan_rx,

            battery_cache: HashMap::new(),
            battery_loading: None,
            battery_tx,
            battery_rx,

            volume: 70.0,
            microphone_volume: 80.0,

            test_tone_frequency: 440.0,
            test_tone_buffer: None,
            test_tone_until: None,
            test_tone_status: "No test tone playing.".into(),

            anc_enabled: false,
            transparency_enabled: false,

            bass: 50.0,
            mid: 50.0,
            treble: 50.0,

            eq_preset: "Balanced".into(),

            touch_left: "Play / Pause".into(),
            touch_right: "Next Track".into(),

            notifications: true,
            startup: false,
        }
    }

    fn start_scan(&mut self) {
        if self.scanning {
            return;
        }
        self.scanning = true;
        self.scan_count += 1;
        self.scan_status =
            "Scanning for nearby BLE advertisements and devices paired with Windows (8 seconds)..."
                .into();
        let tx = self.scan_tx.clone();
        thread::spawn(move || {
            let result = scan_ble_devices_blocking().map_err(|error| format!("{error:#}"));
            let _ = tx.send(result);
        });
    }

    fn receive_scan_result(&mut self) {
        if let Ok(result) = self.scan_rx.try_recv() {
            self.scanning = false;
            match result {
                Ok(devices) => {
                    let count = devices.len();
                    self.devices = devices;
                    self.selected_device = 0;
                    self.battery_cache.clear();
                    self.scan_status = if count == 0 {
                        "Scan completed. No Bluetooth devices were found. Pair your earbuds in Windows or put them in pairing mode, then scan again.".into()
                    } else {
                        format!("Scan completed. Found {count} Bluetooth device(s).")
                    };
                }
                Err(error) => {
                    self.scan_status = format!("Bluetooth scan failed: {error}");
                }
            }
        }
    }

    fn selected(&self) -> Option<&EarbudDevice> {
        self.devices.get(self.selected_device)
    }

    fn receive_battery_result(&mut self) {
        while let Ok((address, result)) = self.battery_rx.try_recv() {
            if self.battery_loading.as_deref() == Some(address.as_str()) {
                self.battery_loading = None;
            }
            self.battery_cache.insert(address, result);
        }
    }

    fn request_battery(&mut self, address: &str) {
        if self.battery_loading.as_deref() == Some(address)
            || self.battery_cache.contains_key(address)
        {
            return;
        }

        let address = address.to_owned();
        self.battery_loading = Some(address.clone());
        let tx = self.battery_tx.clone();
        thread::spawn(move || {
            let result = crate::battery::read_battery(&address);
            let _ = tx.send((address, result));
        });
    }

    fn refresh_battery(&mut self, address: &str) {
        self.battery_cache.remove(address);
        self.request_battery(address);
    }

    fn play_test_tone(&mut self, channel: &str, left: bool, right: bool) {
        const DURATION_SECS: f32 = 1.5;
        let gain = (self.volume / 100.0).clamp(0.0, 1.0) * 0.25;
        if gain <= 0.0 {
            self.test_tone_status =
                "Playback volume is 0%; increase it to hear the test tone.".into();
            return;
        }

        let wav = crate::audio_test::build_tone_wav(
            self.test_tone_frequency,
            DURATION_SECS,
            gain,
            left,
            right,
        );
        // Stop any previous tone before swapping the buffer it was reading from.
        crate::audio_test::stop();
        self.test_tone_buffer = Some(wav);
        let played = crate::audio_test::play_wav(self.test_tone_buffer.as_deref().unwrap_or(&[]));
        if played {
            self.test_tone_until = Some(Instant::now() + Duration::from_secs_f32(DURATION_SECS));
            self.test_tone_status = format!(
                "Playing {:.0} Hz test tone on {channel} ({DURATION_SECS:.1} s).",
                self.test_tone_frequency
            );
        } else {
            self.test_tone_buffer = None;
            self.test_tone_until = None;
            self.test_tone_status =
                "Could not play the test tone. Check that an audio output device is available."
                    .into();
        }
    }

    fn stop_test_tone(&mut self, status: &str) {
        crate::audio_test::stop();
        self.test_tone_buffer = None;
        self.test_tone_until = None;
        self.test_tone_status = status.into();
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

    fn muted(ui: &egui::Ui) -> egui::Color32 {
        muted_text_color(ui.visuals().dark_mode)
    }

    fn accent(ui: &egui::Ui) -> egui::Color32 {
        accent_color(ui.visuals().dark_mode)
    }

    fn success(ui: &egui::Ui) -> egui::Color32 {
        success_color(ui.visuals().dark_mode)
    }

    fn heading(ui: &mut egui::Ui, title: &str, subtitle: &str) {
        ui.label(egui::RichText::new(title).size(24.0).strong());
        ui.add_space(2.0);
        ui.label(egui::RichText::new(subtitle).size(13.5).color(Self::muted(ui)));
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

    // SIDEBAR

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
                        egui::RichText::new("Version 0.4.0")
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

    // TOPBAR

    fn topbar(&mut self, ctx: &egui::Context) {
        let dark = ctx.style().visuals.dark_mode;
        let (connection_text, connection_color) = match self.selected().map(|d| d.connected) {
            Some(Some(true)) => ("● Connected", success_color(dark)),
            Some(Some(false)) => ("○ Not connected", muted_text_color(dark)),
            _ => ("● Connection status unknown", muted_text_color(dark)),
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

    // DASHBOARD

    fn dashboard(&mut self, ui: &mut egui::Ui) {
        Self::heading(
            ui,
            "Welcome to Earbuds Manager",
            "Manage your wireless audio devices from one place.",
        );

        let selected_name = self
            .selected()
            .map(|d| d.name.clone())
            .unwrap_or_else(|| "No device".into());

        let selected_connection = match self.selected().and_then(|d| d.connected) {
            Some(true) => "Connected in Windows Bluetooth",
            Some(false) => "Not connected",
            None => "Connection state is not determined by BLE scanning.",
        };

        ui.columns(3, |columns| {
            Self::card(&mut columns[0], "Selected Device", |ui| {
                ui.heading(&selected_name);
                ui.label(selected_connection);
            });

            Self::card(&mut columns[1], "Bluetooth", |ui| {
                ui.heading("Windows Bluetooth");
                ui.label("System-managed");
            });

            Self::card(&mut columns[2], "Device Count", |ui| {
                ui.heading(self.devices.len().to_string());
                ui.label("Devices found in latest Bluetooth scan");
            });
        });

        ui.add_space(16.0);

        ui.columns(2, |columns| {
            Self::card(&mut columns[0], "My Earbuds", |ui| {
                if let Some(d) = self.selected() {
                    ui.heading(&d.name);

                    ui.label(format!("Brand: {}", d.brand));
                    ui.label(format!("Address: {}", d.address));

                    ui.add_space(8.0);

                    match self.battery_cache.get(&d.address).copied().flatten() {
                        Some(info) => {
                            ui.label(format!("Battery: {}%", info.level));
                        }
                        None if d.connected.is_some() => {
                            ui.label("Battery: Not reported by Windows Bluetooth");
                        }
                        None => {
                            ui.label("Battery: Not reported by BLE advertisement");
                        }
                    }
                    ui.label(format!("Transport: {}", d.transport));
                    if let Some(rssi) = d.rssi {
                        ui.label(format!("Signal strength: {rssi} dBm"));
                    }
                } else {
                    ui.label("No device selected.");
                }
            });

            Self::card(&mut columns[1], "Quick Controls", |ui| {
                ui.label("Output Volume");

                ui.add(egui::Slider::new(&mut self.volume, 0.0..=100.0).suffix("%"));

                ui.add_space(8.0);

                ui.checkbox(&mut self.anc_enabled, "Noise Cancellation");

                ui.checkbox(&mut self.transparency_enabled, "Transparency Mode");

                ui.label(
                    egui::RichText::new("Controls are UI-only until device-specific integration is added.")
                        .small()
                        .color(Self::muted(ui)),
                );
            });
        });

        ui.add_space(16.0);

        Self::card(ui, "Recent Activity", |ui| {
            ui.label("Application started.");

            ui.label(format!("Scan requests: {}", self.scan_count));

            ui.label(&self.scan_status);
        });
    }

    // DEVICES

    fn devices_page(&mut self, ui: &mut egui::Ui) {
        Self::heading(ui, "Bluetooth Devices", "Discover and manage your earbuds.");

        ui.horizontal(|ui| {
            if ui.add_enabled(!self.scanning, egui::Button::new("↻ Scan Bluetooth Devices")).clicked() {
                self.start_scan();
            }

            if ui.button("Open Bluetooth Settings").clicked() {
                let _ = std::process::Command::new("cmd")
                    .args(["/C", "start", "ms-settings:bluetooth"])
                    .spawn();
            }
        });

        ui.add_space(12.0);

        ui.label(
            egui::RichText::new(&self.scan_status)
                .size(13.0)
                .color(if self.scanning { Self::accent(ui) } else { Self::muted(ui) }),
        );
        if self.scanning {
            ui.spinner();
        }

        let mut selected = self.selected_device;

        if self.devices.is_empty() {
            ui.add_space(12.0);
            ui.label("No Bluetooth devices loaded yet. Click Scan Bluetooth Devices to discover nearby BLE advertisements and devices paired with Windows.");
        }

        for (index, device) in self.devices.iter().enumerate() {
            let (status_text, status_color) = match device.connected {
                Some(true) => ("● Connected", Self::success(ui)),
                Some(false) => ("○ Not connected", Self::muted(ui)),
                None => ("BLE advertisement detected", Self::muted(ui)),
            };
            let is_selected = index == self.selected_device;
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
                                egui::RichText::new(format!("{} • {}", device.brand, device.transport))
                                    .color(Self::muted(ui)),
                            );
                            ui.label(egui::RichText::new(&device.address).color(Self::muted(ui)));
                            if let Some(rssi) = device.rssi {
                                ui.label(
                                    egui::RichText::new(format!("RSSI: {rssi} dBm"))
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
                });

            ui.add_space(10.0);
        }

        self.selected_device = selected;
    }

    // AUDIO

    fn audio_page(&mut self, ui: &mut egui::Ui) {
        Self::heading(
            ui,
            "Audio Settings",
            "Control playback and microphone levels.",
        );

        Self::card(ui, "Playback Volume", |ui| {
            ui.add(
                egui::Slider::new(&mut self.volume, 0.0..=100.0)
                    .text("Volume")
                    .suffix("%"),
            );

            ui.label(
                "Current output volume: UI value only; system volume is not controlled. The slider scales the sound test tone below.",
            );
        });

        ui.add_space(12.0);

        Self::card(ui, "Sound Test", |ui| {
            ui.label("Play a short tone to check the left and right speaker channels.");

            ui.add(
                egui::Slider::new(&mut self.test_tone_frequency, 100.0..=4000.0)
                    .text("Frequency")
                    .suffix(" Hz"),
            );

            ui.add_space(8.0);

            ui.horizontal(|ui| {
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

            ui.label(egui::RichText::new(&self.test_tone_status).color(Self::muted(ui)));
        });

        ui.add_space(12.0);

        Self::card(ui, "Microphone", |ui| {
            ui.add(
                egui::Slider::new(&mut self.microphone_volume, 0.0..=100.0)
                    .text("Input level")
                    .suffix("%"),
            );
        });

        ui.add_space(12.0);

        Self::card(ui, "Windows Audio", |ui| {
            if ui.button("Open Windows Sound Settings").clicked() {
                let _ = std::process::Command::new("cmd")
                    .args(["/C", "start", "ms-settings:sound"])
                    .spawn();
            }
        });
    }

    // ANC

    fn anc_page(&mut self, ui: &mut egui::Ui) {
        Self::heading(ui, "Noise Control", "Manage ANC and transparency modes.");

        let supports_anc = self.selected().is_some_and(|d| d.supports_anc);

        let supports_transparency = self.selected().is_some_and(|d| d.supports_transparency);

        Self::card(ui, "Noise Cancellation", |ui| {
            ui.add_enabled(
                supports_anc,
                egui::Checkbox::new(&mut self.anc_enabled, "Enable ANC"),
            );

            if !supports_anc {
                ui.label("ANC is not advertised for this device.");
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

        ui.label(
            egui::RichText::new(
                "ANC and transparency support are unknown until manufacturer-specific integration is added.",
            )
            .color(Self::muted(ui)),
        );
    }

    // EQUALIZER

    fn equalizer_page(&mut self, ui: &mut egui::Ui) {
        Self::heading(ui, "Equalizer", "Customize the sound profile.");

        let supports_eq = self.selected().is_some_and(|d| d.supports_eq);

        Self::card(ui, "Presets", |ui| {
            egui::ComboBox::from_label("Sound Profile")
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

        ui.add_enabled_ui(supports_eq, |ui| {
            Self::card(ui, "Frequency Controls", |ui| {
                ui.add(egui::Slider::new(&mut self.bass, 0.0..=100.0).text("Bass"));

                ui.add(egui::Slider::new(&mut self.mid, 0.0..=100.0).text("Mid"));

                ui.add(egui::Slider::new(&mut self.treble, 0.0..=100.0).text("Treble"));
            });
        });

        if !supports_eq {
            ui.label("Equalizer is not advertised for this device.");
        }

        ui.add_space(12.0);

        ui.label(
            egui::RichText::new("EQ sliders currently change only the UI state.")
                .color(Self::muted(ui)),
        );
    }

    // BATTERY

    fn battery_page(&mut self, ui: &mut egui::Ui) {
        Self::heading(
            ui,
            "Battery Status",
            "Battery information for the selected device.",
        );

        let selected = self
            .selected()
            .map(|d| (d.name.clone(), d.address.clone(), d.connected));

        if let Some((name, address, connected)) = selected {
            let loading = self.battery_loading.as_deref() == Some(address.as_str());
            let reading = self.battery_cache.get(&address).copied();

            Self::card(ui, "Battery information", |ui| {
                ui.heading(&name);

                match reading {
                    Some(Some(info)) => {
                        ui.add(
                            egui::ProgressBar::new(info.level as f32 / 100.0)
                                .text(format!("{}%", info.level)),
                        );
                        ui.label("Battery level reported by the device.");
                        ui.label(
                            "Left / right / case battery levels require manufacturer-specific support.",
                        );
                    }
                    Some(None) => {
                        ui.label(
                            "This device does not report a battery level to Windows or through the standard GATT Battery Service.",
                        );
                        if connected == Some(true) {
                            ui.label(
                                "Devices connected only through Classic Bluetooth usually report battery via a manufacturer-specific protocol.",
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

                ui.add_space(8.0);

                if ui.button("↻ Refresh").clicked() {
                    self.refresh_battery(&address);
                }
            });
        } else {
            ui.label("No device selected.");
        }

        ui.add_space(8.0);

        ui.label(
            egui::RichText::new("Battery values are not fabricated; unavailable values are shown as unavailable.")
                .color(Self::muted(ui)),
        );
    }

    // TOUCH CONTROLS

    fn touch_page(&mut self, ui: &mut egui::Ui) {
        Self::heading(ui, "Touch Controls", "Configure earbud touch gestures.");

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

        ui.add_space(12.0);

        ui.label("Saving gesture settings requires device-specific support.");
    }

    // FIRMWARE

    fn firmware_page(&mut self, ui: &mut egui::Ui) {
        Self::heading(ui, "Firmware", "Device firmware information.");

        Self::card(ui, "Firmware Information", |ui| {
            ui.label("Firmware version: Not available");
            ui.label("Hardware revision: Not available");
            ui.label("Update status: Not checked");

            ui.add_space(8.0);

            ui.add_enabled(false, egui::Button::new("Check for Firmware Updates"));

            ui.label("Firmware update support is not implemented.");
        });
    }

    // SETTINGS

    fn settings_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        Self::heading(ui, "Settings", "Customize your application.");

        Self::card(ui, "Appearance", |ui| {
            ui.horizontal(|ui| {
                if ui.button("Dark Theme").clicked() {
                    self.theme = AppTheme::Dark;
                    self.theme.apply(ctx);
                }

                if ui.button("Light Theme").clicked() {
                    self.theme = AppTheme::Light;
                    self.theme.apply(ctx);
                }
            });
        });

        ui.add_space(12.0);

        Self::card(ui, "Preferences", |ui| {
            ui.checkbox(&mut self.notifications, "Enable notifications");

            ui.checkbox(&mut self.startup, "Start application with Windows");
        });

        ui.add_space(12.0);

        Self::card(ui, "About", |ui| {
            ui.heading("Earbuds Manager");
            ui.label("Version 0.4.0");
            ui.label("Built with Rust and egui");
        });
    }

    // CONTENT ROUTER

    fn content(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add_space(12.0);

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
        self.receive_scan_result();
        if self.scanning {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
        if let Some(until) = self.test_tone_until {
            if Instant::now() >= until {
                self.test_tone_until = None;
                self.test_tone_buffer = None;
                self.test_tone_status = "Test tone finished.".into();
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        self.receive_battery_result();
        if let Some(address) = self.selected().map(|d| d.address.clone()) {
            self.request_battery(&address);
        }
        if self.battery_loading.is_some() {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
        self.sidebar(ctx);
        self.topbar(ctx);
        self.content(ctx);
    }
}
