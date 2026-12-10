//! TOML configuration loading, saving, and defaults.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::LogiHubError;
use crate::models::{
    AutoProfileRule, AutoProfileSettings, HeadsetSettings, MouseSettings, NotificationSettings,
    Profile, RgbConfig, RgbEffect, validate_eq_preset_name,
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
    /// Auto-Profile Switching preferences and ordered application rules.
    #[serde(default)]
    pub auto_profile: AutoProfileSettings,
    /// Legacy process-name -> profile-name rules (migrated to `auto_profile` on load).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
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
                sync_lightsync_devices: false,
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
                    ..HeadsetSettings::default()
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
                sync_lightsync_devices: false,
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
                    ..HeadsetSettings::default()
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
                sync_lightsync_devices: false,
            },
        );

        Self {
            active_profile: "default".to_string(),
            poll_interval_secs: 15,
            profiles,
            notifications: NotificationSettings::default(),
            auto_profile: AutoProfileSettings::default(),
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
            Ok(mut cfg) => {
                cfg.migrate_legacy_app_rules();
                (cfg, None)
            }
            Err(err) => (
                Self::default(),
                Some(format!(
                    "corrupted config at {}, using defaults: {err}",
                    path.display()
                )),
            ),
        }
    }

    /// Validates configuration invariants and value bounds.
    pub fn validate(&self) -> Result<(), LogiHubError> {
        if self.active_profile.trim().is_empty() {
            return Err(LogiHubError::Config(
                "active_profile must not be empty".to_string(),
            ));
        }
        if self.profiles.is_empty() {
            return Err(LogiHubError::Config(
                "profiles must contain at least one profile".to_string(),
            ));
        }
        if !self.profiles.contains_key(&self.active_profile) {
            return Err(LogiHubError::Config(format!(
                "active_profile '{}' does not exist in profiles",
                self.active_profile
            )));
        }
        if !(1..=3600).contains(&self.poll_interval_secs) {
            return Err(LogiHubError::Config(
                "poll_interval_secs must be between 1 and 3600".to_string(),
            ));
        }

        for (key, profile) in &self.profiles {
            if profile.name.trim().is_empty() {
                return Err(LogiHubError::Config(format!(
                    "profile '{key}' must have a non-empty name"
                )));
            }
            if profile.name != *key {
                return Err(LogiHubError::Config(format!(
                    "profile key '{key}' does not match profile.name '{}'",
                    profile.name
                )));
            }
            if profile.headset.sidetone > 100 {
                return Err(LogiHubError::Config(format!(
                    "profile '{key}': headset.sidetone must be <= 100"
                )));
            }
            if let Some(vol) = profile.headset.output_volume
                && vol > 100
            {
                return Err(LogiHubError::Config(format!(
                    "profile '{key}': headset.output_volume must be <= 100"
                )));
            }
            if let Some(vol) = profile.headset.mic_volume
                && vol > 100
            {
                return Err(LogiHubError::Config(format!(
                    "profile '{key}': headset.mic_volume must be <= 100"
                )));
            }
            if let Some(ref preset) = profile.easyeffects_preset
                && !preset.trim().is_empty()
            {
                validate_eq_preset_name(preset)?;
            }
            validate_rgb(&profile.headset.rgb, &format!("profile '{key}' headset"))?;

            if !(1..=5).contains(&profile.mouse.dpi_stages.len()) {
                return Err(LogiHubError::Config(format!(
                    "profile '{key}': mouse.dpi_stages must have 1 to 5 entries"
                )));
            }
            for &dpi in &profile.mouse.dpi_stages {
                if !(100..=25600).contains(&dpi) {
                    return Err(LogiHubError::Config(format!(
                        "profile '{key}': mouse DPI stage {dpi} must be in 100..=25600"
                    )));
                }
            }
            if !profile.mouse.dpi_stages.contains(&profile.mouse.active_dpi) {
                return Err(LogiHubError::Config(format!(
                    "profile '{key}': mouse.active_dpi ({}) must be one of dpi_stages",
                    profile.mouse.active_dpi
                )));
            }
            if !matches!(profile.mouse.polling_rate_hz, 125 | 250 | 500 | 1000) {
                return Err(LogiHubError::Config(format!(
                    "profile '{key}': mouse.polling_rate_hz ({}) must be 125, 250, 500, or 1000",
                    profile.mouse.polling_rate_hz
                )));
            }
            validate_rgb(&profile.mouse.rgb, &format!("profile '{key}' mouse"))?;
            if profile.sync_lightsync_devices
                && (profile.headset.rgb.effect == RgbEffect::BatteryReactive
                    || profile.mouse.rgb.effect == RgbEffect::BatteryReactive)
            {
                return Err(LogiHubError::Config(format!(
                    "profile '{key}': sync_lightsync_devices cannot be enabled while effect is battery_reactive"
                )));
            }
        }

        for &threshold in &self.notifications.thresholds {
            if !(1..=100).contains(&threshold) {
                return Err(LogiHubError::Config(format!(
                    "notifications.thresholds entry {threshold} must be in 1..=100"
                )));
            }
        }

        for (app, target) in &self.app_rules {
            validate_auto_rule_fields(app, target, &self.profiles, "app_rules")?;
        }
        validate_auto_profile_settings(&self.auto_profile, &self.profiles)?;

        Ok(())
    }

    /// Migrates legacy `[app_rules]` entries into `auto_profile` when `auto_profile.rules` is empty.
    pub fn migrate_legacy_app_rules(&mut self) {
        if self.auto_profile.rules.is_empty() && !self.app_rules.is_empty() {
            for (app, target) in std::mem::take(&mut self.app_rules) {
                self.auto_profile.rules.push(AutoProfileRule {
                    app_matcher: app,
                    profile_name: target,
                    enabled: true,
                });
            }
            self.auto_profile.enabled = true;
        }
    }

    /// Validates and normalizes `settings` against the profiles currently defined in `self`.
    pub fn normalize_auto_profile(
        &self,
        settings: &AutoProfileSettings,
    ) -> Result<AutoProfileSettings, LogiHubError> {
        validate_auto_profile_settings(settings, &self.profiles)
    }

    /// Serializes the configuration as pretty TOML.
    pub fn to_pretty_toml(&self) -> Result<String, LogiHubError> {
        toml::to_string_pretty(self).map_err(|err| LogiHubError::Serialization(err.to_string()))
    }

    /// Parses and strictly validates a TOML configuration document before accepting it.
    pub fn from_validated_toml(toml_str: &str) -> Result<Self, LogiHubError> {
        if toml_str.trim().is_empty() {
            return Err(LogiHubError::Config("config TOML is empty".to_string()));
        }
        if toml_str.len() > 1_048_576 {
            return Err(LogiHubError::Config(
                "config TOML exceeds 1 MiB size limit".to_string(),
            ));
        }
        let mut cfg = toml::from_str::<Self>(toml_str)
            .map_err(|err| LogiHubError::Config(format!("invalid TOML syntax or fields: {err}")))?;
        cfg.migrate_legacy_app_rules();
        cfg.validate()?;
        Ok(cfg)
    }

    /// Atomically persists the configuration as TOML to `path` with `0600` permissions on Unix.
    pub fn save_to_path(&self, path: &Path) -> Result<(), LogiHubError> {
        let toml_text = self.to_pretty_toml()?;
        write_atomic_secure(path, &toml_text)
    }
}

