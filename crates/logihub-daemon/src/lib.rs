//! Background hardware service for Logitech Hub Linux.

mod audio;
mod auto_profile;
mod battery;
mod calibration;
mod devices;
mod g403;
mod g733;
mod hid_actor;
mod hidpp20;
mod hotplug;
mod ipc;
mod notifications;
#[cfg(feature = "openrgb")]
mod openrgb;
mod profiles;
mod registry;
mod rgb;
mod sleep;
mod state;

use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use logihub_core::config::{AppConfig, default_config_path};
use logihub_core::error::LogiHubError;
use logihub_core::ipc::default_socket_path;
use logihub_core::models::{BatteryState, ChargingState, RgbConfig, RgbEffect};
use tokio::sync::{RwLock, mpsc, watch};
use tracing::{debug, error, info, warn};
use tracing_subscriber::EnvFilter;

use crate::audio::WpctlAudioBackend;
use crate::auto_profile::{
    AUTO_PROFILE_POLL_INTERVAL, ActiveAppContext, ActiveAppDetector, AutoProfileDecision,
    AutoProfileEngine, LinuxActiveAppDetector,
};
use crate::battery::{BatteryEngine, DeviceLifecycle};
use crate::calibration::{BatteryCalibrationStore, default_calibration_path};
use crate::g403::G403HybridBackend;
use crate::g733::{G733AsyncEvent, G733RawBattery};
use crate::hid_actor::{G403AsyncEvent, HidActorHandle};
use crate::hotplug::{
    HOTPLUG_DEBOUNCE, HotplugEvent, run_hotplug_debouncer, run_ratbag_monitor, spawn_udev_monitor,
};
use crate::ipc::run_ipc_server;
use crate::notifications::{NotificationTracker, send_desktop_notification, send_dpi_notification};
use crate::profiles::{
    apply_g733_profile, apply_g733_profile_opts, apply_profile, apply_synced_rgb,
};
use crate::registry::{is_usb_device_present, scan_connected_devices};
use crate::rgb::sanitize_synced_rgb;
use crate::sleep::{
    RESUME_STABILIZATION_DELAY, SleepEvent, SleepLifecycleActions, run_sleep_coordinator,
    run_sleep_monitor,
};
use crate::state::DaemonState;

