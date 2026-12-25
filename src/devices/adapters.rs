//! Extensible device-adapter layer.
//!
//! Adapters only expose capabilities that have a documented, implemented
//! protocol. The generic adapter identifies brands by the advertised name for
//! display purposes, but deliberately reports every hardware control feature as
//! unsupported instead of pretending a command succeeded.
//!
//! To support a new brand, add a `DeviceAdapter` implementation with documented
//! protocol handling and extend [`profile_for`].

pub const NO_PROTOCOL_REASON: &str = "No documented control protocol is implemented for this device; hardware controls are disabled.";

/// QCY MeloBuds (including MeloBuds N20) uses a proprietary BLE protocol.
/// Research found only community reverse-engineering efforts for some other QCY
/// models (not a publicly documented or authorized MeloBuds N20 specification),
/// and this PC's MeloBuds N20 exposes no reachable BLE GATT service while
/// connected over Classic Bluetooth. Commands therefore stay disabled rather
/// than sending unverified writes.
pub const QCY_MELOBUDS_REASON: &str = "QCY MeloBuds N20: no publicly documented or authorized control protocol (separate L/R/case battery, ANC, transparency, EQ, touch) is implemented; hardware controls are disabled. Community projects cover other QCY models only and could not be verified on this device.";

/// Adapter placeholder for the QCY MeloBuds family. It identifies the device
/// and documents why controls are unavailable; it deliberately exposes no
/// command implementation until a verified protocol is available.
pub struct QcyMeloBudsAdapter;

impl DeviceAdapter for QcyMeloBudsAdapter {
    fn id(&self) -> &'static str {
        "qcy-melobuds"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub anc: bool,
    pub transparency: bool,
    pub equalizer: bool,
    pub touch_controls: bool,
    pub firmware: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceProfile {
    pub adapter: &'static str,
    pub brand: String,
    pub model: String,
    pub capabilities: Capabilities,
    pub reason: &'static str,
}

/// Implemented by each brand-specific adapter.
pub trait DeviceAdapter: Send + Sync {
    fn id(&self) -> &'static str;
    fn capabilities(&self) -> Capabilities;
}

/// Adapter used for every device that has no brand-specific protocol support.
pub struct GenericAdapter;

impl DeviceAdapter for GenericAdapter {
    fn id(&self) -> &'static str {
        "generic"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }
}

/// Advertised-name -> brand table. Matching is a display heuristic only.
const KNOWN_BRANDS: &[(&str, &str)] = &[
    ("qcy", "QCY"),
    ("airpods", "Apple"),
    ("beats", "Beats"),
    ("wh-", "Sony"),
    ("wf-", "Sony"),
    ("sony", "Sony"),
    ("jbl", "JBL"),
    ("soundcore", "Anker Soundcore"),
    ("anker", "Anker Soundcore"),
    ("galaxy buds", "Samsung"),
    ("buds", "Samsung"),
    ("nothing", "Nothing"),
    ("sennheiser", "Sennheiser"),
    ("momentum", "Sennheiser"),
    ("bose", "Bose"),
    ("edifier", "Edifier"),
    ("baseus", "Baseus"),
    ("redmi", "Xiaomi"),
    ("xiaomi", "Xiaomi"),
    ("huawei", "Huawei"),
    ("freebuds", "Huawei"),
];

/// Resolves the display profile for a device name.
pub fn profile_for(device_name: &str) -> DeviceProfile {
    let lower = device_name.to_lowercase();

    if lower.contains("qcy") && lower.contains("melobuds") {
        let adapter = QcyMeloBudsAdapter;
        return DeviceProfile {
            adapter: adapter.id(),
            brand: "QCY".to_string(),
            model: device_name.trim().to_string(),
            capabilities: adapter.capabilities(),
            reason: QCY_MELOBUDS_REASON,
        };
    }

    let adapter = GenericAdapter;

    for (needle, brand) in KNOWN_BRANDS {
        if lower.contains(needle) {
            return DeviceProfile {
                adapter: adapter.id(),
                brand: (*brand).to_string(),
                model: device_name.trim().to_string(),
                capabilities: adapter.capabilities(),
                reason: NO_PROTOCOL_REASON,
            };
        }
    }

    DeviceProfile {
        adapter: adapter.id(),
        brand: "Unknown".to_string(),
        model: device_name.trim().to_string(),
        capabilities: adapter.capabilities(),
        reason: NO_PROTOCOL_REASON,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_known_brand_from_name() {
        let profile = profile_for("QCY MeloBuds N20 王唐伟");
        assert_eq!(profile.brand, "QCY");
        assert_eq!(profile.adapter, "qcy-melobuds");
        assert_eq!(profile.model, "QCY MeloBuds N20 王唐伟");
        assert_eq!(profile.reason, QCY_MELOBUDS_REASON);
        assert!(!profile.capabilities.anc);
        assert!(!profile.capabilities.equalizer);
        assert!(!profile.capabilities.touch_controls);
    }

    #[test]
    fn qcy_non_melobuds_uses_generic_adapter() {
        let profile = profile_for("QCY T13");
        assert_eq!(profile.brand, "QCY");
        assert_eq!(profile.adapter, "generic");
        assert_eq!(profile.reason, NO_PROTOCOL_REASON);
    }

    #[test]
    fn unknown_device_falls_back_to_unknown_brand() {
        let profile = profile_for("MADB-17F8");
        assert_eq!(profile.brand, "Unknown");
    }

    #[test]
    fn generic_adapter_never_claims_unsupported_controls() {
        let adapter = GenericAdapter;
        let capabilities = adapter.capabilities();
        assert!(!capabilities.anc);
        assert!(!capabilities.transparency);
        assert!(!capabilities.equalizer);
        assert!(!capabilities.touch_controls);
        assert!(!capabilities.firmware);

        let profile = profile_for("Sony WH-1000XM5");
        assert_eq!(profile.brand, "Sony");
        assert!(!profile.capabilities.anc);
        assert_eq!(profile.reason, NO_PROTOCOL_REASON);
    }
}
