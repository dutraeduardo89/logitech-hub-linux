//! TOML configuration loading, saving, and defaults.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::PineappleError;
use crate::models::{
    HeadsetSettings, MouseSettings, NotificationSettings, Profile, RgbConfig, RgbEffect,
};

/// Top-level persisted application configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    /// Name of the currently active profile.
    pub active_profile: String,
    /// Battery polling interval in seconds.
    pub poll_interval_secs: u64,
    /// Named profiles indexed by profile name.
    pub profiles: BTreeMap<String, Profile>,
    /// Desktop battery notification preferences.
    #[serde(default)]
    pub notifications: NotificationSettings,
    /// Process-name -> profile-name auto-switching rules (e.g. `"cs2" = "gaming"`).
    #[serde(default)]
    pub app_rules: BTreeMap<String, String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        let mut profiles = BTreeMap::new();

        profiles.insert(
            "default".to_string(),
            Profile {
                name: "default".to_string(),
                headset: HeadsetSettings::default(),
                mouse: MouseSettings::default(),
                easyeffects_preset: None,
            },
        );

        profiles.insert(
            "gaming".to_string(),
            Profile {
                name: "gaming".to_string(),
                headset: HeadsetSettings {
                    sidetone: 35,
                    inactive_timeout_min: 30,
                    rgb: RgbConfig {
                        effect: RgbEffect::Cycle,
                        speed: 7,
                        ..RgbConfig::default()
                    },
                },
                mouse: MouseSettings {
                    dpi_stages: vec![400, 800, 1600],
                    active_dpi: 800,
                    polling_rate_hz: 1000,
                    rgb: RgbConfig {
                        effect: RgbEffect::Breathing,
                        color_hex: "#FF5500".to_string(),
                        speed: 6,
                        ..RgbConfig::default()
                    },
                    buttons: Vec::new(),
                },
                easyeffects_preset: None,
            },
        );

        profiles.insert(
            "work".to_string(),
            Profile {
                name: "work".to_string(),
                headset: HeadsetSettings {
                    sidetone: 15,
                    inactive_timeout_min: 15,
                    rgb: RgbConfig {
                        enabled: false,
                        effect: RgbEffect::Off,
                        ..RgbConfig::default()
                    },
                },
                mouse: MouseSettings {
                    dpi_stages: vec![800, 1200, 1600],
                    active_dpi: 1200,
                    polling_rate_hz: 500,
                    rgb: RgbConfig {
                        effect: RgbEffect::Fixed,
                        color_hex: "#3A86FF".to_string(),
                        ..RgbConfig::default()
                    },
                    buttons: Vec::new(),
                },
                easyeffects_preset: None,
            },
        );

        Self {
            active_profile: "default".to_string(),
            poll_interval_secs: 15,
            profiles,
            notifications: NotificationSettings::default(),
            app_rules: BTreeMap::new(),
        }
    }
}

/// Returns the default configuration file path (`~/.config/logitech-hub-linux/config.toml`).
pub fn default_config_path() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg).join("logitech-hub-linux/config.toml");
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        return PathBuf::from(home).join(".config/logitech-hub-linux/config.toml");
    }
    PathBuf::from("logitech-hub-linux.toml")
}

impl AppConfig {
    /// Loads configuration from `path`, falling back to defaults if missing or corrupted.
    ///
    /// Returns `(config, Some(warning))` when the file exists but cannot be read or parsed.
    pub fn load_from_path(path: &Path) -> (Self, Option<String>) {
        if !path.exists() {
            return (Self::default(), None);
        }

        let contents = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) => {
                return (
                    Self::default(),
                    Some(format!("failed to read {}: {err}", path.display())),
                );
            }
        };

        match toml::from_str::<Self>(&contents) {
            Ok(cfg) => (cfg, None),
            Err(err) => (
                Self::default(),
                Some(format!(
                    "corrupted config at {}, using defaults: {err}",
                    path.display()
                )),
            ),
        }
    }

    /// Persists the configuration as TOML to `path`, creating parent directories if needed.
    pub fn save_to_path(&self, path: &Path) -> Result<(), PineappleError> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }

        let toml_text = toml::to_string_pretty(self)
            .map_err(|err| PineappleError::Serialization(err.to_string()))?;
        fs::write(path, toml_text)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_file(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock before unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!("pineapple_hub_{name}_{nanos}.toml"))
    }

    #[test]
    fn missing_config_returns_defaults_without_warning() {
        let path = temp_file("missing");
        let (cfg, warning) = AppConfig::load_from_path(&path);
        assert!(warning.is_none());
        assert_eq!(cfg.active_profile, "default");
        assert_eq!(cfg.poll_interval_secs, 15);
        assert!(cfg.profiles.contains_key("gaming"));
        assert!(cfg.profiles.contains_key("work"));
    }

    #[test]
    fn save_and_load_round_trip() {
        let path = temp_file("roundtrip");
        let cfg = AppConfig {
            active_profile: "gaming".to_string(),
            ..Default::default()
        };
        cfg.save_to_path(&path).expect("save config");

        let (loaded, warning) = AppConfig::load_from_path(&path);
        assert!(warning.is_none());
        assert_eq!(loaded, cfg);

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn corrupted_config_falls_back_with_warning() {
        let path = temp_file("corrupted");
        fs::write(&path, "not = [valid toml").expect("write corrupted file");

        let (loaded, warning) = AppConfig::load_from_path(&path);
        assert!(warning.is_some());
        assert_eq!(loaded, AppConfig::default());

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn legacy_rgb_toml_deserializes_with_default_brightness_and_sync() {
        let path = temp_file("legacy_rgb");
        let legacy_toml = r##"
active_profile = "default"
poll_interval_secs = 15

[profiles.default]
name = "default"

[profiles.default.headset]
sidetone = 20
inactive_timeout_min = 15

[profiles.default.headset.rgb]
enabled = true
effect = "fixed"
color_hex = "#00B8FC"
speed = 5
battery_reactive = false

[profiles.default.mouse]
dpi_stages = [400, 800, 1600, 3200]
active_dpi = 800
polling_rate_hz = 1000

[profiles.default.mouse.rgb]
enabled = true
effect = "fixed"
color_hex = "#00B8FC"
speed = 5
battery_reactive = false
"##;
        fs::write(&path, legacy_toml).expect("write legacy config");
        let (loaded, warning) = AppConfig::load_from_path(&path);
        assert!(warning.is_none(), "unexpected warning: {warning:?}");
        let prof = loaded.profiles.get("default").expect("default profile");
        assert_eq!(prof.headset.rgb.brightness, 100);
        assert!(prof.headset.rgb.sync_zones);
        assert_eq!(prof.headset.rgb.secondary_color_hex, None);
        assert_eq!(prof.mouse.rgb.brightness, 100);
        assert!(prof.mouse.rgb.sync_zones);
        let _ = fs::remove_file(&path);
    }
}