/// Starts the Logitech Hub Linux background hardware daemon until `SIGINT`/`SIGTERM`.
#[tokio::main(flavor = "current_thread")]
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
        "starting logihub-daemon"
    );

    let (hid_actor, g733_events_rx, g403_events_rx) = HidActorHandle::spawn_with_all_events();
    let state = Arc::new(RwLock::new(DaemonState::new(config, config_path)));
    {
        let mut guard = state.write().await;
        guard.hid_actor = Some(hid_actor.clone());
        guard.status.devices = scan_connected_devices(&guard.status.g733, &guard.status.g403);
    }
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (usb_tx, usb_rx) = mpsc::channel(16);
    let (mouse_tx, mouse_rx) = mpsc::channel(16);
    let (raw_hotplug_tx, raw_hotplug_rx) = mpsc::channel::<HotplugEvent>(32);
    let (hotplug_tx, mut hotplug_rx) = mpsc::channel::<HotplugEvent>(32);
    let (sleep_tx, sleep_rx) = mpsc::channel::<SleepEvent>(16);

    state.write().await.g733_wake_tx = Some(usb_tx.clone());

    spawn_udev_monitor(raw_hotplug_tx.clone(), shutdown_rx.clone());
    let ratbag_mon_task = tokio::spawn(run_ratbag_monitor(raw_hotplug_tx, shutdown_rx.clone()));
    let debouncer_task = tokio::spawn(run_hotplug_debouncer(
        raw_hotplug_rx,
        hotplug_tx,
        HOTPLUG_DEBOUNCE,
        shutdown_rx.clone(),
    ));
    let router_actor = hid_actor.clone();
    let router_usb_tx = usb_tx.clone();
    let router_mouse_tx = mouse_tx.clone();
    let router_task = tokio::spawn(async move {
        while let Some(ev) = hotplug_rx.recv().await {
            match ev {
                HotplugEvent::UsbChanged => {
                    router_actor.invalidate_all().await;
                    let _ = router_usb_tx.try_send(());
                    let _ = router_mouse_tx.try_send(());
                }
                HotplugEvent::MouseChanged => {
                    let _ = router_mouse_tx.try_send(());
                }
            }
        }
    });

    let sleep_mon_task = tokio::spawn(run_sleep_monitor(sleep_tx, shutdown_rx.clone()));
    let sleep_actions = DaemonSleepActions {
        state: Arc::clone(&state),
        hid_actor: hid_actor.clone(),
        usb_tx,
        mouse_tx,
    };
    let sleep_coord_task = tokio::spawn(run_sleep_coordinator(
        sleep_rx,
        sleep_actions,
        RESUME_STABILIZATION_DELAY,
        shutdown_rx.clone(),
    ));

    let ipc_task = tokio::spawn(run_ipc_server(
        socket_path,
        Arc::clone(&state),
        shutdown_rx.clone(),
    ));
    let g733_task = tokio::spawn(run_g733_poll_loop(
        Arc::clone(&state),
        hid_actor.clone(),
        poll_interval,
        usb_rx,
        g733_events_rx,
        shutdown_rx.clone(),
    ));
    let g403_task = tokio::spawn(run_g403_poll_loop(
        Arc::clone(&state),
        poll_interval,
        mouse_rx,
        g403_events_rx,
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

    let _ = sleep_mon_task.await;
    let _ = sleep_coord_task.await;
    let _ = ratbag_mon_task.await;
    let _ = debouncer_task.await;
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
    hid_actor.shutdown().await;
    info!("logihub-daemon stopped cleanly");
}

struct DaemonSleepActions {
    state: Arc<RwLock<DaemonState>>,
    hid_actor: HidActorHandle,
    usb_tx: mpsc::Sender<()>,
    mouse_tx: mpsc::Sender<()>,
}

impl SleepLifecycleActions for DaemonSleepActions {
    fn enter_sleep(&self) -> impl Future<Output = ()> + Send {
        let state = Arc::clone(&self.state);
        let hid_actor = self.hid_actor.clone();
        async move {
            state.read().await.set_suspended(true);
            hid_actor.set_suspended(true).await;
        }
    }

    fn resume_from_sleep(&self) -> impl Future<Output = ()> + Send {
        let state = Arc::clone(&self.state);
        let hid_actor = self.hid_actor.clone();
        let usb_tx = self.usb_tx.clone();
        let mouse_tx = self.mouse_tx.clone();
        async move {
            hid_actor.set_suspended(false).await;
            state.read().await.set_suspended(false);

            let active_profile = {
                let guard = state.read().await;
                guard
                    .config
                    .profiles
                    .get(&guard.config.active_profile)
                    .cloned()
            };
            if let Some(prof) = active_profile {
                info!(profile = %prof.name, "reapplying active profile after resume");
                let _ = apply_profile(&prof, &state).await;
            }
            {
                let mut guard = state.write().await;
                guard.status.devices =
                    scan_connected_devices(&guard.status.g733, &guard.status.g403);
                guard.publish_status();
            }
            let _ = usb_tx.try_send(());
            let _ = mouse_tx.try_send(());
        }
    }
}

struct G733LoopContext<'a> {
    state: &'a Arc<RwLock<DaemonState>>,
    hid_actor: &'a HidActorHandle,
    engine: &'a mut BatteryEngine,
    cal_path: &'a std::path::Path,
    cal_store: &'a mut BatteryCalibrationStore,
    lifecycle: &'a mut DeviceLifecycle,
    notifier: &'a mut NotificationTracker,
    was_connected: &'a mut bool,
    wired_charging_active: &'a mut bool,
}

