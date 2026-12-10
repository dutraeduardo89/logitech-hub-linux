//! Profile application across G733, G403 HERO, and OpenRGB backends.

use std::sync::Arc;

use logihub_core::error::LogiHubError;
use logihub_core::models::{HeadsetSettings, Profile};
use tokio::sync::RwLock;

use crate::audio::WpctlAudioBackend;
use crate::g403::G403HybridBackend;
use crate::g733::HidapiG733Backend;
use crate::state::DaemonState;

/// Applies ONLY the G403 HERO settings from `profile` via native HID++ 2.0 (fallback `ratbagd`).
pub async fn apply_g403_profile(
    profile: &Profile,
    state: &Arc<RwLock<DaemonState>>,
) -> Vec<String> {
    let hid_actor = state.read().await.hid_actor.clone();
    let g403 = G403HybridBackend::new(hid_actor);
    let warnings = g403.apply_mouse_profile(&profile.mouse).await;

    let refreshed_opt = g403.read_state().await.ok();
    let mut guard = state.write().await;
    if let Some(mut refreshed) = refreshed_opt {
        refreshed.rgb = profile.mouse.rgb.clone();
        if !profile.mouse.buttons.is_empty() {
            // Merge persisted profile button overrides over live state when hardware read omits them.
            if refreshed.buttons.is_empty() {
                refreshed.buttons = profile.mouse.buttons.clone();
            } else {
                for btn in &profile.mouse.buttons {
                    if let Some(existing) =
                        refreshed.buttons.iter_mut().find(|b| b.index == btn.index)
                    {
                        existing.action = btn.action.clone();
                    } else {
                        refreshed.buttons.push(btn.clone());
                    }
                }
            }
        }
        guard.status.g403 = refreshed;
    } else {
        guard.status.g403.rgb = profile.mouse.rgb.clone();
        if !profile.mouse.buttons.is_empty() {
            guard.status.g403.buttons = profile.mouse.buttons.clone();
        }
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

    let sidetone = profile.headset.sidetone.min(100);
    let timeout_min = profile.headset.inactive_timeout_min;
    let g733_rgb = profile.headset.rgb.clone();
    let (g733_battery, hid_actor) = {
        let mut guard = state.write().await;
        guard.status.g733.sidetone = Some(sidetone);
        guard.status.g733.inactive_timeout_min = Some(timeout_min);
        guard.status.g733.rgb = g733_rgb.clone();
        (guard.status.g733.battery.clone(), guard.hid_actor.clone())
    };

    if let Some(actor) = hid_actor {
        let mut errs = actor
            .apply_g733_profile(sidetone, timeout_min, g733_rgb, Some(g733_battery))
            .await;
        warnings.append(&mut errs);
    } else {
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
    }

    warnings
}

async fn apply_audio_profile(
    headset: &HeadsetSettings,
    state: &Arc<RwLock<DaemonState>>,
) -> Vec<String> {
    let out_vol = headset.output_volume.map(|v| v.min(100));
    let out_mute = headset.output_muted;
    let mic_vol = headset.mic_volume.map(|v| v.min(100));
    let mic_mute = headset.mic_muted;

    if out_vol.is_none() && out_mute.is_none() && mic_vol.is_none() && mic_mute.is_none() {
        return Vec::new();
    }

    let res = tokio::task::spawn_blocking(move || {
        let backend = WpctlAudioBackend::new();
        let mut errs = Vec::new();
        if let Some(vol) = out_vol
            && let Err(err) = backend.set_output_volume(vol)
        {
            errs.push(format!("PipeWire output volume: {err}"));
        }
        if let Some(muted) = out_mute
            && let Err(err) = backend.set_output_mute(muted)
        {
            errs.push(format!("PipeWire output mute: {err}"));
        }
        if let Some(vol) = mic_vol
            && let Err(err) = backend.set_input_volume(vol)
        {
            errs.push(format!("PipeWire mic volume: {err}"));
        }
        if let Some(muted) = mic_mute
            && let Err(err) = backend.set_input_mute(muted)
        {
            errs.push(format!("PipeWire mic mute: {err}"));
        }
        let refreshed = backend.read_state().ok();
        (errs, refreshed)
    })
    .await;

    match res {
        Ok((errs, refreshed)) => {
            if let Some(mut audio) = refreshed {
                let mut guard = state.write().await;
                audio.active_eq_preset = guard.status.audio.active_eq_preset.clone();
                guard.status.audio = audio;
            }
            errs
        }
        Err(err) => vec![format!("PipeWire audio task error: {err}")],
    }
}

async fn apply_easyeffects_preset(
    preset: Option<&str>,
    state: &Arc<RwLock<DaemonState>>,
) -> Vec<String> {
    let owned = preset
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string);

    let Some(preset_name) = owned else {
        let mut guard = state.write().await;
        guard.status.audio.active_eq_preset = None;
        return Vec::new();
    };

    let name_for_task = preset_name.clone();
    let ee_res = tokio::task::spawn_blocking(move || {
        WpctlAudioBackend::new().apply_eq_preset(Some(&name_for_task))
    })
    .await;

    let mut warnings = Vec::new();
    let mut guard = state.write().await;
    match ee_res {
        Ok(Ok(applied)) => {
            guard.status.audio.active_eq_preset = applied;
            guard.status.audio.warning = None;
        }
        Ok(Err(LogiHubError::Unsupported(_))) => {
            let msg = format!(
                "EasyEffects is not installed; EQ preset '{preset_name}' saved to profile only"
            );
            guard.status.audio.active_eq_preset = Some(preset_name);
            guard.status.audio.easyeffects_available = false;
            guard.status.audio.warning = Some(msg.clone());
            warnings.push(msg);
        }
        Ok(Err(err)) => {
            let msg = format!("EasyEffects preset '{preset_name}' failed: {err}");
            guard.status.audio.warning = Some(msg.clone());
            warnings.push(msg);
        }
        Err(err) => warnings.push(format!("EasyEffects task error: {err}")),
    }
    warnings
}

