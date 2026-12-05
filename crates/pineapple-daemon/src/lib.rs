//! Background hardware service for Pineapple Hub.

mod app_watcher;
mod audio;
mod battery;
mod calibration;
mod devices;
mod g403;
mod g733;
mod hotplug;
mod ipc;
mod notifications;
#[cfg(feature = "openrgb")]
mod openrgb;
mod profiles;
mod registry;
mod rgb;
mod state;

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pineapple_core::config::{AppConfig, default_config_path};
use pineapple_core::error::PineappleError;
use pineapple_core::ipc::default_socket_path;
use pineapple_core::models::{ChargingState, RgbConfig, RgbEffect};
use tokio::sync::{RwLock, mpsc, watch};
use tracing::{debug, error, info, warn};
use tracing_subscriber::EnvFilter;

use crate::app_watcher::{AppAutoSwitcher, AutoSwitchAction, list_running_comms};
use crate::audio::WpctlAudioBackend;
use crate::battery::{BatteryEngine, DeviceLifecycle};
use crate::calibration::{BatteryCalibrationStore, default_calibration_path};
use crate::g403::RatbagG403Backend;
use crate::g733::{G733Backend, HidapiG733Backend};
use crate::hotplug::{HotplugEvent, run_ratbag_monitor, spawn_udev_monitor};
use crate::ipc::run_ipc_server;
use crate::notifications::{NotificationTracker, send_desktop_notification};
use crate::profiles::{apply_g733_profile, apply_profile};
use crate::registry::{is_usb_device_present, scan_connected_devices};
use crate::state::DaemonState;

/// Starts the Logitech Hub Linux background hardware daemon until `SIGINT`/`SIGTERM`.
#[tokio::main]
pub async fn run_daemon() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let config_path = default_config_path();
    let (config, warning) = AppConfig::load_from_path(&config_path);
    if let Some(msg) = warning {
        warn!("{msg}");
    }

    let poll_interval = Duration::from_secs(config.poll_interval_secs.max(1));
    let socket_path = default_socket_path();
    info!(
        active_profile = %config.active_profile,
        poll_interval_secs = poll_interval.as_secs(),
        socket = %socket_path.display(),
        "starting pineapple-daemon"
    );

    let state = Arc::new(RwLock::new(DaemonState::new(config, config_path)));
    {
        let mut guard = state.write().await;
        guard.status.devices = scan_connected_devices(&guard.status.g733, &guard.status.g403);
    }
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (usb_tx, usb_rx) = mpsc::channel(16);
    let (mouse_tx, mouse_rx) = mpsc::channel(16);
    let (hotplug_tx, mut hotplug_rx) = mpsc::channel::<HotplugEvent>(32);

    state.write().await.g733_wake_tx = Some(usb_tx.clone());

    spawn_udev_monitor(hotplug_tx.clone(), shutdown_rx.clone());
    let ratbag_mon_task = tokio::spawn(run_ratbag_monitor(hotplug_tx, shutdown_rx.clone()));
    let router_task = tokio::spawn(async move {
        while let Some(ev) = hotplug_rx.recv().await {
            match ev {
                HotplugEvent::UsbChanged => {
                    let _ = usb_tx.try_send(());
                }
                HotplugEvent::MouseChanged => {
                    let _ = mouse_tx.try_send(());
                }
            }
        }
    });

    let ipc_task = tokio::spawn(run_ipc_server(
        socket_path,
        Arc::clone(&state),
        shutdown_rx.clone(),
    ));
    let g733_task = tokio::spawn(run_g733_poll_loop(
        Arc::clone(&state),
        poll_interval,
        usb_rx,
        shutdown_rx.clone(),
    ));
    let g403_task = tokio::spawn(run_g403_poll_loop(
        Arc::clone(&state),
        poll_interval,
        mouse_rx,
        shutdown_rx.clone(),
    ));
    let audio_task = tokio::spawn(run_audio_poll_loop(
        Arc::clone(&state),
        poll_interval,
        shutdown_rx.clone(),
    ));
    let app_task = tokio::spawn(run_app_watcher_loop(Arc::clone(&state), shutdown_rx));

    wait_for_shutdown_signal().await;
    info!("shutdown signal received");
    let _ = shutdown_tx.send(true);

    match ipc_task.await {
        Ok(Ok(())) => info!("IPC server stopped cleanly"),
        Ok(Err(err)) => error!(error = %err, "IPC server exited with error"),
        Err(err) => error!(error = %err, "IPC task panicked"),
    }

    let _ = ratbag_mon_task.await;
    let _ = router_task.await;
    if let Err(err) = g733_task.await {
        error!(error = %err, "G733 polling task panicked");
    }
    if let Err(err) = g403_task.await {
        error!(error = %err, "G403 polling task panicked");
    }
    if let Err(err) = audio_task.await {
        error!(error = %err, "Audio polling task panicked");
    }
    if let Err(err) = app_task.await {
        error!(error = %err, "App watcher task panicked");
    }
    info!("logihub-daemon stopped cleanly");
}

