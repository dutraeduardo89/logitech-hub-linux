//! Shared domain models for devices, battery state, RGB lighting, and profiles.

use serde::{Deserialize, Serialize};

/// Battery charging state reported by a wireless device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ChargingState {
    /// Running on battery power.
    Discharging,
    /// Actively charging via USB.
    Charging,
    /// Connected and battery is full.
    Full,
    /// Charging state could not be determined.
    #[default]
    Unknown,
}

/// Normalized battery status for a wireless device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct BatteryState {
    /// Smoothed battery voltage in millivolts, if known.
    pub voltage_mv: Option<u16>,
    /// Estimated battery percentage (0-100), if known.
    pub percentage: Option<u8>,
    /// Current charging state.
    pub charging: ChargingState,
    /// Estimated remaining runtime in minutes, if enough history exists.
    pub estimated_minutes: Option<u32>,
}

/// Supported RGB lighting effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RgbEffect {
    /// Static single-color illumination.
    #[default]
    Fixed,
    /// Smooth pulsing brightness effect.
    Breathing,
    /// Continuous spectrum color cycle.
    Cycle,
    /// Automatic color/effect driven by battery level and charging state.
    BatteryReactive,
    /// Lighting turned off.
    Off,
}

/// RGB lighting configuration for a device or zone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RgbConfig {
    /// Whether lighting is enabled.
    pub enabled: bool,
    /// Active lighting effect.
    pub effect: RgbEffect,
    /// Hexadecimal RGB color string (e.g. `#FFAA00`).
    pub color_hex: String,
    /// Animation speed (1-10).
    pub speed: u8,
    /// Whether battery-reactive overrides are allowed when supported.
    pub battery_reactive: bool,
}

impl Default for RgbConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            effect: RgbEffect::Fixed,
            color_hex: "#00B4D8".to_string(),
            speed: 5,
            battery_reactive: true,
        }
    }
}

/// An addressable LED zone discovered on a device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedZone {
    /// Stable identifier for the zone.
    pub id: String,
    /// Human-readable zone name.
    pub name: String,
}

/// Live state of the Logitech G733 headset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct G733State {
    /// Whether the headset/receiver is currently connected.
    pub connected: bool,
    /// Current battery telemetry.
    pub battery: BatteryState,
    /// Sidetone level (0-100), if available.
    pub sidetone: Option<u8>,
    /// Auto-power-off timeout in minutes, if available.
    pub inactive_timeout_min: Option<u8>,
    /// Active RGB configuration.
    pub rgb: RgbConfig,
}

/// Live state of the Logitech G403 HERO mouse.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct G403State {
    /// Whether the mouse is currently detected by ratbagd.
    pub connected: bool,
    /// Configured DPI stages in DPI.
    pub dpi_stages: Vec<u16>,
    /// Currently active DPI stage, if known.
    pub active_dpi: Option<u16>,
    /// Polling rate in Hz, if known.
    pub polling_rate_hz: Option<u16>,
    /// Active onboard profile index, if known.
    pub active_profile: Option<u8>,
    /// Active RGB configuration.
    pub rgb: RgbConfig,
}

/// Persisted headset settings stored inside a profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeadsetSettings {
    /// Sidetone level (0-100).
    pub sidetone: u8,
    /// Inactivity auto-off timeout in minutes (0 disables).
    pub inactive_timeout_min: u8,
    /// Headset RGB lighting preferences.
    pub rgb: RgbConfig,
}

impl Default for HeadsetSettings {
    fn default() -> Self {
        Self {
            sidetone: 20,
            inactive_timeout_min: 15,
            rgb: RgbConfig::default(),
        }
    }
}

/// Persisted mouse settings stored inside a profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MouseSettings {
    /// Configured DPI stages.
    pub dpi_stages: Vec<u16>,
    /// Active DPI stage.
    pub active_dpi: u16,
    /// USB polling rate in Hz.
    pub polling_rate_hz: u16,
    /// Mouse RGB lighting preferences.
    pub rgb: RgbConfig,
}

impl Default for MouseSettings {
    fn default() -> Self {
        Self {
            dpi_stages: vec![400, 800, 1600, 3200],
            active_dpi: 800,
            polling_rate_hz: 1000,
            rgb: RgbConfig::default(),
        }
    }
}

/// Named configuration profile for both headset and mouse.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    /// Profile display/lookup name.
    pub name: String,
    /// Headset configuration for this profile.
    pub headset: HeadsetSettings,
    /// Mouse configuration for this profile.
    pub mouse: MouseSettings,
}

/// Aggregate hardware and profile status returned by the daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DeviceStatus {
    /// Logitech G733 headset state.
    pub g733: G733State,
    /// Logitech G403 HERO mouse state.
    pub g403: G403State,
    /// Currently active profile name.
    pub active_profile: String,
}
