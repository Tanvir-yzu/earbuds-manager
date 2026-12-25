use super::adapters::profile_for;

pub const UNKNOWN_BLE_NAME: &str = "Unknown BLE device";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceSource {
    Ble,
    Windows,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionBadge {
    AudioConnected,
    AudioDisconnected,
    AudioUnknown,
    BleGattConnected,
    BleAdvertisement,
}

impl ConnectionBadge {
    pub fn text(self) -> &'static str {
        match self {
            Self::AudioConnected => "● Audio connected",
            Self::AudioDisconnected => "○ Not connected",
            Self::AudioUnknown => "● Connection status unknown",
            Self::BleGattConnected => "● BLE GATT connected",
            Self::BleAdvertisement => "○ BLE advertisement (not connected)",
        }
    }

    pub fn is_connected(self) -> bool {
        matches!(self, Self::AudioConnected | Self::BleGattConnected)
    }
}

#[derive(Clone, Debug)]
pub struct EarbudDevice {
    pub name: String,
    pub brand: String,
    pub model: String,
    pub address: String,
    /// Classic/Windows audio connection state. `None` when unknown (BLE-only).
    pub connected: Option<bool>,
    /// BLE GATT connection state observed through btleplug. This is tracked
    /// separately from the Windows audio connection and never implies audio.
    pub ble_connected: Option<bool>,
    /// `None` when the pairing state is unknown (BLE advertisement only).
    pub paired: Option<bool>,
    /// Windows association endpoint id, used for pairing / unpairing.
    pub windows_id: Option<String>,
    pub source: DeviceSource,
    pub supports_anc: bool,
    pub supports_transparency: bool,
    pub supports_eq: bool,
    /// Human-readable explanation of why controls are unsupported.
    pub capability_note: String,
    pub transport: String,
    pub rssi: Option<i16>,
}

impl EarbudDevice {
    pub fn from_ble(name: String, address: String, rssi: Option<i16>) -> Self {
        let profile = profile_for(&name);
        Self {
            name,
            brand: profile.brand,
            model: profile.model,
            address,
            connected: None,
            ble_connected: None,
            paired: None,
            windows_id: None,
            source: DeviceSource::Ble,
            supports_anc: profile.capabilities.anc,
            supports_transparency: profile.capabilities.transparency,
            supports_eq: profile.capabilities.equalizer,
            capability_note: profile.reason.to_string(),
            transport: "Bluetooth LE".into(),
            rssi,
        }
    }

    pub fn from_windows(
        name: String,
        address: String,
        connected: bool,
        paired: Option<bool>,
        windows_id: Option<String>,
        transport: String,
    ) -> Self {
        let profile = profile_for(&name);
        Self {
            name,
            brand: profile.brand,
            model: profile.model,
            address,
            connected: Some(connected),
            ble_connected: None,
            paired,
            windows_id,
            source: DeviceSource::Windows,
            supports_anc: profile.capabilities.anc,
            supports_transparency: profile.capabilities.transparency,
            supports_eq: profile.capabilities.equalizer,
            capability_note: profile.reason.to_string(),
            transport,
            rssi: None,
        }
    }

    /// Records the live BLE GATT connection state without touching the
    /// Classic/Windows audio connection state.
    pub fn with_ble_connected(mut self, connected: bool) -> Self {
        self.ble_connected = Some(connected);
        self
    }

    /// Stable identity used to keep the selected device across rescans.
    ///
    /// Windows devices are identified by their stable AEP id. BLE devices
    /// identified by a public address use that address; randomized addresses
    /// (static random / RPA) are identified by advertised name when present.
    pub fn identity_key(&self) -> String {
        match self.source {
            DeviceSource::Windows => {
                let id = self
                    .windows_id
                    .clone()
                    .filter(|id| !id.trim().is_empty())
                    .unwrap_or_else(|| normalize_address(&self.address));
                format!("win:{id}")
            }
            DeviceSource::Ble => {
                if is_randomized_ble_address(&self.address) {
                    let name = self.name.trim();
                    if !name.is_empty() && name != UNKNOWN_BLE_NAME {
                        return format!("ble-name:{}", name.to_lowercase());
                    }
                    format!("ble-addr:{}", normalize_address(&self.address))
                } else {
                    format!("ble-addr:{}", normalize_address(&self.address))
                }
            }
        }
    }

    /// Secondary badge for a Windows device that also exposes a separate BLE
    /// GATT connection (never conflated with Classic audio).
    pub fn secondary_ble_badge(&self) -> Option<&'static str> {
        if self.source != DeviceSource::Windows {
            return None;
        }
        match self.ble_connected {
            Some(true) => Some("BLE GATT: connected (separate from audio)"),
            Some(false) => Some("BLE GATT: not connected"),
            None => None,
        }
    }

    pub fn display_address(&self) -> &str {
        if self.address.is_empty() {
            "N/A"
        } else {
            &self.address
        }
    }

    pub fn rssi_label(&self) -> String {
        match self.rssi {
            Some(rssi) => format!("{rssi} dBm"),
            None => "N/A".to_string(),
        }
    }
}