/// Atomically writes `contents` to `path` via a unique sibling temp file and enforces `0600` on Unix.
pub fn write_atomic_secure(path: &Path, contents: &str) -> Result<(), LogiHubError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("config.toml");
    let tmp_path = path.with_file_name(format!(".{file_name}.tmp.{}.{nanos}", std::process::id()));

    let write_res: Result<(), LogiHubError> = (|| {
        let mut opts = OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp_path)?;
        file.write_all(contents.as_bytes())?;
        file.flush()?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(LogiHubError::Io(err));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }

    Ok(())
}

fn validate_rgb(rgb: &RgbConfig, context: &str) -> Result<(), LogiHubError> {
    if !is_valid_hex_color(&rgb.color_hex) {
        return Err(LogiHubError::Config(format!(
            "{context}: rgb.color_hex '{}' must be #RRGGBB",
            rgb.color_hex
        )));
    }
    if let Some(secondary) = &rgb.secondary_color_hex
        && !is_valid_hex_color(secondary)
    {
        return Err(LogiHubError::Config(format!(
            "{context}: rgb.secondary_color_hex '{secondary}' must be #RRGGBB"
        )));
    }
    if !(1..=10).contains(&rgb.speed) {
        return Err(LogiHubError::Config(format!(
            "{context}: rgb.speed ({}) must be in 1..=10",
            rgb.speed
        )));
    }
    if rgb.brightness > 100 {
        return Err(LogiHubError::Config(format!(
            "{context}: rgb.brightness ({}) must be <= 100",
            rgb.brightness
        )));
    }
    Ok(())
}

fn is_valid_hex_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

const MAX_AUTO_PROFILE_RULES: usize = 64;
const MAX_AUTO_PROFILE_MATCHER_LEN: usize = 128;