async fn apply_profile_with<FG403, FG733, FAud, FEE>(
    g403_fut: FG403,
    g733_fut: FG733,
    audio_fut: FAud,
    ee_fut: FEE,
) -> Vec<String>
where
    FG403: std::future::Future<Output = Vec<String>>,
    FG733: std::future::Future<Output = Vec<String>>,
    FAud: std::future::Future<Output = Vec<String>>,
    FEE: std::future::Future<Output = Vec<String>>,
{
    let (mut warnings, g733_warnings, audio_warnings, ee_warnings) =
        tokio::join!(g403_fut, g733_fut, audio_fut, ee_fut);
    warnings.extend(g733_warnings);
    warnings.extend(audio_warnings);
    warnings.extend(ee_warnings);
    warnings
}

/// Applies `profile` across all native hardware backends in parallel, returning non-fatal warnings.
pub async fn apply_profile(profile: &Profile, state: &Arc<RwLock<DaemonState>>) -> Vec<String> {
    apply_profile_with(
        apply_g403_profile(profile, state),
        apply_g733_profile(profile, state),
        apply_audio_profile(&profile.headset, state),
        apply_easyeffects_preset(profile.easyeffects_preset.as_deref(), state),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use logihub_core::config::AppConfig;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_cfg(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!("logihub_profiles_{name}_{nanos}.toml"))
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
        use logihub_core::models::{RgbConfig, RgbEffect};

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

    #[tokio::test]
    async fn apply_profile_with_runs_branches_in_parallel() {
        use std::time::Duration;
        use tokio::sync::Barrier;
        use tokio::time::timeout;

        let barrier = Arc::new(Barrier::new(2));
        let b1 = Arc::clone(&barrier);
        let b2 = Arc::clone(&barrier);

        let g403_fut = async move {
            b1.wait().await;
            vec!["g403 warn".to_string()]
        };
        let g733_fut = async move {
            b2.wait().await;
            vec!["g733 warn".to_string()]
        };
        let ee_fut = async { vec!["ee warn".to_string()] };
        let audio_fut = async { vec!["audio warn".to_string()] };

        let warnings = timeout(
            Duration::from_millis(500),
            apply_profile_with(g403_fut, g733_fut, audio_fut, ee_fut),
        )
        .await
        .expect("parallel branches must not deadlock");

        assert_eq!(
            warnings,
            vec![
                "g403 warn".to_string(),
                "g733 warn".to_string(),
                "audio warn".to_string(),
                "ee warn".to_string(),
            ]
        );
    }

    #[tokio::test]
    async fn apply_easyeffects_preset_rejects_malicious_names_gracefully() {
        let cfg_path = temp_cfg("bad_eq");
        let state = Arc::new(RwLock::new(DaemonState::new(
            AppConfig::default(),
            cfg_path.clone(),
        )));

        let warnings = apply_easyeffects_preset(Some("--inject"), &state).await;
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("failed"));
        assert!(state.read().await.status.audio.active_eq_preset.is_none());

        let cleared = apply_easyeffects_preset(None, &state).await;
        assert!(cleared.is_empty());
        let _ = fs::remove_file(&cfg_path);
    }

    #[tokio::test]
    async fn apply_profile_preserves_and_applies_mouse_button_mappings_per_profile() {
        use logihub_core::models::ButtonMapping;

        let cfg_path = temp_cfg("mouse_buttons_profile");
        let mut cfg = AppConfig::default();
        if let Some(gaming) = cfg.profiles.get_mut("gaming") {
            gaming.mouse.buttons = vec![ButtonMapping {
                index: 4,
                action: "dpi_cycle_up".into(),
            }];
        }
        let gaming = cfg.profiles.get("gaming").unwrap().clone();
        let state = Arc::new(RwLock::new(DaemonState::new(cfg, cfg_path.clone())));

        let _warnings = apply_profile(&gaming, &state).await;

        let guard = state.read().await;
        assert_eq!(
            guard.status.g403.buttons,
            vec![ButtonMapping {
                index: 4,
                action: "dpi_cycle_up".into(),
            }]
        );
        let _ = fs::remove_file(&cfg_path);
    }
}
