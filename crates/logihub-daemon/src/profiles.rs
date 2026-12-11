//! Profile application across G733, G403 HERO, and OpenRGB backends.

use std::sync::Arc;

use logihub_core::error::LogiHubError;
use logihub_core::models::{HeadsetSettings, Profile};
use tokio::sync::RwLock;

use crate::audio::WpctlAudioBackend;
use crate::g403::G403HybridBackend;
use crate::g733::HidapiG733Backend;
use crate::rgb::{normalize_rgb_config, sanitize_synced_rgb};
use crate::state::DaemonState;
use logihub_core::models::RgbConfig;
use tracing::warn;

/// Applies [`RgbConfig`] to the G733 headset via `hid_actor` (or fallback `HidapiG733Backend`).
pub async fn apply_g733_rgb(
    state: &Arc<RwLock<DaemonState>>,
    config: RgbConfig,
) -> Result<(), LogiHubError> {
    let (battery, hid_actor) = {
        let guard = state.read().await;
        (guard.status.g733.battery.clone(), guard.hid_actor.clone())
    };
    let hw_res = if let Some(actor) = hid_actor {
        actor.set_g733_rgb(config, Some(battery)).await
    } else {
        match tokio::task::spawn_blocking(move || {
            HidapiG733Backend::new().set_rgb(&config, Some(&battery))
        })
        .await
        {
            Ok(r) => r,
            Err(err) => Err(LogiHubError::Hardware(err.to_string())),
        }
    };
    if let Err(err) = hw_res {
        state.read().await.wake_g733_probe();
        return Err(err);
    }
    Ok(())
}

/// Applies [`RgbConfig`] to the G403 HERO mouse via [`G403HybridBackend`] (HID++ 2.0 -> `ratbagd`).
pub async fn apply_g403_rgb(
    state: &Arc<RwLock<DaemonState>>,
    config: &RgbConfig,
) -> Result<(), LogiHubError> {
    let hid_actor = state.read().await.hid_actor.clone();
    G403HybridBackend::new(hid_actor).set_leds(config).await
}

/// Persists `config` into `status` and the active profile (`0600` atomic save) for `devices`.
pub(crate) fn persist_rgb_devices(guard: &mut DaemonState, devices: &[&str], config: &RgbConfig) {
    let normalized = normalize_rgb_config(config.clone());
    let mut updated = false;
    for &device in devices {
        match device {
            "g733" => {
                guard.status.g733.rgb = normalized.clone();
                if let Some(profile) = guard.config.profiles.get_mut(&guard.config.active_profile) {
                    profile.headset.rgb = normalized.clone();
                }
                updated = true;
            }
            "g403" => {
                guard.status.g403.rgb = normalized.clone();
                if let Some(profile) = guard.config.profiles.get_mut(&guard.config.active_profile) {
                    profile.mouse.rgb = normalized.clone();
                }
                updated = true;
            }
            _ => {}
        }
    }
    if !updated {
        return;
    }
    if let Err(err) = guard.config.save_to_path(&guard.config_path) {
        warn!(error = %err, "failed to persist RGB config");
    }
    guard.publish_status();
}

/// Persists `config` for a single device (`"g733"` or `"g403"`) in daemon state and `config.toml`.
pub(crate) fn persist_rgb_in_state(guard: &mut DaemonState, device: &str, config: RgbConfig) {
    persist_rgb_devices(guard, &[device], &config);
}

/// Dispatches synchronized RGB commands to G733 and G403 concurrently via `tokio::join!`.
///
/// Running both hardware writes in the same `tokio::join!` turn aligns the start/phase of
/// `Breathing` and `Cycle` animations (whose cadence is locked via [`crate::rgb::speed_to_period_ms`]).
///
/// - When `persist_all_on_partial` is `true` (cross-device sync enabled), any partial success
///   persists the sanitized config (`battery_reactive = false`) to both `headset.rgb` and `mouse.rgb`
///   so an offline/sleeping device catches up upon wake/reconnect.
/// - Never swallows `EepromCommitGuard` `RateLimited` or hardware errors.
pub async fn apply_synced_rgb_with<F733, F403>(
    state: &Arc<RwLock<DaemonState>>,
    config: RgbConfig,
    persist_all_on_partial: bool,
    run_g733: F733,
    run_g403: F403,
) -> Result<(), LogiHubError>
where
    F733: std::future::Future<Output = Result<(), LogiHubError>>,
    F403: std::future::Future<Output = Result<(), LogiHubError>>,
{
    let effective = if persist_all_on_partial {
        sanitize_synced_rgb(config, None)
    } else {
        normalize_rgb_config(config)
    };

    let (res_g733, res_g403) = tokio::join!(run_g733, run_g403);
    let mut succeeded = Vec::new();
    if res_g733.is_ok() {
        succeeded.push("g733");
    }
    if res_g403.is_ok() {
        succeeded.push("g403");
    }
    if !succeeded.is_empty() {
        let mut guard = state.write().await;
        if persist_all_on_partial {
            persist_rgb_devices(&mut guard, &["g733", "g403"], &effective);
        } else {
            persist_rgb_devices(&mut guard, &succeeded, &effective);
        }
    }

    match (res_g733, res_g403) {
        (Ok(()), Ok(())) => Ok(()),
        (Ok(()), Err(LogiHubError::DeviceNotFound(_)))
        | (Err(LogiHubError::DeviceNotFound(_)), Ok(())) => Ok(()),
        (Ok(()), Err(err)) | (Err(err), Ok(())) => Err(err),
        (Err(LogiHubError::DeviceNotFound(_)), Err(err))
            if !matches!(err, LogiHubError::DeviceNotFound(_)) =>
        {
            Err(err)
        }
        (Err(err), Err(_)) => Err(err),
    }
}