async fn run_g733_poll_loop(
    state: Arc<RwLock<DaemonState>>,
    poll_interval: Duration,
    mut hotplug_rx: mpsc::Receiver<()>,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut backend = Some(HidapiG733Backend::new());
    let mut engine = BatteryEngine::new();
    let cal_path = default_calibration_path();
    let mut cal_store = BatteryCalibrationStore::load_from_path(&cal_path);
    if let Some(seed) = cal_store.recent_battery_seed(unix_epoch_secs(), 1800) {
        engine.seed_persisted_percentage(seed);
    }
    let mut lifecycle = DeviceLifecycle::default();
    let mut notifier = NotificationTracker::new();
    let mut was_connected = false;
    let mut first_tick = true;

    loop {
        if !first_tick {
            let probe_delay = if engine.pending_failures() > 0 {
                // Fast-verify burst: confirm power-off within ~1.2-1.6s instead of 45s.
                Duration::from_millis(600)
            } else if lifecycle != DeviceLifecycle::Online
                && (is_usb_device_present("046d", "0ab5") || is_usb_device_present("046d", "0ab6"))
            {
                Duration::from_millis(2500)
            } else {
                poll_interval
            };
            tokio::select! {
                _ = tokio::time::sleep(probe_delay) => {}
                Some(()) = hotplug_rx.recv() => {
                    debug!("G733 loop woken by udev hotplug");
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        break;
                    }
                    continue;
                }
            }
        }
        first_tick = false;

        let mut active_backend = match backend.take() {
            Some(b) => b,
            None => continue,
        };

        let leds_enabled = state.read().await.status.g733.rgb.enabled;
        let poll_res = tokio::task::spawn_blocking(move || {
            let res = active_backend.poll_battery();
            let sidetone = if res.is_ok() {
                active_backend.get_sidetone().ok()
            } else {
                None
            };
            let timeout_min = if res.is_ok() {
                active_backend.get_inactive_timeout().ok()
            } else {
                None
            };
            (active_backend, res, sidetone, timeout_min)
        })
        .await;

        match poll_res {
            Ok((mut returned_backend, Ok(mut raw), sidetone, timeout_min)) => {
                let usb_0ab6_present = is_usb_device_present("046d", "0ab6");
                if usb_0ab6_present
                    && matches!(
                        raw.charging,
                        ChargingState::Discharging | ChargingState::Unknown
                    )
                {
                    raw.charging = if raw.voltage_mv >= 4195 {
                        ChargingState::Full
                    } else {
                        ChargingState::Charging
                    };
                }

                // Confirm unexpected wireless Charging <-> Discharging flips once after 350ms
                // to filter single-frame HID++/USB enumeration glitches before notifying.
                let prev_charging_state = state.read().await.status.g733.battery.charging;
                let charging_flipped = prev_charging_state != ChargingState::Unknown
                    && raw.charging != ChargingState::Unknown
                    && matches!(
                        prev_charging_state,
                        ChargingState::Charging | ChargingState::Full
                    ) != matches!(raw.charging, ChargingState::Charging | ChargingState::Full);
                if charging_flipped {
                    tokio::time::sleep(Duration::from_millis(350)).await;
                    let confirm_usb = is_usb_device_present("046d", "0ab6");
                    let confirm_res = tokio::task::spawn_blocking(move || {
                        let res = returned_backend.poll_battery();
                        (returned_backend, res)
                    })
                    .await;
                    match confirm_res {
                        Ok((b, Ok(mut second_raw))) => {
                            returned_backend = b;
                            if confirm_usb
                                && matches!(
                                    second_raw.charging,
                                    ChargingState::Discharging | ChargingState::Unknown
                                )
                            {
                                second_raw.charging = if second_raw.voltage_mv >= 4195 {
                                    ChargingState::Full
                                } else {
                                    ChargingState::Charging
                                };
                            }
                            raw = second_raw;
                        }
                        Ok((b, Err(_))) => {
                            returned_backend = b;
                        }
                        Err(_) => {
                            returned_backend = HidapiG733Backend::new();
                        }
                    }
                }

                let now = Instant::now();
                let cal_key = if leds_enabled {
                    "g733_leds_on"
                } else {
                    "g733_leds_off"
                };
                let calibrated_total = cal_store.calibrated_total_minutes(cal_key);
                let (is_connected, battery) = engine.record_reading_with_calibration(
                    raw,
                    now,
                    leds_enabled,
                    calibrated_total,
                );
                if is_connected {
                    let mut cal_dirty = false;
                    if let Some(obs_rate) = engine.observed_minutes_per_percent(now) {
                        cal_store.record_sample(cal_key, obs_rate);
                        cal_dirty = true;
                    }
                    if let Some(pct) = battery.percentage
                        && cal_store.record_stable_battery(pct, unix_epoch_secs())
                    {
                        cal_dirty = true;
                    }
                    if cal_dirty {
                        cal_store.save_to_path(&cal_path);
                    }
                }
                let should_sync = if is_connected {
                    lifecycle.on_activity(now)
                } else {
                    lifecycle.on_disconnect();
                    false
                };

                let (reactive_cfg, active_profile_to_sync) = {
                    let mut guard = state.write().await;
                    let prev = guard.status.g733.clone();
                    guard.status.g733.connected = is_connected;
                    guard.status.g733.usb_charging_connected = usb_0ab6_present;
                    guard.status.g733.battery = battery.clone();
                    if is_connected {
                        if let Some(st) = sidetone {
                            guard.status.g733.sidetone = Some(st);
                        }
                        if let Some(tm) = timeout_min {
                            guard.status.g733.inactive_timeout_min = Some(tm);
                        }
                    } else {
                        guard.status.g733.sidetone = None;
                        guard.status.g733.inactive_timeout_min = None;
                    }
                    if guard.status.g733 != prev {
                        guard.status.devices =
                            scan_connected_devices(&guard.status.g733, &guard.status.g403);
                        guard.publish_status();
                    }
                    let active_profile_rgb = guard
                        .config
                        .profiles
                        .get(&guard.config.active_profile)
                        .map(|p| &p.headset.rgb);
                    let reactive = if should_apply_battery_reactive(
                        is_connected,
                        active_profile_rgb,
                        &guard.status.g733.rgb,
                        prev.battery != battery,
                    ) {
                        Some(guard.status.g733.rgb.clone())
                    } else {
                        None
                    };
                    let sync_prof = if should_sync {
                        guard
                            .config
                            .profiles
                            .get(&guard.config.active_profile)
                            .cloned()
                    } else {
                        None
                    };
                    (reactive, sync_prof)
                };

                if let Some(rgb_cfg) = reactive_cfg {
                    let bat_clone = battery.clone();
                    let led_res = tokio::task::spawn_blocking(move || {
                        let res = returned_backend.set_rgb(&rgb_cfg, Some(&bat_clone));
                        (returned_backend, res)
                    })
                    .await;
                    match led_res {
                        Ok((b, Ok(()))) => backend = Some(b),
                        Ok((b, Err(err))) => {
                            backend = Some(b);
                            debug!(error = %err, "battery-reactive G733 LED update skipped");
                        }
                        Err(_) => backend = Some(HidapiG733Backend::new()),
                    }
                } else {
                    backend = Some(returned_backend);
                }

                if let Some(prof) = active_profile_to_sync {
                    info!(profile = %prof.name, "G733 synced; reapplying G733 profile settings only");
                    let _ = apply_g733_profile(&prof, &state).await;
                    lifecycle.mark_synced();
                    state.read().await.publish_status();
                }

                if is_connected {
                    let notif_settings = state.read().await.config.notifications.clone();
                    for alert in notifier.evaluate(&battery, &notif_settings) {
                        if let Err(err) = send_desktop_notification(&alert).await {
                            warn!(error = %err, "failed to send desktop battery notification");
                        }
                    }
                }
                if is_connected && !was_connected {
                    info!("Logitech G733 connected");
                    was_connected = true;
                } else if !is_connected && was_connected {
                    info!("Logitech G733 offline");
                    was_connected = false;
                }
            }
            Ok((returned_backend, Err(err), _, _)) => {
                backend = Some(returned_backend);
                let (still_connected, cleared_battery) = engine.record_probe_failure();
                if !still_connected {
                    lifecycle.on_disconnect();
                    let usb_0ab6_present = is_usb_device_present("046d", "0ab6");
                    let next_battery =
                        if usb_0ab6_present {
                            let wired_raw =
                                tokio::task::spawn_blocking(crate::g733::poll_wired_g733_battery)
                                    .await
                                    .ok()
                                    .flatten();
                            if let Some(mut wraw) = wired_raw {
                                if matches!(
                                    wraw.charging,
                                    ChargingState::Discharging | ChargingState::Unknown
                                ) {
                                    wraw.charging = if wraw.voltage_mv >= 4195 {
                                        ChargingState::Full
                                    } else {
                                        ChargingState::Charging
                                    };
                                }
                                let now = Instant::now();
                                let (_, bat) = engine.record_reading_with_calibration(
                                    wraw,
                                    now,
                                    false,
                                    cal_store.calibrated_total_minutes("g733_leds_off"),
                                );
                                if let Some(pct) = bat.percentage
                                    && cal_store.record_stable_battery(pct, unix_epoch_secs())
                                {
                                    cal_store.save_to_path(&cal_path);
                                }
                                bat
                            } else {
                                let fallback_pct =
                                    state.read().await.status.g733.battery.percentage.or_else(
                                        || cal_store.recent_battery_seed(unix_epoch_secs(), 86_400),
                                    );
                                engine.fallback_charging_state(fallback_pct)
                            }
                        } else {
                            if let Some(seed) =
                                cal_store.recent_battery_seed(unix_epoch_secs(), 1800)
                            {
                                engine.seed_persisted_percentage(seed);
                            }
                            notifier.on_disconnect();
                            cleared_battery
                        };

                    let mut guard = state.write().await;
                    let prev = guard.status.g733.clone();
                    guard.status.g733.connected = false;
                    guard.status.g733.usb_charging_connected = usb_0ab6_present;
                    guard.status.g733.battery = next_battery.clone();
                    guard.status.g733.sidetone = None;
                    guard.status.g733.inactive_timeout_min = None;
                    let new_devices =
                        scan_connected_devices(&guard.status.g733, &guard.status.g403);
                    if guard.status.g733 != prev || guard.status.devices != new_devices {
                        guard.status.devices = new_devices;
                        guard.publish_status();
                    }
                    drop(guard);

                    if usb_0ab6_present {
                        let notif_settings = state.read().await.config.notifications.clone();
                        for alert in notifier.evaluate(&next_battery, &notif_settings) {
                            if let Err(nerr) = send_desktop_notification(&alert).await {
                                warn!(error = %nerr, "failed to send wired charging notification");
                            }
                        }
                    }
                    if was_connected {
                        info!(
                            "Logitech G733 wireless link offline after 3 consecutive failed probes"
                        );
                        was_connected = false;
                    } else if !matches!(err, PineappleError::DeviceNotFound(_)) {
                        debug!(error = %err, "G733 poll failed");
                    }
                } else {
                    debug!(error = %err, "transient G733 probe failure; keeping online state");
                }
            }
            Err(err) => {
                error!(error = %err, "G733 blocking poll task failed");
                backend = Some(HidapiG733Backend::new());
            }
        }
    }
}