/// Primary connection badge; explicitly distinguishes audio from BLE GATT.
pub fn connection_badge(device: &EarbudDevice) -> ConnectionBadge {
    match device.source {
        DeviceSource::Windows => match device.connected {
            Some(true) => ConnectionBadge::AudioConnected,
            Some(false) => ConnectionBadge::AudioDisconnected,
            None => ConnectionBadge::AudioUnknown,
        },
        DeviceSource::Ble => match device.ble_connected {
            Some(true) => ConnectionBadge::BleGattConnected,
            _ => ConnectionBadge::BleAdvertisement,
        },
    }
}

pub fn normalize_address(address: &str) -> String {
    address
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .collect::<String>()
        .to_uppercase()
}

/// Heuristic for definable BLE random addresses: static random addresses have
/// the two most-significant bits `0b11`. RPA (`0b01`) and NRPA (`0b00`) overlap
/// the public OUI space and cannot be reliably distinguished from a public
/// address by bits alone, so they keep address-based identity; dual-mode
/// devices with RPA are still merged to Windows entries by advertised name in
/// [`super::bluetooth::merge_devices`].
pub fn is_randomized_ble_address(address: &str) -> bool {
    let normalized = normalize_address(address);
    let Some(first_octet) = normalized.get(0..2) else {
        return false;
    };
    let Ok(first_byte) = u8::from_str_radix(first_octet, 16) else {
        return false;
    };
    matches!(first_byte >> 6, 0b11)
}