fn validate_auto_rule_fields(
    app_matcher: &str,
    profile_name: &str,
    profiles: &BTreeMap<String, Profile>,
    context: &str,
) -> Result<(String, String), LogiHubError> {
    let matcher = app_matcher.trim();
    let target = profile_name.trim();
    if matcher.is_empty() || target.is_empty() {
        return Err(LogiHubError::Config(format!(
            "{context} entries must have non-empty app_matcher and profile_name"
        )));
    }
    if matcher.len() > MAX_AUTO_PROFILE_MATCHER_LEN {
        return Err(LogiHubError::Config(format!(
            "{context} app_matcher '{matcher}' exceeds {MAX_AUTO_PROFILE_MATCHER_LEN} bytes"
        )));
    }
    if matcher.chars().any(|c| c.is_control()) || target.chars().any(|c| c.is_control()) {
        return Err(LogiHubError::Config(format!(
            "{context} entries must not contain control characters"
        )));
    }
    if !profiles.contains_key(target) {
        return Err(LogiHubError::Config(format!(
            "{context} target profile '{target}' for '{matcher}' does not exist"
        )));
    }
    Ok((matcher.to_string(), target.to_string()))
}

/// Validates and normalizes `AutoProfileSettings` against existing `profiles`.
pub fn validate_auto_profile_settings(
    settings: &AutoProfileSettings,
    profiles: &BTreeMap<String, Profile>,
) -> Result<AutoProfileSettings, LogiHubError> {
    if settings.rules.len() > MAX_AUTO_PROFILE_RULES {
        return Err(LogiHubError::Config(format!(
            "auto_profile.rules exceeds maximum of {MAX_AUTO_PROFILE_RULES} rules"
        )));
    }
    let mut seen = std::collections::HashSet::with_capacity(settings.rules.len());
    let mut normalized_rules = Vec::with_capacity(settings.rules.len());
    for rule in &settings.rules {
        let (matcher, target) = validate_auto_rule_fields(
            &rule.app_matcher,
            &rule.profile_name,
            profiles,
            "auto_profile",
        )?;
        let key = matcher.to_lowercase();
        if !seen.insert(key) {
            return Err(LogiHubError::Config(format!(
                "duplicate auto_profile rule matcher '{matcher}'"
            )));
        }
        normalized_rules.push(AutoProfileRule {
            app_matcher: matcher,
            profile_name: target,
            enabled: rule.enabled,
        });
    }
    Ok(AutoProfileSettings {
        enabled: settings.enabled,
        rules: normalized_rules,
    })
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
        std::env::temp_dir().join(format!("logihub_{name}_{nanos}.toml"))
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

    #[test]
    fn export_import_round_trip_validates() {
        let mut cfg = AppConfig {
            active_profile: "gaming".to_string(),
            ..Default::default()
        };
        cfg.notifications.thresholds = vec![25, 10, 5];
        let exported = cfg.to_pretty_toml().expect("export pretty toml");
        let imported = AppConfig::from_validated_toml(&exported).expect("import valid toml");
        assert_eq!(imported, cfg);
    }

    #[test]
    fn import_rejects_empty_and_malformed_toml() {
        assert!(matches!(
            AppConfig::from_validated_toml("   \n\t "),
            Err(LogiHubError::Config(_))
        ));
        assert!(matches!(
            AppConfig::from_validated_toml("active_profile = [broken"),
            Err(LogiHubError::Config(_))
        ));
    }

    #[test]
    fn import_rejects_invalid_values() {
        let bad_active = AppConfig {
            active_profile: "ghost".to_string(),
            ..Default::default()
        };
        let toml_bad_active = bad_active.to_pretty_toml().unwrap();
        assert!(matches!(
            AppConfig::from_validated_toml(&toml_bad_active),
            Err(LogiHubError::Config(_))
        ));

        let mut bad_hex = AppConfig::default();
        bad_hex
            .profiles
            .get_mut("default")
            .unwrap()
            .headset
            .rgb
            .color_hex = "00B8FC".to_string();
        let toml_bad_hex = bad_hex.to_pretty_toml().unwrap();
        assert!(matches!(
            AppConfig::from_validated_toml(&toml_bad_hex),
            Err(LogiHubError::Config(_))
        ));

        let mut bad_rate = AppConfig::default();
        bad_rate
            .profiles
            .get_mut("default")
            .unwrap()
            .mouse
            .polling_rate_hz = 333;
        let toml_bad_rate = bad_rate.to_pretty_toml().unwrap();
        assert!(matches!(
            AppConfig::from_validated_toml(&toml_bad_rate),
            Err(LogiHubError::Config(_))
        ));

        let mut bad_thresh = AppConfig::default();
        bad_thresh.notifications.thresholds = vec![10, 150];
        let toml_bad_thresh = bad_thresh.to_pretty_toml().unwrap();
        assert!(matches!(
            AppConfig::from_validated_toml(&toml_bad_thresh),
            Err(LogiHubError::Config(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn save_to_path_sets_0600_and_is_atomic() {
        use std::os::unix::fs::PermissionsExt;
        let path = temp_file("atomic_0600");
        let cfg = AppConfig::default();
        cfg.save_to_path(&path).expect("atomic save");
        let mode = fs::metadata(&path).expect("metadata").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn legacy_config_without_auto_profile_and_with_app_rules_migrates_cleanly() {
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

[profiles.gaming]
name = "gaming"

[profiles.gaming.headset]
sidetone = 35
inactive_timeout_min = 30

[profiles.gaming.headset.rgb]
enabled = true
effect = "cycle"
color_hex = "#00B8FC"
speed = 7
battery_reactive = false

[profiles.gaming.mouse]
dpi_stages = [400, 800, 1600]
active_dpi = 800
polling_rate_hz = 1000

[profiles.gaming.mouse.rgb]
enabled = true
effect = "breathing"
color_hex = "#FF5500"
speed = 6
battery_reactive = false

[app_rules]
cs2 = "gaming"
"##;
        let cfg = AppConfig::from_validated_toml(legacy_toml).expect("migrate legacy app_rules");
        assert!(cfg.auto_profile.enabled);
        assert!(cfg.app_rules.is_empty());
        assert_eq!(
            cfg.auto_profile.rules,
            vec![AutoProfileRule {
                app_matcher: "cs2".to_string(),
                profile_name: "gaming".to_string(),
                enabled: true,
            }]
        );
    }

    #[test]
    fn auto_profile_validation_rejects_invalid_rules() {
        let mut cfg = AppConfig::default();

        // Empty matcher
        cfg.auto_profile.rules = vec![AutoProfileRule {
            app_matcher: "   ".to_string(),
            profile_name: "gaming".to_string(),
            enabled: true,
        }];
        assert!(matches!(cfg.validate(), Err(LogiHubError::Config(_))));

        // Control char
        cfg.auto_profile.rules = vec![AutoProfileRule {
            app_matcher: "cs2\nrm".to_string(),
            profile_name: "gaming".to_string(),
            enabled: true,
        }];
        assert!(matches!(cfg.validate(), Err(LogiHubError::Config(_))));

        // Too long matcher
        cfg.auto_profile.rules = vec![AutoProfileRule {
            app_matcher: "a".repeat(129),
            profile_name: "gaming".to_string(),
            enabled: true,
        }];
        assert!(matches!(cfg.validate(), Err(LogiHubError::Config(_))));

        // Unknown profile
        cfg.auto_profile.rules = vec![AutoProfileRule {
            app_matcher: "cs2".to_string(),
            profile_name: "nonexistent".to_string(),
            enabled: true,
        }];
        assert!(matches!(cfg.validate(), Err(LogiHubError::Config(_))));

        // Case-insensitive duplicate
        cfg.auto_profile.rules = vec![
            AutoProfileRule {
                app_matcher: "CS2".to_string(),
                profile_name: "gaming".to_string(),
                enabled: true,
            },
            AutoProfileRule {
                app_matcher: "cs2".to_string(),
                profile_name: "work".to_string(),
                enabled: true,
            },
        ];
        assert!(matches!(cfg.validate(), Err(LogiHubError::Config(_))));
    }

    #[test]
    fn legacy_config_without_sync_lightsync_devices_defaults_false_and_validates() {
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
battery_reactive = true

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
        let cfg = AppConfig::from_validated_toml(legacy_toml)
            .expect("legacy config without sync_lightsync_devices must load");
        assert!(!cfg.profiles["default"].sync_lightsync_devices);
    }

    #[test]
    fn sync_lightsync_devices_validation_and_atomic_0600_persistence() {
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt;

        let mut cfg = AppConfig::default();
        let default_prof = cfg.profiles.get_mut("default").unwrap();
        default_prof.sync_lightsync_devices = true;
        default_prof.headset.rgb.effect = RgbEffect::BatteryReactive;
        assert!(matches!(cfg.validate(), Err(LogiHubError::Config(_))));

        let default_prof = cfg.profiles.get_mut("default").unwrap();
        default_prof.headset.rgb.effect = RgbEffect::Breathing;
        default_prof.headset.rgb.battery_reactive = false;
        default_prof.headset.rgb.speed = 8;
        default_prof.mouse.rgb = default_prof.headset.rgb.clone();
        cfg.validate().expect("valid cross-device sync profile");

        let path = temp_file("sync_0600");
        cfg.save_to_path(&path).expect("save synced config");
        #[cfg(unix)]
        {
            let mode = fs::metadata(&path).expect("metadata").permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let (reloaded, warn) = AppConfig::load_from_path(&path);
        assert!(warn.is_none());
        assert!(reloaded.profiles["default"].sync_lightsync_devices);
        assert_eq!(reloaded.profiles["default"].headset.rgb.speed, 8);
        let _ = fs::remove_file(&path);
    }
}
