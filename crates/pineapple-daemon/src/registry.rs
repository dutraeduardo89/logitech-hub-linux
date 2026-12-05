//! Universal declarative Logitech device registry (`assets/devices.toml`) + sysfs USB scanner.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use pineapple_core::models::{
    ConnectionKind, DetectedDevice, DeviceCategory, G403State, G733State,
};
use serde::Deserialize;

const EMBEDDED_DEVICES_TOML: &str = include_str!("../../../assets/devices.toml");
const LOGITECH_VID: &str = "046d";

#[derive(Debug, Deserialize)]
struct DevicesFile {
    device: Vec<RegistryEntry>,
}

/// Declarative entry loaded from `assets/devices.toml`.
#[derive(Debug, Clone, Deserialize)]
pub struct RegistryEntry {
    /// USB Vendor ID (lowercase hex, e.g. `"046d"`).
    pub vid: String,
    /// USB Product ID (lowercase hex, e.g. `"0ab5"`).
    pub pid: String,
    /// Stable device key (`"g733"`, `"g403"`, ...).
    pub id: String,
    /// Display name.
    pub name: String,
    /// Device category.
    pub category: DeviceCategory,
    /// Connection transport.
    pub connection: ConnectionKind,
    /// Embedded SVG asset key.
    pub image_key: String,
    /// Supported capability tags.
    #[serde(default)]
    pub capabilities: Vec<String>,
}

/// Parses the embedded `assets/devices.toml` device catalog.
pub fn load_registry() -> Vec<RegistryEntry> {
    toml::from_str::<DevicesFile>(EMBEDDED_DEVICES_TOML)
        .map(|f| f.device)
        .unwrap_or_default()
}

/// Builds a `DetectedDevice` for a `(vid, pid)` pair using `registry`, falling back to a
/// generic Logitech entry if the PID is unrecognized.
pub fn resolve_usb_device(
    registry: &[RegistryEntry],
    vid: &str,
    pid: &str,
    sysfs_product: Option<&str>,
    g733: &G733State,
    g403: &G403State,
) -> DetectedDevice {
    let pid_lower = pid.to_ascii_lowercase();
    if let Some(entry) = registry
        .iter()
        .find(|e| e.vid.eq_ignore_ascii_case(vid) && e.pid.eq_ignore_ascii_case(&pid_lower))
    {
        let online = match entry.id.as_str() {
            "g733" => g733.connected,
            "g403" => g403.connected,
            _ => true,
        };
        return DetectedDevice {
            id: entry.id.clone(),
            name: entry.name.clone(),
            vid: entry.vid.clone(),
            pid: entry.pid.clone(),
            category: entry.category,
            connection: entry.connection,
            image_key: entry.image_key.clone(),
            online,
            capabilities: entry.capabilities.clone(),
        };
    }

    let name = sysfs_product
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("Logitech Device ({vid}:{pid_lower})"));

    let lower = name.to_ascii_lowercase();
    let (category, image_key) = if lower.contains("headset") || lower.contains("audio") {
        (DeviceCategory::Headset, "generic-headset")
    } else if lower.contains("keyboard") || lower.contains("g915") {
        (DeviceCategory::Keyboard, "generic-keyboard")
    } else if lower.contains("mouse") || lower.contains("receiver") {
        (DeviceCategory::Mouse, "generic-mouse")
    } else {
        (DeviceCategory::Other, "generic-mouse")
    };

    let connection = if lower.contains("lightspeed") || lower.contains("receiver") {
        ConnectionKind::Lightspeed
    } else {
        ConnectionKind::Usb
    };

    DetectedDevice {
        id: format!("usb-{vid}-{pid_lower}"),
        name,
        vid: vid.to_ascii_lowercase(),
        pid: pid_lower,
        category,
        connection,
        image_key: image_key.to_string(),
        online: true,
        capabilities: vec!["hidpp".to_string()],
    }
}

/// Returns `true` if a USB device matching `target_vid:target_pid` is currently present in sysfs.
pub fn is_usb_device_present(target_vid: &str, target_pid: &str) -> bool {
    let Ok(entries) = fs::read_dir(Path::new("/sys/bus/usb/devices")) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(vid) = fs::read_to_string(path.join("idVendor")) else {
            continue;
        };
        if !vid.trim().eq_ignore_ascii_case(target_vid) {
            continue;
        }
        let Ok(pid) = fs::read_to_string(path.join("idProduct")) else {
            continue;
        };
        if pid.trim().eq_ignore_ascii_case(target_pid) {
            return true;
        }
    }
    false
}

/// Scans `/sys/bus/usb/devices` for connected Logitech (`046d:*`) peripherals.
pub fn scan_connected_devices(g733: &G733State, g403: &G403State) -> Vec<DetectedDevice> {
    let registry = load_registry();
    let mut seen_pids = HashSet::new();
    let mut devices = Vec::new();

    if let Ok(entries) = fs::read_dir(Path::new("/sys/bus/usb/devices")) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(vid) = fs::read_to_string(path.join("idVendor")) else {
                continue;
            };
            if !vid.trim().eq_ignore_ascii_case(LOGITECH_VID) {
                continue;
            }
            let Ok(pid) = fs::read_to_string(path.join("idProduct")) else {
                continue;
            };
            let pid_trimmed = pid.trim().to_ascii_lowercase();
            if !seen_pids.insert(pid_trimmed.clone()) {
                continue;
            }
            let product = fs::read_to_string(path.join("product")).ok();
            devices.push(resolve_usb_device(
                &registry,
                LOGITECH_VID,
                &pid_trimmed,
                product.as_deref(),
                g733,
                g403,
            ));
        }
    }

    devices.sort_by(|a, b| a.name.cmp(&b.name));
    devices
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_devices_toml_parses_known_models() {
        let reg = load_registry();
        assert!(reg.iter().any(|d| d.id == "g733" && d.pid == "0ab5"));
        assert!(reg.iter().any(|d| d.id == "g403" && d.pid == "c08f"));
        assert!(reg.iter().any(|d| d.id == "g502-hero"));
        assert!(reg.iter().any(|d| d.id == "g305"));
    }

    #[test]
    fn resolves_known_and_fallback_devices() {
        let reg = load_registry();
        let g733_state = G733State {
            connected: false,
            ..Default::default()
        };
        let g403_state = G403State {
            connected: true,
            ..Default::default()
        };

        let g733 = resolve_usb_device(&reg, "046d", "0ab5", None, &g733_state, &g403_state);
        assert_eq!(g733.name, "Logitech G733 LIGHTSPEED");
        assert!(!g733.online);

        let g403 = resolve_usb_device(&reg, "046d", "c08f", None, &g733_state, &g403_state);
        assert_eq!(g403.name, "Logitech G403 HERO");
        assert!(g403.online);

        let unknown = resolve_usb_device(
            &reg,
            "046d",
            "9999",
            Some("Logitech G Pro Keyboard"),
            &g733_state,
            &g403_state,
        );
        assert_eq!(unknown.category, DeviceCategory::Keyboard);
        assert_eq!(unknown.image_key, "generic-keyboard");
        assert!(unknown.online);
    }
}
