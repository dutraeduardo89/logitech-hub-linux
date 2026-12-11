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
    /// Estimated remaining runtime in minutes while discharging (or ETA fallback), if known.
    pub estimated_minutes: Option<u32>,
    /// Estimated remaining time in minutes to reach 100% while charging, if known.
    #[serde(default)]
    pub estimated_charge_minutes: Option<u32>,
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

fn default_true() -> bool {
    true
}

fn default_rgb_brightness() -> u8 {
    100
}

fn default_rgb_sync_zones() -> bool {
    true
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
    /// Lighting brightness percentage (0-100).
    #[serde(default = "default_rgb_brightness")]
    pub brightness: u8,
    /// Whether all device lighting zones share the primary color/effect.
    #[serde(default = "default_rgb_sync_zones")]
    pub sync_zones: bool,
    /// Optional secondary zone hex color (`LOGO` on mouse / `UPPER` on G733) when `sync_zones` is `false`.
    #[serde(default)]
    pub secondary_color_hex: Option<String>,
}

impl Default for RgbConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            effect: RgbEffect::Fixed,
            color_hex: "#00B4D8".to_string(),
            speed: 5,
            battery_reactive: true,
            brightness: default_rgb_brightness(),
            sync_zones: default_rgb_sync_zones(),
            secondary_color_hex: None,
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
    /// Whether the headset/receiver is currently connected and actively configurable.
    pub connected: bool,
    /// Whether the wired USB-C charging interface (`046d:0ab6`) is currently enumerated on USB.
    #[serde(default)]
    pub usb_charging_connected: bool,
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
    /// Whether the mouse is currently detected via HID++ 2.0 or `ratbagd`.
    pub connected: bool,
    /// Configured DPI stages in DPI.
    pub dpi_stages: Vec<u16>,
    /// Currently active DPI stage, if known.
    pub active_dpi: Option<u16>,
    /// Polling rate in Hz, if known.
    pub polling_rate_hz: Option<u16>,
    /// Active onboard profile index, if known.
    pub active_profile: Option<u8>,
    /// Zero-based onboard profile indices available and enabled on the hardware.
    #[serde(default)]
    pub available_profiles: Vec<u8>,
    /// Active RGB configuration.
    pub rgb: RgbConfig,
    /// Discovered button mappings.
    #[serde(default)]
    pub buttons: Vec<ButtonMapping>,
}

/// Mouse button mapping entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ButtonMapping {
    /// Zero-based button index.
    pub index: u8,
    /// Human-readable action name (e.g. `button 1`, `dpi_cycle_up`, `disabled`).
    pub action: String,
}

/// PipeWire / PulseAudio sink or source node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioNode {
    /// PipeWire node ID.
    pub id: u32,
    /// Display name.
    pub name: String,
    /// Whether this node is currently selected as default.
    pub is_default: bool,
}

/// Live audio output and microphone state from PipeWire (`wpctl` / `pactl`) and EasyEffects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AudioState {
    /// Default/headset output sink volume (0-100), if available.
    pub output_volume: Option<u8>,
    /// Whether default/headset output sink is muted.
    pub output_muted: bool,
    /// Default/headset input source volume (0-100), if available.
    pub input_volume: Option<u8>,
    /// Whether default/headset input source is muted.
    pub input_muted: bool,
    /// Available output sinks.
    pub outputs: Vec<AudioNode>,
    /// Available input sources.
    pub inputs: Vec<AudioNode>,
    /// Whether PipeWire CLI tools (`wpctl` or `pactl`) are available.
    #[serde(default)]
    pub pipewire_available: bool,
    /// Whether EasyEffects CLI (`easyeffects`) is available.
    #[serde(default)]
    pub easyeffects_available: bool,
    /// Active EasyEffects EQ preset name, if configured/applied.
    #[serde(default)]
    pub active_eq_preset: Option<String>,
    /// Discovered local EasyEffects output presets.
    #[serde(default)]
    pub eq_presets: Vec<String>,
    /// Non-fatal audio/PipeWire/EasyEffects availability warning.
    #[serde(default)]
    pub warning: Option<String>,
}

/// Canonicalizes and validates a mouse button remapping action string.
///
/// Accepts `button 1`..`button 5`, `dpi_cycle_up` (`resolution-cycle-up`),
/// `dpi_cycle_down` (`resolution-cycle-down`), and `disabled` (`none`).
pub fn validate_button_action(action: &str) -> Result<String, crate::error::LogiHubError> {
    let norm = action.trim().to_ascii_lowercase();
    match norm.as_str() {
        "disabled" | "none" => Ok("disabled".to_string()),
        "dpi_cycle_up" | "resolution-cycle-up" => Ok("dpi_cycle_up".to_string()),
        "dpi_cycle_down" | "resolution-cycle-down" => Ok("dpi_cycle_down".to_string()),
        _ => {
            if let Some(rest) = norm.strip_prefix("button ")
                && let Ok(num) = rest.trim().parse::<u8>()
                && (1..=5).contains(&num)
            {
                return Ok(format!("button {num}"));
            }
            Err(crate::error::LogiHubError::Unsupported(format!(
                "unsupported button action '{action}' (expected: button 1..5, dpi_cycle_up, dpi_cycle_down, disabled)"
            )))
        }
    }
}

