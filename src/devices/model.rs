#[derive(Clone, Debug)]
pub struct EarbudDevice {
    pub name: String,
    pub brand: String,
    pub address: String,
    /// `None` when the device was only seen in a BLE advertisement.
    pub connected: Option<bool>,
    pub supports_anc: bool,
    pub supports_transparency: bool,
    pub supports_eq: bool,
    pub transport: String,
    pub rssi: Option<i16>,
}

impl EarbudDevice {
    pub fn from_ble(name: String, address: String, rssi: Option<i16>) -> Self {
        Self {
            name,
            brand: "Unknown".into(),
            address,
            connected: None,
            supports_anc: false,
            supports_transparency: false,
            supports_eq: false,
            transport: "Bluetooth LE".into(),
            rssi,
        }
    }

    pub fn from_windows(name: String, address: String, connected: bool, transport: String) -> Self {
        Self {
            name,
            brand: "Unknown".into(),
            address,
            connected: Some(connected),
            supports_anc: false,
            supports_transparency: false,
            supports_eq: false,
            transport,
            rssi: None,
        }
    }
}