async fn run_g403_poll_loop(
    state: Arc<RwLock<DaemonState>>,
    poll_interval: Duration,
    mut hotplug_rx: mpsc::Receiver<()>,
    mut shutdown: watch::Receiver<bool>,
) {
    let backend = RatbagG403Backend::new();
    let mut ticker = tokio::time::interval(poll_interval);
    let mut was_connected = false;

    loop {
        tokio::select! {
            _ = ticker.tick() => {}
            Some(()) = hotplug_rx.recv() => {
                debug!("G403 loop woken by ratbagd hotplug");
            }
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
                continue;
            }
        }

        match backend.read_state().await {
            Ok(mut g403_state) => {
                let reapply_rgb = {
                    let mut guard = state.write().await;
                    let target_rgb = guard
                        .config
                        .profiles
                        .get(&guard.config.active_profile)
                        .map(|p| p.mouse.rgb.clone())
                        .unwrap_or_else(|| guard.status.g403.rgb.clone());
                    g403_state.rgb = target_rgb.clone();
                    if guard.status.g403 != g403_state {
                        guard.status.g403 = g403_state;
                        guard.status.devices =
                            scan_connected_devices(&guard.status.g733, &guard.status.g403);
                        guard.publish_status();
                    }
                    if !was_connected {
                        Some(target_rgb)
                    } else {
                        None
                    }
                };
                if let Some(rgb_cfg) = reapply_rgb
                    && let Err(err) = backend.set_leds(&rgb_cfg).await
                {
                    debug!(error = %err, "G403 reconnect LED resync skipped");
                }
                if !was_connected {
                    info!("Logitech G403 HERO connected via ratbagd");
                    was_connected = true;
                }
            }
            Err(err) => {
                let mut guard = state.write().await;
                if guard.status.g403.connected {
                    guard.status.g403.connected = false;
                    guard.status.devices =
                        scan_connected_devices(&guard.status.g733, &guard.status.g403);
                    guard.publish_status();
                }
                if was_connected {
                    info!("Logitech G403 HERO disconnected");
                    was_connected = false;
                } else {
                    debug!(error = %err, "G403 poll failed");
                }
            }
        }
    }
}

