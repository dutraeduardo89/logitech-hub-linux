//! Persistent battery drain-rate calibration per headset model.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Persisted battery calibration store (`~/.local/share/logitech-hub-linux/calibration.toml`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BatteryCalibrationStore {
    /// Observed minutes-per-percent discharge rate keyed by model/mode (e.g. `"g733_leds_on"`).
    #[serde(default)]
    pub minutes_per_percent: BTreeMap<String, f32>,
}

/// Returns the default calibration file path.
pub fn default_calibration_path() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME")
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg).join("logitech-hub-linux/calibration.toml");
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        return PathBuf::from(home).join(".local/share/logitech-hub-linux/calibration.toml");
    }
    PathBuf::from("calibration.toml")
}

impl BatteryCalibrationStore {
    /// Loads calibration data from `path`, falling back to empty defaults on missing/corrupt file.
    pub fn load_from_path(path: &Path) -> Self {
        let Ok(text) = fs::read_to_string(path) else {
            return Self::default();
        };
        toml::from_str(&text).unwrap_or_default()
    }

    /// Saves calibration data to `path`.
    pub fn save_to_path(&self, path: &Path) {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(text) = toml::to_string_pretty(self) {
            let _ = fs::write(path, text);
        }
    }

    /// Returns the calibrated rated total runtime in minutes (`100% * minutes_per_percent`), if valid.
    pub fn calibrated_total_minutes(&self, key: &str) -> Option<u32> {
        let rate = self.minutes_per_percent.get(key).copied()?;
        if (3.0..=45.0).contains(&rate) {
            Some((rate * 100.0).round() as u32)
        } else {
            None
        }
    }

    /// Updates the EMA discharge rate (`minutes_per_percent`) for `key`.
    pub fn record_sample(&mut self, key: &str, observed_mins_per_pct: f32) {
        if !(3.0..=45.0).contains(&observed_mins_per_pct) {
            return;
        }
        let next = match self.minutes_per_percent.get(key).copied() {
            Some(prev) => prev * 0.7 + observed_mins_per_pct * 0.3,
            None => observed_mins_per_pct,
        };
        self.minutes_per_percent.insert(key.to_string(), next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_cal(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!("logihub_cal_{name}_{nanos}.toml"))
    }

    #[test]
    fn calibration_ema_and_persistence() {
        let path = temp_cal("ema");
        let mut store = BatteryCalibrationStore::default();
        store.record_sample("g733_leds_on", 12.0);
        assert_eq!(store.calibrated_total_minutes("g733_leds_on"), Some(1200));

        store.record_sample("g733_leds_on", 15.0);
        store.save_to_path(&path);

        let loaded = BatteryCalibrationStore::load_from_path(&path);
        let rate = loaded.minutes_per_percent["g733_leds_on"];
        assert!((rate - 12.9).abs() < 0.01);

        let _ = fs::remove_file(&path);
    }
}
