use super::adapters::profile_for;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceSource {
    Ble,
    Windows,
}

#[derive(Clone, Debug)]
pub struct EarbudDevice {
    pub name: String,
    pub brand: String,
    pub model: String,
    pub address: String,
    /// `None` when the device was only seen in a BLE advertisement.
    pub connected: Option<bool>,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ble_device_has_unknown_connection_and_paired_state() {
        let device =
            EarbudDevice::from_ble("MADB-17F8".into(), "4C:E1:75:77:17:F8".into(), Some(-54));
        assert_eq!(device.connected, None);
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
        let device = EarbudDevice::from_ble("Unknown BLE device".into(), String::new(), None);
        assert_eq!(device.display_address(), "N/A");
        assert_eq!(device.rssi_label(), "N/A");
    }
}