/// Validates and sanitizes an EasyEffects EQ preset name against flag injection and path traversal.
pub fn validate_eq_preset_name(raw: &str) -> Result<String, crate::error::LogiHubError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err(crate::error::LogiHubError::Config(
            "EQ preset name must be between 1 and 64 characters".to_string(),
        ));
    }
    if trimmed.starts_with('-') {
        return Err(crate::error::LogiHubError::Config(
            "EQ preset name must not start with '-'".to_string(),
        ));
    }
    if trimmed.contains("..") || trimmed.contains('/') || trimmed.contains('\\') {
        return Err(crate::error::LogiHubError::Config(
            "EQ preset name must not contain path separators or '..'".to_string(),
        ));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
    {
        return Err(crate::error::LogiHubError::Config(
            "EQ preset name may only contain ASCII letters, digits, spaces, '-', '_', and '.'"
                .to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

/// Configurable desktop battery notification preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationSettings {
    /// Whether desktop battery notifications are enabled.
    pub enabled: bool,
    /// Discharge percentage milestones (e.g. `90, 80, ..., 10, 5`).
    pub thresholds: Vec<u8>,
    /// Notify when battery reaches 100% / Full.
    pub notify_full: bool,
    /// Notify when charger is plugged in or unplugged.
    pub notify_power_events: bool,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            thresholds: vec![90, 80, 70, 60, 50, 40, 30, 20, 10, 5],
            notify_full: true,
            notify_power_events: true,
        }
    }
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
    /// Optional persisted output volume (0-100) for PipeWire sink when profile activates.
    #[serde(default)]
    pub output_volume: Option<u8>,
    /// Optional persisted output mute state when profile activates.
    #[serde(default)]
    pub output_muted: Option<bool>,
    /// Optional persisted microphone volume (0-100) when profile activates.
    #[serde(default)]
    pub mic_volume: Option<u8>,
    /// Optional persisted microphone mute state when profile activates.
    #[serde(default)]
    pub mic_muted: Option<bool>,
}

impl Default for HeadsetSettings {
    fn default() -> Self {
        Self {
            sidetone: 20,
            inactive_timeout_min: 15,
            rgb: RgbConfig::default(),
            output_volume: None,
            output_muted: None,
            mic_volume: None,
            mic_muted: None,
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
    /// Custom button mappings persisted for this profile.
    #[serde(default)]
    pub buttons: Vec<ButtonMapping>,
}

impl Default for MouseSettings {
    fn default() -> Self {
        Self {
            dpi_stages: vec![400, 800, 1600, 3200],
            active_dpi: 800,
            polling_rate_hz: 1000,
            rgb: RgbConfig::default(),
            buttons: Vec::new(),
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
    /// Optional EasyEffects EQ preset to load when this profile activates.
    #[serde(default)]
    pub easyeffects_preset: Option<String>,
    /// Whether LIGHTSYNC RGB settings are synchronized across all connected devices.
    #[serde(default)]
    pub sync_lightsync_devices: bool,
}

/// Hardware category for an auto-detected Logitech peripheral.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DeviceCategory {
    /// Wireless or USB gaming headset.
    Headset,
    /// Gaming mouse.
    Mouse,
    /// Gaming keyboard.
    Keyboard,
    /// Webcam or streaming camera.
    Webcam,
    /// Uncategorized Logitech peripheral.
    #[default]
    Other,
}

/// Physical or wireless transport type shown in the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionKind {
    /// Logitech LIGHTSPEED wireless receiver.
    Lightspeed,
    /// Wired USB connection.
    #[default]
    Usb,
}

/// Auto-detected Logitech device entry surfaced in `DeviceStatus`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedDevice {
    /// Stable device key (e.g. `"g733"`, `"g403"`, or `"usb-046d-c08b"`).
    pub id: String,
    /// Human-readable product name.
    pub name: String,
    /// USB Vendor ID hex (`046d`).
    pub vid: String,
    /// USB Product ID hex.
    pub pid: String,
    /// Device category.
    pub category: DeviceCategory,
    /// Connection badge (`LIGHTSPEED` or `USB`).
    pub connection: ConnectionKind,
    /// Asset key used by the GUI to select a product image.
    pub image_key: String,
    /// Whether the device is actively online (false for sleeping wireless headsets).
    pub online: bool,
    /// Supported capability tags (`battery`, `rgb`, `dpi`, `buttons`, `sidetone`, `timeout`, `audio`).
    pub capabilities: Vec<String>,
}

/// Single rule mapping an active application/window matcher to a target profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoProfileRule {
    /// Case-insensitive process name, executable, or window class/title substring matcher.
    pub app_matcher: String,
    /// Target profile name from `AppConfig::profiles`.
    pub profile_name: String,
    /// Whether this rule is enabled for automatic switching.
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// Auto-Profile Switching settings persisted in `config.toml` and synced in `DeviceStatus`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AutoProfileSettings {
    /// Master switch enabling automatic profile switching by active window or process.
    #[serde(default)]
    pub enabled: bool,
    /// Ordered list of application rules evaluated top-to-bottom (first match wins).
    #[serde(default)]
    pub rules: Vec<AutoProfileRule>,
}

/// Aggregate hardware and profile status returned by the daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DeviceStatus {
    /// Logitech G733 headset state.
    pub g733: G733State,
    /// Logitech G403 HERO mouse state.
    pub g403: G403State,
    /// PipeWire audio output and microphone state.
    #[serde(default)]
    pub audio: AudioState,
    /// Active notification preferences.
    #[serde(default)]
    pub notifications: NotificationSettings,
    /// Auto-Profile Switching preferences and ordered rules.
    #[serde(default)]
    pub auto_profile: AutoProfileSettings,
    /// Auto-detected connected Logitech peripherals.
    #[serde(default)]
    pub devices: Vec<DetectedDevice>,
    /// Process name that triggered an automatic profile switch, if any.
    #[serde(default)]
    pub active_auto_app: Option<String>,
    /// Whether cross-device LIGHTSYNC RGB synchronization is enabled for the active profile.
    #[serde(default)]
    pub sync_lightsync_devices: bool,
    /// Currently active profile name.
    pub active_profile: String,
}