async fn run_audio_poll_loop(
    state: Arc<RwLock<DaemonState>>,
    poll_interval: Duration,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut ticker = tokio::time::interval(poll_interval);
    loop {
        tokio::select! {
            _ = ticker.tick() => {}
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
                continue;
            }
        }

        match tokio::task::spawn_blocking(|| WpctlAudioBackend::new().read_state()).await {
            Ok(Ok(audio)) => {
                state.write().await.status.audio = audio;
            }
            Ok(Err(err)) => {
                debug!(error = %err, "wpctl audio poll failed");
            }
            Err(err) => {
                error!(error = %err, "audio polling task panicked");
            }
        }
    }
}

async fn run_app_watcher_loop(
    state: Arc<RwLock<DaemonState>>,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut switcher = AppAutoSwitcher::new();
    let mut ticker = tokio::time::interval(Duration::from_secs(3));
    loop {
        tokio::select! {
            _ = ticker.tick() => {}
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
                continue;
            }
        }

        let (rules, current_profile) = {
            let guard = state.read().await;
            (
                guard.config.app_rules.clone(),
                guard.config.active_profile.clone(),
            )
        };
        if rules.is_empty() {
            continue;
        }

        let comms = tokio::task::spawn_blocking(list_running_comms)
            .await
            .unwrap_or_default();
        let action = switcher.evaluate(&rules, &comms, &current_profile);

        let target = match action {
            AutoSwitchAction::SwitchTo { app, profile } => Some((Some(app), profile)),
            AutoSwitchAction::RevertTo { profile } => Some((None, profile)),
            AutoSwitchAction::None => None,
        };

        if let Some((auto_app, profile_name)) = target {
            let profile_opt = {
                let mut guard = state.write().await;
                if guard.config.active_profile == profile_name {
                    guard.status.active_auto_app = auto_app;
                    None
                } else if let Some(p) = guard.config.profiles.get(&profile_name).cloned() {
                    guard.config.active_profile = profile_name.clone();
                    guard.status.active_profile = profile_name;
                    guard.status.active_auto_app = auto_app;
                    Some(p)
                } else {
                    None
                }
            };
            if let Some(prof) = profile_opt {
                info!(profile = %prof.name, "auto-switching profile for active app");
                let _ = apply_profile(&prof, &state).await;
                state.read().await.publish_status();
            }
        }
    }
}