async fn handle_g733_online_reading(
    ctx: &mut G733LoopContext<'_>,
    mut raw: G733RawBattery,
    sidetone: Option<u8>,
    timeout_min: Option<u8>,
    usb_0ab6_present: bool,
) {
    let leds_enabled = ctx.state.read().await.status.g733.rgb.enabled;
    *ctx.wired_charging_active = false;
    if usb_0ab6_present {
        normalize_wired_charging_state(&mut raw);
    }

    let now = Instant::now();
    let cal_key = if leds_enabled {
        "g733_leds_on"
    } else {
        "g733_leds_off"
    };
    let calibrated_total = ctx.cal_store.calibrated_total_minutes(cal_key);
    let (is_connected, battery) =
        ctx.engine
            .record_reading_with_calibration(raw, now, leds_enabled, calibrated_total);
    if is_connected {
        let mut cal_dirty = false;
        if let Some(obs_rate) = ctx.engine.observed_minutes_per_percent(now) {
            ctx.cal_store.record_sample(cal_key, obs_rate);
            cal_dirty = true;
        }
        if let Some(pct) = battery.percentage
            && ctx.cal_store.record_stable_battery(pct, unix_epoch_secs())
        {
            cal_dirty = true;
        }
        if cal_dirty {
            ctx.cal_store.save_to_path(ctx.cal_path);
        }
    }
    let should_sync = if is_connected {
        ctx.lifecycle.on_activity(now)
    } else {
        ctx.lifecycle.on_disconnect();
        false
    };

    let (reactive_cfg, active_profile_to_sync) = {
        let mut guard = ctx.state.write().await;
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
            guard.status.devices = scan_connected_devices(&guard.status.g733, &guard.status.g403);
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

    if let Some(rgb_cfg) = reactive_cfg
        && let Err(err) = ctx
            .hid_actor
            .set_g733_rgb(rgb_cfg, Some(battery.clone()))
            .await
    {
        debug!(error = %err, "battery-reactive G733 LED update skipped");
    }

    if let Some(prof) = active_profile_to_sync {
        if prof.sync_lightsync_devices {
            info!(profile = %prof.name, "G733 synced; re-aligning cross-device LIGHTSYNC phase");
            let _ = apply_g733_profile_opts(&prof, ctx.state, false).await;
            let synced_rgb = sanitize_synced_rgb(prof.headset.rgb.clone(), Some(&prof.mouse.rgb));
            if let Err(err) = apply_synced_rgb(ctx.state, synced_rgb, true).await
                && !matches!(err, LogiHubError::DeviceNotFound(_))
            {
                debug!(error = %err, "G733 cross-device LIGHTSYNC resync skipped");
            }
        } else {
            info!(profile = %prof.name, "G733 synced; reapplying G733 profile settings only");
            let _ = apply_g733_profile(&prof, ctx.state).await;
        }
        ctx.lifecycle.mark_synced();
        ctx.state.read().await.publish_status();
    }

    if is_connected {
        let notif_settings = ctx.state.read().await.config.notifications.clone();
        for alert in ctx.notifier.evaluate(&battery, &notif_settings) {
            if let Err(err) = send_desktop_notification(&alert).await {
                warn!(error = %err, "failed to send desktop battery notification");
            }
        }
    }
    if is_connected && !*ctx.was_connected {
        info!("Logitech G733 connected");
        *ctx.was_connected = true;
    } else if !is_connected && *ctx.was_connected {
        info!("Logitech G733 offline");
        *ctx.was_connected = false;
    }
}

async fn apply_g733_offline_state(ctx: &mut G733LoopContext<'_>, usb_0ab6_present: bool) {
    ctx.lifecycle.on_disconnect();
    let next_battery = if usb_0ab6_present {
        let wired_raw = ctx.hid_actor.poll_g733_wired().await;
        if let Some(mut wraw) = wired_raw {
            normalize_wired_charging_state(&mut wraw);
            let now = Instant::now();
            let (_, bat) = ctx.engine.record_reading_with_calibration(
                wraw,
                now,
                false,
                ctx.cal_store.calibrated_total_minutes("g733_leds_off"),
            );
            if let Some(pct) = bat.percentage
                && ctx.cal_store.record_stable_battery(pct, unix_epoch_secs())
            {
                ctx.cal_store.save_to_path(ctx.cal_path);
            }
            *ctx.wired_charging_active = true;
            bat
        } else {
            ctx.engine.on_disconnect();
            *ctx.wired_charging_active = true;
            ctx.engine.fallback_charging_state()
        }
    } else {
        *ctx.wired_charging_active = false;
        ctx.notifier.on_disconnect();
        ctx.engine.on_disconnect()
    };

    let mut guard = ctx.state.write().await;
    let prev = guard.status.g733.clone();
    guard.status.g733.connected = false;
    guard.status.g733.usb_charging_connected = usb_0ab6_present;
    guard.status.g733.battery = next_battery.clone();
    guard.status.g733.sidetone = None;
    guard.status.g733.inactive_timeout_min = None;
    let new_devices = scan_connected_devices(&guard.status.g733, &guard.status.g403);
    if guard.status.g733 != prev || guard.status.devices != new_devices {
        guard.status.devices = new_devices;
        guard.publish_status();
    }
    drop(guard);

    if usb_0ab6_present {
        let notif_settings = ctx.state.read().await.config.notifications.clone();
        for alert in ctx.notifier.evaluate(&next_battery, &notif_settings) {
            if let Err(nerr) = send_desktop_notification(&alert).await {
                warn!(error = %nerr, "failed to send wired charging notification");
            }
        }
    }
    if *ctx.was_connected {
        info!("Logitech G733 wireless link offline/standby");
        *ctx.was_connected = false;
    }
}

async fn run_g733_poll_loop(
    state: Arc<RwLock<DaemonState>>,
    hid_actor: HidActorHandle,
    poll_interval: Duration,
    mut hotplug_rx: mpsc::Receiver<()>,
    mut async_events_rx: mpsc::Receiver<G733AsyncEvent>,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut engine = BatteryEngine::new();
    let cal_path = default_calibration_path();
    let mut cal_store = BatteryCalibrationStore::load_from_path(&cal_path);
    let mut lifecycle = DeviceLifecycle::default();
    let mut notifier = NotificationTracker::new();
    let mut was_connected = false;
    let mut wired_charging_active = false;
    let mut first_tick = true;

    loop {
        if !first_tick {
            let probe_delay = {
                let guard = state.read().await;
                compute_g733_poll_delay(
                    poll_interval,
                    engine.pending_failures(),
                    lifecycle,
                    &guard.status.g733.battery,
                    is_usb_device_present("046d", "0ab6"),
                    is_usb_device_present("046d", "0ab5"),
                    guard.has_gui_subscribers(),
                )
            };
            tokio::select! {
                _ = tokio::time::sleep(probe_delay) => {}
                Some(()) = hotplug_rx.recv() => {
                    debug!("G733 loop woken immediately by udev USB hotplug");
                }
                Some(ev) = async_events_rx.recv() => {
                    if !state.read().await.is_suspended() {
                        let usb_0ab6_present = is_usb_device_present("046d", "0ab6");
                        let mut ctx = G733LoopContext {
                            state: &state,
                            hid_actor: &hid_actor,
                            engine: &mut engine,
                            cal_path: &cal_path,
                            cal_store: &mut cal_store,
                            lifecycle: &mut lifecycle,
                            notifier: &mut notifier,
                            was_connected: &mut was_connected,
                            wired_charging_active: &mut wired_charging_active,
                        };
                        match ev {
                            G733AsyncEvent::Battery(raw) => {
                                debug!("G733 spontaneous HID++ battery report received");
                                handle_g733_online_reading(&mut ctx, raw, None, None, usb_0ab6_present).await;
                                continue;
                            }
                            G733AsyncEvent::LinkChanged { connected: true } => {
                                debug!("G733 wireless link wakeup notification received");
                            }
                            G733AsyncEvent::LinkChanged { connected: false } => {
                                debug!("G733 wireless link standby/off notification received");
                                apply_g733_offline_state(&mut ctx, usb_0ab6_present).await;
                                continue;
                            }
                        }
                    }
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

        if state.read().await.is_suspended() {
            debug!("skipping G733 poll while system is suspended");
            continue;
        }

        match hid_actor.poll_g733().await {
            Ok(snapshot) => {
                let mut raw = snapshot.battery;
                let sidetone = snapshot.sidetone;
                let timeout_min = snapshot.inactive_timeout_min;
                let usb_0ab6_present = is_usb_device_present("046d", "0ab6");
                if usb_0ab6_present {
                    normalize_wired_charging_state(&mut raw);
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
                    if let Ok(mut second_raw) = hid_actor.poll_g733_battery().await {
                        if confirm_usb {
                            normalize_wired_charging_state(&mut second_raw);
                        }
                        raw = second_raw;
                    }
                }

                let mut ctx = G733LoopContext {
                    state: &state,
                    hid_actor: &hid_actor,
                    engine: &mut engine,
                    cal_path: &cal_path,
                    cal_store: &mut cal_store,
                    lifecycle: &mut lifecycle,
                    notifier: &mut notifier,
                    was_connected: &mut was_connected,
                    wired_charging_active: &mut wired_charging_active,
                };
                handle_g733_online_reading(&mut ctx, raw, sidetone, timeout_min, usb_0ab6_present)
                    .await;
            }
            Err(err) => {
                let mut usb_0ab6_present = is_usb_device_present("046d", "0ab6");
                let usb_0ab5_present = is_usb_device_present("046d", "0ab5");
                let (still_connected, _) = if !usb_0ab5_present
                    || !was_connected
                    || (usb_0ab6_present && wired_charging_active)
                {
                    (false, BatteryState::default())
                } else {
                    engine.record_probe_failure()
                };
                if !still_connected {
                    if !usb_0ab6_present {
                        let was_charging_recently = {
                            let guard = state.read().await;
                            guard.status.g733.usb_charging_connected
                                || matches!(
                                    guard.status.g733.battery.charging,
                                    ChargingState::Charging | ChargingState::Full
                                )
                        };
                        if was_charging_recently {
                            // G733 briefly re-enumerates 046d:0ab6 on power-off while plugged in.
                            tokio::time::sleep(Duration::from_millis(1200)).await;
                            usb_0ab6_present = is_usb_device_present("046d", "0ab6");
                        }
                    }
                    let mut ctx = G733LoopContext {
                        state: &state,
                        hid_actor: &hid_actor,
                        engine: &mut engine,
                        cal_path: &cal_path,
                        cal_store: &mut cal_store,
                        lifecycle: &mut lifecycle,
                        notifier: &mut notifier,
                        was_connected: &mut was_connected,
                        wired_charging_active: &mut wired_charging_active,
                    };
                    apply_g733_offline_state(&mut ctx, usb_0ab6_present).await;
                    if !matches!(err, LogiHubError::DeviceNotFound(_)) {
                        debug!(error = %err, "G733 poll failed");
                    }
                } else {
                    debug!(error = %err, "transient G733 probe failure; keeping online state");
                }
            }
        }
    }
}

async fn run_g403_poll_loop(
    state: Arc<RwLock<DaemonState>>,
    poll_interval: Duration,
    mut hotplug_rx: mpsc::Receiver<()>,
    mut g403_events_rx: mpsc::Receiver<G403AsyncEvent>,
    mut shutdown: watch::Receiver<bool>,
) {
    let hid_actor = state.read().await.hid_actor.clone();
    let backend = G403HybridBackend::new(hid_actor);
    let mut ticker = tokio::time::interval(poll_interval);
    let mut was_connected = false;

    loop {
        tokio::select! {
            _ = ticker.tick() => {}
            Some(()) = hotplug_rx.recv() => {
                debug!("G403 loop woken by ratbagd hotplug");
            }
            Some(G403AsyncEvent::DpiStageChanged(stage_idx)) = g403_events_rx.recv() => {
                if state.read().await.is_suspended() {
                    continue;
                }
                let mut latest_stage = stage_idx;
                while let Ok(G403AsyncEvent::DpiStageChanged(next)) = g403_events_rx.try_recv() {
                    latest_stage = next;
                }
                let resolved = {
                    let guard = state.read().await;
                    let stages = &guard.status.g403.dpi_stages;
                    stages
                        .get(usize::from(latest_stage))
                        .copied()
                        .map(|dpi| (dpi, usize::from(latest_stage) + 1, stages.len()))
                };
                let dpi_info = match resolved {
                    Some(info) => Some(info),
                    None => backend.read_state().await.ok().and_then(|st| {
                        let dpi = st.active_dpi?;
                        let pos = st.dpi_stages.iter().position(|&d| d == dpi).map(|i| i + 1);
                        let total = st.dpi_stages.len().max(1);
                        Some((dpi, pos.unwrap_or(usize::from(latest_stage) + 1), total))
                    }),
                };
                if let Some((dpi, stage_num, total_stages)) = dpi_info {
                    let notify_enabled = {
                        let mut guard = state.write().await;
                        guard.status.g403.active_dpi = Some(dpi);
                        let active_name = guard.config.active_profile.clone();
                        if let Some(profile) = guard.config.profiles.get_mut(&active_name) {
                            profile.mouse.active_dpi = dpi;
                        }
                        guard.publish_status();
                        guard.config.notifications.enabled
                    };
                    if notify_enabled {
                        tokio::spawn(async move {
                            if let Err(err) =
                                send_dpi_notification(dpi, Some((stage_num, total_stages))).await
                            {
                                debug!(error = %err, "failed to send hardware DPI notification");
                            }
                        });
                    }
                }
                continue;
            }
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
                continue;
            }
        }

        if state.read().await.is_suspended() {
            debug!("skipping G403 poll while system is suspended");
            continue;
        }

        match backend.read_state().await {
            Ok(mut g403_state) => {
                let mut dpi_changed_notify: Option<(u16, Option<(usize, usize)>)> = None;
                let reapply_rgb = {
                    let mut guard = state.write().await;
                    let prev_dpi = guard.status.g403.active_dpi;
                    let active_name = guard.config.active_profile.clone();
                    let sync_devices = guard
                        .config
                        .profiles
                        .get(&active_name)
                        .is_some_and(|p| p.sync_lightsync_devices);
                    let hw_rgb_present =
                        g403_state.rgb != logihub_core::models::RgbConfig::default();
                    let target_rgb = if !was_connected && hw_rgb_present {
                        if let Some(prof) = guard.config.profiles.get_mut(&active_name) {
                            prof.mouse.rgb = g403_state.rgb.clone();
                        }
                        g403_state.rgb.clone()
                    } else {
                        guard
                            .config
                            .profiles
                            .get(&active_name)
                            .map(|p| p.mouse.rgb.clone())
                            .unwrap_or_else(|| guard.status.g403.rgb.clone())
                    };
                    g403_state.rgb = target_rgb.clone();
                    if was_connected
                        && let Some(new_dpi) = g403_state.active_dpi
                        && prev_dpi.is_some()
                        && prev_dpi != Some(new_dpi)
                        && guard.config.notifications.enabled
                    {
                        let stage_info = g403_state
                            .dpi_stages
                            .iter()
                            .position(|&d| d == new_dpi)
                            .map(|i| (i + 1, g403_state.dpi_stages.len()));
                        dpi_changed_notify = Some((new_dpi, stage_info));
                    }
                    if guard.status.g403 != g403_state {
                        guard.status.g403 = g403_state;
                        guard.status.devices =
                            scan_connected_devices(&guard.status.g733, &guard.status.g403);
                        guard.publish_status();
                    }
                    if !was_connected {
                        Some((target_rgb, sync_devices))
                    } else {
                        None
                    }
                };
                if let Some((new_dpi, stage_info)) = dpi_changed_notify {
                    tokio::spawn(async move {
                        if let Err(err) = send_dpi_notification(new_dpi, stage_info).await {
                            debug!(error = %err, "failed to send polled DPI notification");
                        }
                    });
                }
                if let Some((rgb_cfg, sync_devices)) = reapply_rgb {
                    if sync_devices {
                        let synced = sanitize_synced_rgb(rgb_cfg, None);
                        if let Err(err) = apply_synced_rgb(&state, synced, true).await
                            && !matches!(err, LogiHubError::DeviceNotFound(_))
                        {
                            debug!(error = %err, "G403 reconnect cross-device LIGHTSYNC resync skipped");
                        }
                    } else if let Err(err) = backend.set_leds(&rgb_cfg).await {
                        debug!(error = %err, "G403 reconnect LED resync skipped");
                    }
                }
                if !was_connected {
                    info!("Logitech G403 HERO connected");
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
            Ok(Ok(mut audio)) => {
                let mut guard = state.write().await;
                let profile_eq = guard
                    .config
                    .profiles
                    .get(&guard.config.active_profile)
                    .and_then(|p| p.easyeffects_preset.clone());
                audio.active_eq_preset = profile_eq;
                if guard.status.audio.warning.is_some() && audio.warning.is_none() {
                    audio.warning = guard.status.audio.warning.clone();
                }
                if guard.status.audio != audio {
                    guard.status.audio = audio;
                    guard.publish_status();
                }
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
    let detector = LinuxActiveAppDetector::new();
    let mut engine = AutoProfileEngine::new();
    let mut ticker = tokio::time::interval(AUTO_PROFILE_POLL_INTERVAL);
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

        let (settings, current_profile, manual_epoch, suspended) = {
            let guard = state.read().await;
            (
                guard.config.auto_profile.clone(),
                guard.config.active_profile.clone(),
                guard.manual_profile_epoch(),
                guard.is_suspended(),
            )
        };

        if suspended {
            let _ = engine.evaluate_at(
                &settings,
                &ActiveAppContext::default(),
                &current_profile,
                manual_epoch,
                true,
                Instant::now(),
            );
            continue;
        }

        let has_active_rules = settings.enabled && settings.rules.iter().any(|r| r.enabled);
        let ctx = if has_active_rules {
            let detector_ref = detector.clone();
            tokio::task::spawn_blocking(move || detector_ref.detect())
                .await
                .unwrap_or_default()
        } else {
            ActiveAppContext::default()
        };

        let decision = engine.evaluate_at(
            &settings,
            &ctx,
            &current_profile,
            manual_epoch,
            false,
            Instant::now(),
        );

        let transition = match decision {
            AutoProfileDecision::SwitchTo { app, profile } => Some((Some(app), Some(profile))),
            AutoProfileDecision::RevertTo { profile } => Some((None, Some(profile))),
            AutoProfileDecision::ClearAutoAppOnly => Some((None, None)),
            AutoProfileDecision::Noop => None,
        };

        if let Some((auto_app, target_profile)) = transition {
            let mut should_publish = false;
            let profile_to_apply = {
                let mut guard = state.write().await;
                if guard.manual_profile_epoch() != manual_epoch {
                    // User performed a manual switch while detection/evaluation was in flight.
                    None
                } else {
                    match target_profile {
                        None => {
                            if guard.status.active_auto_app != auto_app {
                                guard.status.active_auto_app = auto_app;
                                should_publish = true;
                            }
                            None
                        }
                        Some(profile_name) => {
                            if guard.config.active_profile == profile_name {
                                // Hardware already reflects target profile: skip apply_profile (EEPROM no-op).
                                if guard.status.active_auto_app != auto_app {
                                    guard.status.active_auto_app = auto_app;
                                    should_publish = true;
                                }
                                None
                            } else if let Some(p) =
                                guard.config.profiles.get(&profile_name).cloned()
                            {
                                guard.config.active_profile = profile_name.clone();
                                guard.status.active_profile = profile_name;
                                guard.status.active_auto_app = auto_app;
                                guard.status.sync_lightsync_devices = p.sync_lightsync_devices;
                                should_publish = true;
                                Some(p)
                            } else {
                                None
                            }
                        }
                    }
                }
            };

            if let Some(prof) = profile_to_apply {
                info!(profile = %prof.name, "auto-switching profile for active application");
                let _ = apply_profile(&prof, &state).await;
                state.read().await.publish_status();
            } else if should_publish {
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

fn normalize_wired_charging_state(raw: &mut G733RawBattery) {
    if matches!(
        raw.charging,
        ChargingState::Discharging | ChargingState::Unknown
    ) {
        raw.charging = if raw.reported_pct == Some(100)
            || (raw.reported_pct.is_none() && raw.voltage_mv >= 4195)
        {
            ChargingState::Full
        } else {
            ChargingState::Charging
        };
    }
}

fn compute_g733_poll_delay(
    base_poll_interval: Duration,
    pending_failures: u8,
    lifecycle: DeviceLifecycle,
    battery: &BatteryState,
    usb_0ab6_present: bool,
    dongle_present: bool,
    gui_connected: bool,
) -> Duration {
    if pending_failures > 0 {
        return Duration::from_millis(600);
    }
    if matches!(
        lifecycle,
        DeviceLifecycle::Connecting { .. } | DeviceLifecycle::Syncing
    ) {
        return Duration::from_millis(2500);
    }
    let is_full = battery.charging == ChargingState::Full;
    let is_charging = (usb_0ab6_present || battery.charging == ChargingState::Charging) && !is_full;
    if is_charging {
        return Duration::from_secs(5);
    }
    if lifecycle == DeviceLifecycle::Online {
        if gui_connected {
            base_poll_interval.min(Duration::from_secs(10))
        } else if battery.percentage.is_some_and(|p| p <= 20) {
            Duration::from_secs(60)
        } else {
            base_poll_interval.clamp(Duration::from_secs(90), Duration::from_secs(120))
        }
    } else if usb_0ab6_present {
        Duration::from_secs(15)
    } else if dongle_present {
        if gui_connected {
            Duration::from_secs(3)
        } else {
            Duration::from_secs(30)
        }
    } else {
        Duration::from_secs(60)
    }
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

    #[test]
    fn normalize_wired_charging_state_promotes_only_true_full() {
        let mut mid_pct = G733RawBattery {
            voltage_mv: 4200,
            charging: ChargingState::Unknown,
            reported_pct: Some(85),
        };
        normalize_wired_charging_state(&mut mid_pct);
        assert_eq!(mid_pct.charging, ChargingState::Charging);

        let mut full_pct = G733RawBattery {
            voltage_mv: 4180,
            charging: ChargingState::Discharging,
            reported_pct: Some(100),
        };
        normalize_wired_charging_state(&mut full_pct);
        assert_eq!(full_pct.charging, ChargingState::Full);

        let mut full_mv = G733RawBattery {
            voltage_mv: 4200,
            charging: ChargingState::Discharging,
            reported_pct: None,
        };
        normalize_wired_charging_state(&mut full_mv);
        assert_eq!(full_mv.charging, ChargingState::Full);

        let mut mid_mv = G733RawBattery {
            voltage_mv: 4050,
            charging: ChargingState::Discharging,
            reported_pct: None,
        };
        normalize_wired_charging_state(&mut mid_mv);
        assert_eq!(mid_mv.charging, ChargingState::Charging);
    }

    #[test]
    fn compute_g733_poll_delay_adapts_to_state_and_gui() {
        let base = Duration::from_secs(45);
        let normal = BatteryState {
            percentage: Some(65),
            voltage_mv: Some(3890),
            charging: ChargingState::Discharging,
            estimated_minutes: Some(500),
            estimated_charge_minutes: None,
        };
        let low = BatteryState {
            percentage: Some(15),
            ..normal.clone()
        };
        let charging = BatteryState {
            charging: ChargingState::Charging,
            estimated_charge_minutes: Some(60),
            ..normal.clone()
        };
        let full = BatteryState {
            percentage: Some(100),
            charging: ChargingState::Full,
            ..normal.clone()
        };

        assert_eq!(
            compute_g733_poll_delay(
                base,
                1,
                DeviceLifecycle::Online,
                &normal,
                false,
                true,
                false
            ),
            Duration::from_millis(600)
        );
        assert_eq!(
            compute_g733_poll_delay(
                base,
                0,
                DeviceLifecycle::Connecting {
                    since: Instant::now()
                },
                &normal,
                false,
                true,
                false
            ),
            Duration::from_millis(2500)
        );
        assert_eq!(
            compute_g733_poll_delay(
                base,
                0,
                DeviceLifecycle::Online,
                &charging,
                false,
                true,
                false
            ),
            Duration::from_secs(5)
        );
        assert_eq!(
            compute_g733_poll_delay(
                base,
                0,
                DeviceLifecycle::Disconnected,
                &full,
                true,
                true,
                false
            ),
            Duration::from_secs(15)
        );
        assert_eq!(
            compute_g733_poll_delay(base, 0, DeviceLifecycle::Online, &normal, false, true, true),
            Duration::from_secs(10)
        );
        assert_eq!(
            compute_g733_poll_delay(base, 0, DeviceLifecycle::Online, &low, false, true, false),
            Duration::from_secs(60)
        );
        assert_eq!(
            compute_g733_poll_delay(
                base,
                0,
                DeviceLifecycle::Online,
                &normal,
                false,
                true,
                false
            ),
            Duration::from_secs(90)
        );
        assert_eq!(
            compute_g733_poll_delay(
                base,
                0,
                DeviceLifecycle::Disconnected,
                &normal,
                false,
                true,
                true
            ),
            Duration::from_secs(3)
        );
        assert_eq!(
            compute_g733_poll_delay(
                base,
                0,
                DeviceLifecycle::Disconnected,
                &normal,
                false,
                true,
                false
            ),
            Duration::from_secs(30)
        );
        assert_eq!(
            compute_g733_poll_delay(
                base,
                0,
                DeviceLifecycle::Disconnected,
                &normal,
                false,
                false,
                false
            ),
            Duration::from_secs(60)
        );
    }
}