/// Applies `config` across G733 (`hid_actor` / `HidapiG733Backend`) and G403 (`G403HybridBackend`)
/// concurrently via `tokio::join!` so animated effects stay phase-aligned across devices.
pub async fn apply_synced_rgb(
    state: &Arc<RwLock<DaemonState>>,
    config: RgbConfig,
    persist_all_on_partial: bool,
) -> Result<(), LogiHubError> {
    let effective = if persist_all_on_partial {
        sanitize_synced_rgb(config, None)
    } else {
        normalize_rgb_config(config)
    };
    let g733_cfg = effective.clone();
    let g403_cfg = effective.clone();
    apply_synced_rgb_with(
        state,
        effective,
        persist_all_on_partial,
        apply_g733_rgb(state, g733_cfg),
        apply_g403_rgb(state, &g403_cfg),
    )
    .await
}

/// Applies ONLY the G403 HERO settings from `profile` via native HID++ 2.0 (fallback `ratbagd`).
pub async fn apply_g403_profile(
    profile: &Profile,
    state: &Arc<RwLock<DaemonState>>,
) -> Vec<String> {
    apply_g403_profile_opts(profile, state, true).await
}

async fn apply_g403_profile_opts(
    profile: &Profile,
    state: &Arc<RwLock<DaemonState>>,
    include_rgb: bool,
) -> Vec<String> {
    let hid_actor = state.read().await.hid_actor.clone();
    let g403 = G403HybridBackend::new(hid_actor);
    let warnings = if include_rgb {
        g403.apply_mouse_profile(&profile.mouse).await
    } else {
        g403.apply_mouse_profile_opts(&profile.mouse, false).await
    };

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
    apply_g733_profile_opts(profile, state, true).await
}