async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut sigterm = match signal(SignalKind::terminate()) {
            Ok(s) => Some(s),
            Err(err) => {
                warn!(error = %err, "failed to install SIGTERM handler");
                None
            }
        };

        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                if let Some(ref mut s) = sigterm {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }

    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

fn unix_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn should_apply_battery_reactive(
    is_connected: bool,
    active_profile_rgb: Option<&RgbConfig>,
    status_rgb: &RgbConfig,
    battery_changed: bool,
) -> bool {
    is_connected
        && battery_changed
        && status_rgb.effect == RgbEffect::BatteryReactive
        && active_profile_rgb.is_none_or(|r| r.effect == RgbEffect::BatteryReactive)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_reactive_guard_blocks_manual_effects() {
        let reactive = RgbConfig {
            enabled: true,
            effect: RgbEffect::BatteryReactive,
            color_hex: "#00FF00".into(),
            speed: 5,
            battery_reactive: true,
            ..RgbConfig::default()
        };
        assert!(should_apply_battery_reactive(
            true,
            Some(&reactive),
            &reactive,
            true
        ));
        assert!(!should_apply_battery_reactive(
            true,
            Some(&reactive),
            &reactive,
            false
        ));

        for effect in [
            RgbEffect::Fixed,
            RgbEffect::Breathing,
            RgbEffect::Cycle,
            RgbEffect::Off,
        ] {
            let manual_with_stale_flag = RgbConfig {
                enabled: effect != RgbEffect::Off,
                effect,
                color_hex: "#00B8FC".into(),
                speed: 5,
                battery_reactive: true,
                ..RgbConfig::default()
            };
            assert!(!should_apply_battery_reactive(
                true,
                Some(&manual_with_stale_flag),
                &manual_with_stale_flag,
                true
            ));
            assert!(!should_apply_battery_reactive(
                true,
                Some(&manual_with_stale_flag),
                &reactive,
                true
            ));
        }
    }
}
