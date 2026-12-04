//! Modular device traits and registry for extensible Logitech hardware support.

use std::collections::BTreeMap;

use pineapple_core::error::PineappleError;
use pineapple_core::models::{BatteryState, G403State, RgbConfig};

/// Metadata describing a supported hardware device model.
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceDescriptor {
    /// Short stable identifier (e.g. `"g733"`, `"g403"`).
    pub id: &'static str,
    /// Human-readable device name.
    pub name: &'static str,
    /// USB Vendor ID (`0x046d` for Logitech).
    pub vendor_id: u16,
    /// USB Product ID.
    pub product_id: u16,
}

/// Trait implemented by wireless headset backends (e.g. G733, G Pro X Wireless).
#[allow(dead_code)]
pub trait HeadsetDevice: Send + Sync {
    /// Returns device metadata.
    fn descriptor(&self) -> DeviceDescriptor;
    /// Reads smoothed battery telemetry.
    fn read_battery(&mut self) -> Result<BatteryState, PineappleError>;
    /// Sets sidetone level (`0..=100`).
    fn set_sidetone(&mut self, level: u8) -> Result<(), PineappleError>;
    /// Sets auto-power-off timeout in minutes (`0` disables).
    fn set_inactive_timeout(&mut self, minutes: u8) -> Result<(), PineappleError>;
}

/// Trait implemented by gaming mouse backends (e.g. G403 HERO, G502, G305).
#[allow(dead_code, async_fn_in_trait)]
pub trait MouseDevice: Send + Sync {
    /// Returns device metadata.
    fn descriptor(&self) -> DeviceDescriptor;
    /// Reads current mouse state.
    async fn read_state(&self) -> Result<G403State, PineappleError>;
    /// Sets active DPI.
    async fn set_active_dpi(&self, dpi: u16) -> Result<(), PineappleError>;
    /// Configures DPI stages.
    async fn set_dpi_stages(&self, stages: &[u16]) -> Result<(), PineappleError>;
    /// Sets USB polling rate in Hz.
    async fn set_polling_rate(&self, rate_hz: u16) -> Result<(), PineappleError>;
}

/// Trait implemented by RGB-capable device backends.
#[allow(dead_code, async_fn_in_trait)]
pub trait RgbDevice: Send + Sync {
    /// Applies RGB lighting configuration.
    async fn apply_rgb(&self, config: &RgbConfig) -> Result<(), PineappleError>;
}

/// Central registry of supported device descriptors for discovery and documentation.
#[allow(dead_code)]
#[derive(Debug, Default)]
pub struct DeviceRegistry {
    devices: BTreeMap<&'static str, DeviceDescriptor>,
}

#[allow(dead_code)]
impl DeviceRegistry {
    /// Creates a registry pre-populated with built-in Logitech Hub Linux devices.
    pub fn with_defaults() -> Self {
        let mut reg = Self::default();
        reg.register(DeviceDescriptor {
            id: "g733",
            name: "Logitech G733 LIGHTSPEED Gaming Headset",
            vendor_id: 0x046d,
            product_id: 0x0ab5,
        });
        reg.register(DeviceDescriptor {
            id: "g403",
            name: "Logitech G403 HERO Gaming Mouse",
            vendor_id: 0x046d,
            product_id: 0xc08f,
        });
        reg
    }

    /// Registers a new device descriptor.
    pub fn register(&mut self, desc: DeviceDescriptor) {
        self.devices.insert(desc.id, desc);
    }

    /// Looks up a registered device by ID.
    pub fn get(&self, id: &str) -> Option<&DeviceDescriptor> {
        self.devices.get(id)
    }

    /// Lists all registered devices.
    pub fn list(&self) -> Vec<&DeviceDescriptor> {
        self.devices.values().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_contains_builtin_devices_and_allows_extension() {
        let mut reg = DeviceRegistry::with_defaults();
        assert_eq!(reg.get("g733").unwrap().product_id, 0x0ab5);
        assert_eq!(reg.get("g403").unwrap().product_id, 0xc08f);

        reg.register(DeviceDescriptor {
            id: "g305",
            name: "Logitech G305 LIGHTSPEED",
            vendor_id: 0x046d,
            product_id: 0x4074,
        });
        assert_eq!(reg.list().len(), 3);
    }
}