/// Filters out clearly unrelated BLE advertisers where possible.
///
/// Named devices matching obvious non-audio categories are dropped. Unnamed
/// advertisers are kept only when reasonably close (RSSI >= -80 dBm).
pub fn is_relevant_ble_advertisement(name: &str, rssi: Option<i16>) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(UNKNOWN_BLE_NAME) {
        return rssi.is_some_and(|value| value >= -80);
    }

    let lower = trimmed.to_lowercase();
    const AUDIO_HINTS: &[&str] = &[
        "buds",
        "earbud",
        "headphone",
        "headset",
        "audio",
        "sound",
        "speaker",
        "airpods",
        "freebuds",
        "melobuds",
        "wh-",
        "wf-",
        "jbl",
        "qcy",
        "bose",
        "beats",
        "soundcore",
        "sennheiser",
        "edifier",
        "baseus",
        "nothing ear",
    ];
    if AUDIO_HINTS.iter().any(|hint| lower.contains(hint)) {
        return true;
    }

    const NON_AUDIO_HINTS: &[&str] = &[
        "mouse",
        "keyboard",
        "watch",
        "band",
        "mi band",
        "phone",
        "iphone",
        "ipad",
        "android",
        "galaxy s",
        "pixel",
        "tablet",
        "tv",
        "remote",
        "tracker",
        "tag",
        "tile",
        "fitbit",
        "garmin",
        "macbook",
        "laptop",
        "printer",
        "scanner",
        "thermometer",
        "sensor",
        "beacon",
        "gamepad",
        "controller",
        "stylus",
    ];
    if NON_AUDIO_HINTS.iter().any(|hint| lower.contains(hint)) {
        return false;
    }

    // Unknown named devices are kept; they may be an earbud with a custom name.
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ble_device_has_unknown_audio_connection_and_paired_state() {
        let device =
            EarbudDevice::from_ble("MADB-17F8".into(), "4C:E1:75:77:17:F8".into(), Some(-54));
        assert_eq!(device.connected, None);
        assert_eq!(device.ble_connected, None);
        assert_eq!(device.paired, None);
        assert_eq!(device.source, DeviceSource::Ble);
        assert_eq!(device.rssi_label(), "-54 dBm");
        assert_eq!(device.display_address(), "4C:E1:75:77:17:F8");
    }

    #[test]
    fn windows_device_detects_brand_from_advertised_name() {
        let device = EarbudDevice::from_windows(
            "QCY MeloBuds N20 王唐伟".into(),
            "84:AC:60:FD:57:52".into(),
            true,
            Some(true),
            Some("Bluetooth#id".into()),
            "Bluetooth".into(),
        );
        assert_eq!(device.brand, "QCY");
        assert_eq!(device.connected, Some(true));
        assert_eq!(device.paired, Some(true));
        assert_eq!(device.source, DeviceSource::Windows);
        assert!(!device.supports_anc);
    }

    #[test]
    fn unavailable_fields_use_na_labels() {
        let device = EarbudDevice::from_ble(UNKNOWN_BLE_NAME.into(), String::new(), None);
        assert_eq!(device.display_address(), "N/A");
        assert_eq!(device.rssi_label(), "N/A");
    }

    #[test]
    fn badge_never_confuses_ble_gatt_with_audio_connection() {
        let windows = EarbudDevice::from_windows(
            "QCY".into(),
            "84:AC:60:FD:57:52".into(),
            true,
            Some(true),
            None,
            "Bluetooth".into(),
        );
        assert_eq!(connection_badge(&windows), ConnectionBadge::AudioConnected);
        assert_eq!(connection_badge(&windows).text(), "● Audio connected");
        assert_eq!(windows.secondary_ble_badge(), None);

        // Windows audio disconnected, BLE GATT connected: badge stays audio state.
        let mut dual = windows.clone();
        dual.connected = Some(false);
        dual.ble_connected = Some(true);
        assert_eq!(connection_badge(&dual), ConnectionBadge::AudioDisconnected);
        assert_eq!(
            dual.secondary_ble_badge(),
            Some("BLE GATT: connected (separate from audio)")
        );

        let ble = EarbudDevice::from_ble("Buds".into(), "4C:E1:75:77:17:F8".into(), Some(-40))
            .with_ble_connected(true);
        assert_eq!(connection_badge(&ble), ConnectionBadge::BleGattConnected);
        assert_eq!(connection_badge(&ble).text(), "● BLE GATT connected");
        assert!(connection_badge(&ble).is_connected());

        let ble_adv = EarbudDevice::from_ble("Buds".into(), "4C:E1:75:77:17:F8".into(), Some(-40));
        assert_eq!(
            connection_badge(&ble_adv),
            ConnectionBadge::BleAdvertisement
        );
        assert!(!connection_badge(&ble_adv).is_connected());
    }

    #[test]
    fn identity_prefers_windows_id_and_handles_randomized_ble_addresses() {
        let windows = EarbudDevice::from_windows(
            "QCY".into(),
            "84:AC:60:FD:57:52".into(),
            true,
            Some(true),
            Some("Bluetooth#stable-id".into()),
            "Bluetooth".into(),
        );
        assert_eq!(windows.identity_key(), "win:Bluetooth#stable-id");

        let public_ble = EarbudDevice::from_ble("Buds".into(), "4C:E1:75:77:17:F8".into(), None);
        assert_eq!(public_ble.identity_key(), "ble-addr:4CE1757717F8");

        // 0xE2 -> top bits 11 => static random address.
        let random_named =
            EarbudDevice::from_ble("My Earbuds".into(), "E2:BC:D8:D0:7F:7B".into(), None);
        assert_eq!(random_named.identity_key(), "ble-name:my earbuds");

        // 0xC5/0xE2 -> top bits 11 => static random; 0x45 RPA overlaps public
        // OUI space and is treated as address-identified.
        assert!(!is_randomized_ble_address("45:11:22:33:44:55"));
        assert!(is_randomized_ble_address("C5:11:22:33:44:55"));
        assert!(is_randomized_ble_address("E2:BC:D8:D0:7F:7B"));
        assert!(!is_randomized_ble_address("84:AC:60:FD:57:52"));
        assert!(!is_randomized_ble_address("4C:E1:75:77:17:F8"));

        let random_unnamed = EarbudDevice::from_ble(
            UNKNOWN_BLE_NAME.into(),
            "E2:BC:D8:D0:7F:7B".into(),
            Some(-50),
        );
        assert_eq!(random_unnamed.identity_key(), "ble-addr:E2BCD8D07F7B");
    }

    #[test]
    fn ble_relevance_filter_drops_obvious_non_audio_devices() {
        assert!(!is_relevant_ble_advertisement(
            "Xiaomi Mi Band 8",
            Some(-40)
        ));
        assert!(!is_relevant_ble_advertisement(
            "Logitech MX Mouse",
            Some(-40)
        ));
        assert!(!is_relevant_ble_advertisement("iPhone", Some(-30)));
        assert!(!is_relevant_ble_advertisement("TV Remote", Some(-50)));
        assert!(is_relevant_ble_advertisement("QCY MeloBuds N20", Some(-70)));
        assert!(is_relevant_ble_advertisement("AirPods Pro", Some(-60)));
        assert!(is_relevant_ble_advertisement(
            "My Custom Earbuds",
            Some(-75)
        ));
        assert!(is_relevant_ble_advertisement(UNKNOWN_BLE_NAME, Some(-55)));
        assert!(!is_relevant_ble_advertisement(UNKNOWN_BLE_NAME, Some(-90)));
        assert!(!is_relevant_ble_advertisement("", None));
    }
}