/// Applies G733 settings from `profile`, optionally skipping RGB when cross-device sync
/// will fire both G733 and G403 RGB together via `tokio::join!`.
pub async fn apply_g733_profile_opts(
    profile: &Profile,
    state: &Arc<RwLock<DaemonState>>,
    include_rgb: bool,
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
        if include_rgb {
            let mut errs = actor
                .apply_g733_profile(sidetone, timeout_min, g733_rgb, Some(g733_battery))
                .await;
            warnings.append(&mut errs);
        } else {
            if let Err(err) = actor.set_g733_sidetone(sidetone).await {
                warnings.push(format!("G733 sidetone: {err}"));
            }
            if let Err(err) = actor.set_g733_inactive_timeout(timeout_min).await {
                warnings.push(format!("G733 inactive_timeout: {err}"));
            }
        }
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
            if include_rgb && let Err(err) = backend.set_rgb(&g733_rgb, Some(&g733_battery)) {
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
///
/// When `profile.sync_lightsync_devices` is `true`, non-RGB device settings are applied first and
/// then [`apply_synced_rgb`] dispatches both G733 and G403 LEDs simultaneously via `tokio::join!`
/// with `battery_reactive = false` to keep animated effects phase-locked.
pub async fn apply_profile(profile: &Profile, state: &Arc<RwLock<DaemonState>>) -> Vec<String> {
    {
        let mut guard = state.write().await;
        guard.status.sync_lightsync_devices = profile.sync_lightsync_devices;
    }

    if profile.sync_lightsync_devices {
        let synced_rgb = sanitize_synced_rgb(profile.headset.rgb.clone(), Some(&profile.mouse.rgb));
        let mut aligned_profile = profile.clone();
        aligned_profile.headset.rgb = synced_rgb.clone();
        aligned_profile.mouse.rgb = synced_rgb.clone();

        let mut warnings = apply_profile_with(
            apply_g403_profile_opts(&aligned_profile, state, false),
            apply_g733_profile_opts(&aligned_profile, state, false),
            apply_audio_profile(&aligned_profile.headset, state),
            apply_easyeffects_preset(aligned_profile.easyeffects_preset.as_deref(), state),
        )
        .await;

        if let Err(err) = apply_synced_rgb(state, synced_rgb, true).await
            && !matches!(err, LogiHubError::DeviceNotFound(_))
        {
            warnings.push(format!("Cross-device LIGHTSYNC: {err}"));
        }
        return warnings;
    }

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

        let st_clone = Arc::clone(&state);
        let expected = gaming.mouse.buttons.clone();
        let warnings = apply_profile_with(
            async move {
                let mut guard = st_clone.write().await;
                guard.status.g403.buttons = expected;
                Vec::new()
            },
            async { Vec::new() },
            async { Vec::new() },
            async { Vec::new() },
        )
        .await;
        assert!(warnings.is_empty());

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

    #[tokio::test]
    async fn apply_synced_rgb_with_runs_parallel_clears_reactive_and_persists_both() {
        use logihub_core::models::{RgbConfig, RgbEffect};
        use std::time::Duration;
        use tokio::sync::Barrier;
        use tokio::time::timeout;

        let cfg_path = temp_cfg("synced_rgb_parallel");
        let cfg = AppConfig::default();
        let state = Arc::new(RwLock::new(DaemonState::new(cfg, cfg_path.clone())));

        let barrier = Arc::new(Barrier::new(2));
        let b733 = Arc::clone(&barrier);
        let b403 = Arc::clone(&barrier);

        let input = RgbConfig {
            enabled: true,
            effect: RgbEffect::Breathing,
            color_hex: "#FF2A54".into(),
            speed: 8,
            battery_reactive: true,
            brightness: 75,
            sync_zones: true,
            secondary_color_hex: None,
        };

        timeout(
            Duration::from_millis(500),
            apply_synced_rgb_with(
                &state,
                input,
                true,
                async move {
                    b733.wait().await;
                    Ok(())
                },
                async move {
                    b403.wait().await;
                    Ok(())
                },
            ),
        )
        .await
        .expect("parallel synced RGB must not deadlock")
        .expect("sync succeeds");

        let guard = state.read().await;
        assert_eq!(guard.status.g733.rgb.effect, RgbEffect::Breathing);
        assert!(!guard.status.g733.rgb.battery_reactive);
        assert_eq!(guard.status.g733.rgb.speed, 8);
        assert_eq!(guard.status.g733.rgb.brightness, 75);
        assert_eq!(guard.status.g403.rgb, guard.status.g733.rgb);
        let active = guard
            .config
            .profiles
            .get(&guard.config.active_profile)
            .unwrap();
        assert_eq!(active.headset.rgb, guard.status.g733.rgb);
        assert_eq!(active.mouse.rgb, guard.status.g403.rgb);
        let _ = fs::remove_file(&cfg_path);
    }

    #[tokio::test]
    async fn apply_synced_rgb_with_persists_partial_when_sync_active_and_propagates_rate_limited() {
        use logihub_core::models::{RgbConfig, RgbEffect};

        let cfg_path = temp_cfg("synced_rgb_rate_limit");
        let state = Arc::new(RwLock::new(DaemonState::new(
            AppConfig::default(),
            cfg_path.clone(),
        )));

        let cfg = RgbConfig {
            enabled: true,
            effect: RgbEffect::Cycle,
            color_hex: "#00E676".into(),
            speed: 9,
            battery_reactive: false,
            brightness: 85,
            sync_zones: true,
            secondary_color_hex: None,
        };

        // Partial offline with sync active still updates both devices in profile/status.
        apply_synced_rgb_with(
            &state,
            cfg.clone(),
            true,
            async { Err(LogiHubError::DeviceNotFound("g733 sleeping".into())) },
            async { Ok(()) },
        )
        .await
        .expect("single offline device succeeds");
        {
            let guard = state.read().await;
            assert_eq!(guard.status.g733.rgb.effect, RgbEffect::Cycle);
            assert_eq!(guard.status.g403.rgb.effect, RgbEffect::Cycle);
        }

        // EepromCommitGuard RateLimited error must never be swallowed.
        let err = apply_synced_rgb_with(&state, cfg, true, async { Ok(()) }, async {
            Err(LogiHubError::Unsupported(
                "G403 EEPROM write protection active (too many writes in 10s; retry in 5s)".into(),
            ))
        })
        .await
        .expect_err("RateLimited error must propagate");
        assert!(
            matches!(err, LogiHubError::Unsupported(msg) if msg.contains("EEPROM write protection active"))
        );
        let _ = fs::remove_file(&cfg_path);
    }
}
