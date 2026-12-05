//! Profile application across G733, G403 HERO, and OpenRGB backends.

use std::sync::Arc;

use pineapple_core::models::Profile;
use tokio::sync::RwLock;

use crate::g403::RatbagG403Backend;
use crate::g733::HidapiG733Backend;
use crate::state::DaemonState;

/// Applies ONLY the G403 HERO settings from `profile` via `ratbagd`.
pub async fn apply_g403_profile(
    profile: &Profile,
    state: &Arc<RwLock<DaemonState>>,
) -> Vec<String> {
    let mut warnings = Vec::new();

    let g403 = RatbagG403Backend::new();
    if !profile.mouse.dpi_stages.is_empty()
        && let Err(err) = g403.set_dpi_stages(&profile.mouse.dpi_stages).await
    {
        warnings.push(format!("G403 dpi_stages: {err}"));
    }
    if let Err(err) = g403.set_active_dpi(profile.mouse.active_dpi).await {
        warnings.push(format!("G403 active_dpi: {err}"));
    }
    if let Err(err) = g403.set_polling_rate(profile.mouse.polling_rate_hz).await {
        warnings.push(format!("G403 polling_rate: {err}"));
    }
    for btn in &profile.mouse.buttons {
        if let Err(err) = g403.set_button_mapping(btn.index, &btn.action).await {
            warnings.push(format!("G403 button {}: {err}", btn.index));
        }
    }
    if let Err(err) = g403.set_leds(&profile.mouse.rgb).await {
        warnings.push(format!("G403 LEDs: {err}"));
    }

    let mut guard = state.write().await;
    if let Ok(mut refreshed) = g403.read_state().await {
        refreshed.rgb = profile.mouse.rgb.clone();
        guard.status.g403 = refreshed;
    } else {
        guard.status.g403.rgb = profile.mouse.rgb.clone();
    }

    warnings
}

/// Applies ONLY the G733 headset settings from `profile` via HID++ 2.0.
///
/// Never touches G403 HERO state so headset wake/reconnect syncs cannot overwrite mouse settings.
pub async fn apply_g733_profile(
    profile: &Profile,
    state: &Arc<RwLock<DaemonState>>,
) -> Vec<String> {
    let mut warnings = Vec::new();

    let sidetone = profile.headset.sidetone;
    let timeout_min = profile.headset.inactive_timeout_min;
    let g733_rgb = profile.headset.rgb.clone();
    let g733_battery = {
        let mut guard = state.write().await;
        guard.status.g733.sidetone = Some(sidetone);
        guard.status.g733.inactive_timeout_min = Some(timeout_min);
        guard.status.g733.rgb = g733_rgb.clone();
        guard.status.g733.battery.clone()
    };

    let g733_res = tokio::task::spawn_blocking(move || {
        let mut backend = HidapiG733Backend::new();
        let mut errs = Vec::new();
        if let Err(err) = backend.set_sidetone(sidetone) {
            errs.push(format!("G733 sidetone: {err}"));
        }
        if let Err(err) = backend.set_inactive_timeout(timeout_min) {
            errs.push(format!("G733 inactive_timeout: {err}"));
        }
        if let Err(err) = backend.set_rgb(&g733_rgb, Some(&g733_battery)) {
            errs.push(format!("G733 LEDs: {err}"));
        }
        errs
    })
    .await;

    match g733_res {
        Ok(mut errs) => warnings.append(&mut errs),
        Err(err) => warnings.push(format!("G733 task error: {err}")),
    }

    warnings
}

/// Applies `profile` across all native hardware backends, returning non-fatal warnings.
pub async fn apply_profile(profile: &Profile, state: &Arc<RwLock<DaemonState>>) -> Vec<String> {
    let mut warnings = apply_g403_profile(profile, state).await;
    warnings.extend(apply_g733_profile(profile, state).await);

    // Optional EasyEffects EQ preset.
    if let Some(ref preset) = profile.easyeffects_preset
        && !preset.trim().is_empty()
    {
        let preset_name = preset.clone();
        let ee_res = tokio::task::spawn_blocking(move || {
            std::process::Command::new("easyeffects")
                .args(["-l", &preset_name])
                .output()
        })
        .await;
        match ee_res {
            Ok(Ok(out)) if !out.status.success() => {
                warnings.push(format!(
                    "EasyEffects preset '{}' failed: {}",
                    preset,
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
            Ok(Err(err)) => {
                warnings.push(format!("EasyEffects unavailable: {err}"));
            }
            Err(err) => warnings.push(format!("EasyEffects task error: {err}")),
            _ => {}
        }
    }

    warnings
}

#[cfg(test)]
mod tests {
    use super::*;
    use pineapple_core::config::AppConfig;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_cfg(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!("pineapple_profiles_{name}_{nanos}.toml"))
    }

    #[tokio::test]
    async fn apply_profile_updates_state_gracefully_when_backends_offline() {
        let cfg_path = temp_cfg("apply");
        let cfg = AppConfig::default();
        let gaming = cfg.profiles.get("gaming").unwrap().clone();
        let state = Arc::new(RwLock::new(DaemonState::new(cfg, cfg_path.clone())));

        let _warnings = apply_profile(&gaming, &state).await;

        let guard = state.read().await;
        assert_eq!(guard.status.g733.sidetone, Some(gaming.headset.sidetone));
        assert_eq!(
            guard.status.g733.inactive_timeout_min,
            Some(gaming.headset.inactive_timeout_min)
        );
        assert_eq!(guard.status.g733.rgb, gaming.headset.rgb);
        assert_eq!(guard.status.g403.rgb, gaming.mouse.rgb);
    }

    #[test]
    fn active_profile_persists_across_config_reload() {
        let cfg_path = temp_cfg("persist");
        let cfg = AppConfig {
            active_profile: "work".to_string(),
            ..Default::default()
        };
        cfg.save_to_path(&cfg_path).expect("save config");

        let (reloaded, warning) = AppConfig::load_from_path(&cfg_path);
        assert!(warning.is_none());
        assert_eq!(reloaded.active_profile, "work");

        let _ = fs::remove_file(&cfg_path);
    }

    #[tokio::test]
    async fn g733_sync_does_not_overwrite_g403_settings() {
        use pineapple_core::models::{RgbConfig, RgbEffect};

        let cfg_path = temp_cfg("per_device_sync");
        let cfg = AppConfig::default();
        let state = Arc::new(RwLock::new(DaemonState::new(cfg, cfg_path.clone())));

        // Simulate user customizing G403 DPI and RGB color.
        {
            let mut guard = state.write().await;
            guard.status.g403.active_dpi = Some(1600);
            guard.status.g403.polling_rate_hz = Some(500);
            guard.status.g403.rgb = RgbConfig {
                enabled: true,
                effect: RgbEffect::Fixed,
                color_hex: "#FF0055".into(),
                speed: 5,
                battery_reactive: false,
                ..RgbConfig::default()
            };
        }

        // G733 reconnect triggers apply_g733_profile with a profile whose mouse has 800 DPI / cyan.
        let mut profile = AppConfig::default()
            .profiles
            .get("default")
            .unwrap()
            .clone();
        profile.mouse.active_dpi = 800;
        profile.mouse.rgb.color_hex = "#00B4D8".into();
        let _ = apply_g733_profile(&profile, &state).await;

        let guard = state.read().await;
        assert_eq!(guard.status.g403.active_dpi, Some(1600));
        assert_eq!(guard.status.g403.polling_rate_hz, Some(500));
        assert_eq!(guard.status.g403.rgb.color_hex, "#FF0055");
        let _ = fs::remove_file(&cfg_path);
    }
}
