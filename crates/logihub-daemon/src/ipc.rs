//! Unix domain socket IPC server for `logihub-daemon`.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use logihub_core::config::AppConfig;
use logihub_core::error::LogiHubError;
use logihub_core::ipc::{IPC_PROTOCOL_VERSION, IpcCommand, IpcPayload, IpcRequest, IpcResponse};
use logihub_core::models::{
    ButtonMapping, RgbEffect, validate_button_action, validate_eq_preset_name,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{RwLock, watch};
use tokio::time::timeout;
use tracing::{debug, warn};

use crate::audio::WpctlAudioBackend;
use crate::g403::G403HybridBackend;
use crate::g733::HidapiG733Backend;
use crate::profiles::{
    apply_g403_rgb, apply_g733_rgb, apply_profile, apply_synced_rgb, persist_rgb_in_state,
};
use crate::rgb::{normalize_rgb_config, sanitize_synced_rgb};
use crate::state::DaemonState;

const IO_TIMEOUT: Duration = Duration::from_secs(5);

struct GuiSubscriberGuard(Arc<AtomicUsize>);

impl Drop for GuiSubscriberGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Runs the Unix domain socket IPC server until `shutdown` receives `true`.
pub async fn run_ipc_server(
    socket_path: PathBuf,
    state: Arc<RwLock<DaemonState>>,
    mut shutdown: watch::Receiver<bool>,
) -> Result<(), LogiHubError> {
    if let Some(parent) = socket_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    // Remove stale socket from an unclean previous exit before binding.
    if socket_path.exists() {
        fs::remove_file(&socket_path)?;
    }

    let listener = UnixListener::bind(&socket_path)?;
    fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600))?;

    loop {
        tokio::select! {
            accept_res = listener.accept() => {
                match accept_res {
                    Ok((stream, _addr)) => {
                        let state = Arc::clone(&state);
                        let shutdown_rx = shutdown.clone();
                        tokio::spawn(async move {
                            handle_connection(stream, state, shutdown_rx).await;
                        });
                    }
                    Err(err) => {
                        warn!(error = %err, "IPC accept error");
                    }
                }
            }
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
        }
    }

    if socket_path.exists()
        && let Err(err) = fs::remove_file(&socket_path)
    {
        warn!(error = %err, path = %socket_path.display(), "failed to remove socket on shutdown");
    }

    Ok(())
}

async fn handle_connection(
    stream: UnixStream,
    state: Arc<RwLock<DaemonState>>,
    mut shutdown: watch::Receiver<bool>,
) {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader);
    let mut line = String::new();

    match timeout(IO_TIMEOUT, lines.read_line(&mut line)).await {
        Ok(Ok(0)) => {
            debug!("IPC client disconnected before sending request");
            return;
        }
        Ok(Ok(_)) => {}
        Ok(Err(err)) => {
            debug!(error = %err, "IPC read error");
            return;
        }
        Err(_) => {
            debug!("IPC read timed out");
            return;
        }
    }

    let request: IpcRequest = match serde_json::from_str(line.trim_end()) {
        Ok(req) => req,
        Err(err) => {
            let resp =
                IpcResponse::err("invalid_request", format!("malformed JSON request: {err}"));
            let _ = write_json_line(&mut writer, &resp).await;
            return;
        }
    };

    if request.version != IPC_PROTOCOL_VERSION {
        let resp = IpcResponse::err(
            "version_mismatch",
            format!(
                "unsupported protocol version {}, expected {IPC_PROTOCOL_VERSION}",
                request.version
            ),
        );
        let _ = write_json_line(&mut writer, &resp).await;
        return;
    }

    let is_gui_sub = matches!(request.command, IpcCommand::SubscribeGui);
    if matches!(
        request.command,
        IpcCommand::Subscribe | IpcCommand::SubscribeGui
    ) {
        let (initial, mut rx, _gui_guard) = {
            let guard = state.read().await;
            let gui_guard = if is_gui_sub {
                guard.active_gui_subscribers.fetch_add(1, Ordering::Relaxed);
                let g = GuiSubscriberGuard(Arc::clone(&guard.active_gui_subscribers));
                guard.wake_g733_probe();
                Some(g)
            } else {
                None
            };
            (guard.status.clone(), guard.events_tx.subscribe(), gui_guard)
        };
        if write_json_line(
            &mut writer,
            &IpcResponse::ok(IpcPayload::Status(Box::new(initial))),
        )
        .await
        .is_err()
        {
            return;
        }
        loop {
            tokio::select! {
                ev = rx.recv() => {
                    match ev {
                        Ok(status) => {
                            let resp = IpcResponse::ok(IpcPayload::Status(Box::new(status)));
                            if write_json_line(&mut writer, &resp).await.is_err() {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
                read_res = lines.read_line(&mut line) => {
                    match read_res {
                        Ok(0) | Err(_) => break,
                        Ok(_) => line.clear(),
                    }
                }
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        break;
                    }
                }
            }
        }
        return;
    }

    let response = dispatch_command(request.command, &state).await;
    let _ = write_json_line(&mut writer, &response).await;
}

async fn write_json_line(
    writer: &mut tokio::net::unix::OwnedWriteHalf,
    response: &IpcResponse,
) -> Result<(), ()> {
    let mut encoded = match serde_json::to_string(response) {
        Ok(json) => json,
        Err(err) => {
            warn!(error = %err, "failed to serialize IPC response");
            return Err(());
        }
    };
    encoded.push('\n');

    match timeout(IO_TIMEOUT, writer.write_all(encoded.as_bytes())).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) | Err(_) => Err(()),
    }
}

async fn dispatch_command(command: IpcCommand, state: &Arc<RwLock<DaemonState>>) -> IpcResponse {
    match command {
        IpcCommand::Ping => IpcResponse::ok(IpcPayload::Pong),
        IpcCommand::GetStatus => {
            let guard = state.read().await;
            IpcResponse::ok(IpcPayload::Status(Box::new(guard.status.clone())))
        }
        IpcCommand::GetG733Battery => {
            let guard = state.read().await;
            IpcResponse::ok(IpcPayload::Battery(guard.status.g733.battery.clone()))
        }
        IpcCommand::SetG733Sidetone { level } => {
            let clamped = level.min(100);
            let hid_actor = state.read().await.hid_actor.clone();
            let hw_res = if let Some(actor) = hid_actor {
                actor.set_g733_sidetone(clamped).await
            } else {
                match tokio::task::spawn_blocking(move || {
                    HidapiG733Backend::new().set_sidetone(clamped)
                })
                .await
                {
                    Ok(r) => r,
                    Err(err) => Err(LogiHubError::Hardware(err.to_string())),
                }
            };
            match hw_res {
                Ok(()) => {
                    let mut guard = state.write().await;
                    guard.status.g733.sidetone = Some(clamped);
                    let active = guard.config.active_profile.clone();
                    if let Some(p) = guard.config.profiles.get_mut(&active) {
                        p.headset.sidetone = clamped;
                    }
                    if let Err(err) = guard.config.save_to_path(&guard.config_path) {
                        warn!(error = %err, "failed to persist G733 sidetone");
                    }
                    guard.publish_status();
                    IpcResponse::ok(IpcPayload::Ack)
                }
                Err(err) => {
                    state.read().await.wake_g733_probe();
                    error_to_ipc(err)
                }
            }
        }
        IpcCommand::SetG733InactiveTimeout { minutes } => {
            let hid_actor = state.read().await.hid_actor.clone();
            let hw_res = if let Some(actor) = hid_actor {
                actor.set_g733_inactive_timeout(minutes).await
            } else {
                match tokio::task::spawn_blocking(move || {
                    HidapiG733Backend::new().set_inactive_timeout(minutes)
                })
                .await
                {
                    Ok(r) => r,
                    Err(err) => Err(LogiHubError::Hardware(err.to_string())),
                }
            };
            match hw_res {
                Ok(()) => {
                    let mut guard = state.write().await;
                    guard.status.g733.inactive_timeout_min = Some(minutes);
                    let active = guard.config.active_profile.clone();
                    if let Some(p) = guard.config.profiles.get_mut(&active) {
                        p.headset.inactive_timeout_min = minutes;
                    }
                    if let Err(err) = guard.config.save_to_path(&guard.config_path) {
                        warn!(error = %err, "failed to persist G733 inactive timeout");
                    }
                    guard.publish_status();
                    IpcResponse::ok(IpcPayload::Ack)
                }
                Err(err) => {
                    state.read().await.wake_g733_probe();
                    error_to_ipc(err)
                }
            }
        }
        IpcCommand::ListProfiles => {
            let guard = state.read().await;
            let names = guard.config.profiles.keys().cloned().collect();
            IpcResponse::ok(IpcPayload::Profiles(names))
        }
        IpcCommand::LoadProfile { name } => {
            let profile = {
                let mut guard = state.write().await;
                let Some(profile) = guard.config.profiles.get(&name).cloned() else {
                    return IpcResponse::err(
                        "profile_not_found",
                        format!("profile '{name}' does not exist"),
                    );
                };
                guard.config.active_profile = name.clone();
                guard.status.active_profile = name;
                guard.status.active_auto_app = None;
                guard.status.sync_lightsync_devices = profile.sync_lightsync_devices;
                guard.mark_manual_profile_switch();
                if let Err(err) = guard.config.save_to_path(&guard.config_path) {
                    warn!(error = %err, "failed to persist active profile");
                }
                profile
            };

            let warnings = apply_profile(&profile, state).await;
            for w in warnings {
                warn!(warning = %w, "non-fatal backend warning while applying profile");
            }
            state.read().await.publish_status();
            IpcResponse::ok(IpcPayload::Ack)
        }
        IpcCommand::ExportProfile { name } => {
            let guard = state.read().await;
            let Some(profile) = guard.config.profiles.get(&name) else {
                return IpcResponse::err(
                    "profile_not_found",
                    format!("profile '{name}' does not exist"),
                );
            };
            match toml::to_string_pretty(profile) {
                Ok(text) => IpcResponse::ok(IpcPayload::ProfileToml(text)),
                Err(err) => IpcResponse::err("serialization_error", err.to_string()),
            }
        }
        IpcCommand::ImportProfile { toml_data } => {
            let profile: logihub_core::models::Profile = match toml::from_str(&toml_data) {
                Ok(p) => p,
                Err(err) => {
                    return IpcResponse::err(
                        "invalid_profile",
                        format!("invalid profile TOML: {err}"),
                    );
                }
            };
            let mut guard = state.write().await;
            guard.config.profiles.insert(profile.name.clone(), profile);
            if let Err(err) = guard.config.save_to_path(&guard.config_path) {
                warn!(error = %err, "failed to persist imported profile");
            }
            guard.publish_status();
            IpcResponse::ok(IpcPayload::Ack)
        }
        IpcCommand::ExportConfig => {
            let guard = state.read().await;
            match guard.config.to_pretty_toml() {
                Ok(text) => IpcResponse::ok(IpcPayload::ConfigToml(text)),
                Err(err) => IpcResponse::err("serialization_error", err.to_string()),
            }
        }
        IpcCommand::ImportConfig { toml_data } => {
            let imported = match AppConfig::from_validated_toml(&toml_data) {
                Ok(cfg) => cfg,
                Err(err) => return IpcResponse::err("invalid_config", err.to_string()),
            };
            let active_prof = {
                let mut guard = state.write().await;
                match apply_imported_config_in_state(&mut guard, imported) {
                    Ok(prof) => prof,
                    Err(err) => return error_to_ipc(err),
                }
            };
            let warnings = apply_profile(&active_prof, state).await;
            for w in warnings {
                warn!(warning = %w, "non-fatal backend warning while applying imported config");
            }
            state.read().await.publish_status();
            IpcResponse::ok(IpcPayload::Ack)
        }
        IpcCommand::ResetDefaults => {
            let default_profile = {
                let mut guard = state.write().await;
                reset_state_to_defaults(&mut guard)
            };
            let warnings = apply_profile(&default_profile, state).await;
            for w in warnings {
                warn!(warning = %w, "non-fatal backend warning while resetting defaults");
            }
            state.read().await.publish_status();
            IpcResponse::ok(IpcPayload::Ack)
        }
        IpcCommand::Subscribe | IpcCommand::SubscribeGui => {
            // Handled in `handle_connection`.
            IpcResponse::ok(IpcPayload::Ack)
        }
        IpcCommand::SetG403Dpi { dpi } => {
            let hid_actor = state.read().await.hid_actor.clone();
            handle_g403_op(
                state,
                async move { G403HybridBackend::new(hid_actor).set_active_dpi(dpi).await },
                move |guard| {
                    persist_g403_active_dpi(guard, dpi);
                    if guard.config.notifications.enabled {
                        let stage_info = guard
                            .status
                            .g403
                            .dpi_stages
                            .iter()
                            .position(|&d| d == dpi)
                            .map(|i| (i + 1, guard.status.g403.dpi_stages.len()));
                        tokio::spawn(async move {
                            let _ =
                                crate::notifications::send_dpi_notification(dpi, stage_info).await;
                        });
                    }
                },
            )
            .await
        }
        IpcCommand::SetG403DpiStages { stages } => {
            let stages_for_persist = stages.clone();
            let hid_actor = state.read().await.hid_actor.clone();
            handle_g403_op(
                state,
                async move {
                    G403HybridBackend::new(hid_actor)
                        .set_dpi_stages(&stages)
                        .await
                },
                move |guard| {
                    persist_g403_dpi_stages(guard, stages_for_persist);
                },
            )
            .await
        }
        IpcCommand::SetG403PollingRate { rate_hz } => {
            let hid_actor = state.read().await.hid_actor.clone();
            handle_g403_op(
                state,
                async move {
                    G403HybridBackend::new(hid_actor)
                        .set_polling_rate(rate_hz)
                        .await
                },
                move |guard| {
                    persist_g403_polling_rate(guard, rate_hz);
                    if guard.config.notifications.enabled {
                        tokio::spawn(async move {
                            let _ =
                                crate::notifications::send_polling_rate_notification(rate_hz).await;
                        });
                    }
                },
            )
            .await
        }
        IpcCommand::SetG403Profile { index } => {
            let hid_actor = state.read().await.hid_actor.clone();
            handle_g403_op(
                state,
                async move {
                    G403HybridBackend::new(hid_actor)
                        .set_onboard_profile(index)
                        .await
                },
                |_| {},
            )
            .await
        }
        IpcCommand::SetG403Button { index, action } => {
            let canonical = match validate_button_action(&action) {
                Ok(a) => a,
                Err(err) => return error_to_ipc(err),
            };
            let action_for_hw = canonical.clone();
            let hid_actor = state.read().await.hid_actor.clone();
            handle_g403_op(
                state,
                async move {
                    G403HybridBackend::new(hid_actor)
                        .set_button_mapping(index, &action_for_hw)
                        .await
                },
                move |guard| {
                    persist_g403_button(guard, index, canonical);
                },
            )
            .await
        }
        IpcCommand::SetOutputVolume { volume } => {
            let clamped = volume.min(100);
            handle_audio_op(
                state,
                move || WpctlAudioBackend::new().set_output_volume(clamped),
                move |profile, _audio| {
                    profile.headset.output_volume = Some(clamped);
                },
            )
            .await
        }
        IpcCommand::SetOutputMute { muted } => {
            handle_audio_op(
                state,
                move || WpctlAudioBackend::new().set_output_mute(muted),
                move |profile, _audio| {
                    profile.headset.output_muted = Some(muted);
                },
            )
            .await
        }
        IpcCommand::ToggleOutputMute => {
            handle_audio_op(
                state,
                || WpctlAudioBackend::new().toggle_output_mute(),
                |profile, audio| {
                    profile.headset.output_muted = Some(audio.output_muted);
                },
            )
            .await
        }
        IpcCommand::SetInputVolume { volume } => {
            let clamped = volume.min(100);
            handle_audio_op(
                state,
                move || WpctlAudioBackend::new().set_input_volume(clamped),
                move |profile, _audio| {
                    profile.headset.mic_volume = Some(clamped);
                },
            )
            .await
        }
        IpcCommand::SetInputMute { muted } => {
            handle_audio_op(
                state,
                move || WpctlAudioBackend::new().set_input_mute(muted),
                move |profile, _audio| {
                    profile.headset.mic_muted = Some(muted);
                },
            )
            .await
        }
        IpcCommand::ToggleInputMute => {
            handle_audio_op(
                state,
                || WpctlAudioBackend::new().toggle_input_mute(),
                |profile, audio| {
                    profile.headset.mic_muted = Some(audio.input_muted);
                },
            )
            .await
        }
        IpcCommand::SetEqPreset { preset } => handle_set_eq_preset(state, preset).await,
        IpcCommand::SetDefaultOutput { id } => {
            handle_audio_op(
                state,
                move || WpctlAudioBackend::new().set_default_output(id),
                |_, _| {},
            )
            .await
        }
        IpcCommand::SetDefaultInput { id } => {
            handle_audio_op(
                state,
                move || WpctlAudioBackend::new().set_default_input(id),
                |_, _| {},
            )
            .await
        }
        IpcCommand::UpdateNotificationSettings { settings } => {
            let mut guard = state.write().await;
            guard.config.notifications = settings.clone();
            guard.status.notifications = settings;
            if let Err(err) = guard.config.save_to_path(&guard.config_path) {
                warn!(error = %err, "failed to persist notification settings");
            }
            guard.publish_status();
            IpcResponse::ok(IpcPayload::Ack)
        }
        IpcCommand::UpdateAutoProfileSettings { settings } => {
            let mut guard = state.write().await;
            let normalized = match guard.config.normalize_auto_profile(&settings) {
                Ok(v) => v,
                Err(err) => return IpcResponse::err("invalid_config", err.to_string()),
            };
            guard.config.auto_profile = normalized.clone();
            guard.config.app_rules.clear();
            guard.status.auto_profile = normalized;
            if !guard.config.auto_profile.enabled {
                guard.status.active_auto_app = None;
            }
            if let Err(err) = guard.config.save_to_path(&guard.config_path) {
                warn!(error = %err, "failed to persist auto-profile settings");
            }
            guard.publish_status();
            IpcResponse::ok(IpcPayload::Ack)
        }
        IpcCommand::SetRgb { device, config } => {
            let key = device.to_ascii_lowercase();
            let sync_all_active = {
                let guard = state.read().await;
                guard
                    .config
                    .profiles
                    .get(&guard.config.active_profile)
                    .is_some_and(|p| p.sync_lightsync_devices)
            };

            if sync_all_active {
                if !matches!(key.as_str(), "g733" | "g403" | "all" | "sync") {
                    return IpcResponse::err(
                        "unsupported",
                        format!(
                            "unknown RGB device '{device}' (expected 'g733', 'g403', 'all', or 'sync')"
                        ),
                    );
                }
                if config.effect == RgbEffect::BatteryReactive {
                    return IpcResponse::err(
                        "unsupported",
                        "Battery Reactive is unavailable while Sync All Devices is active; disable cross-device sync first",
                    );
                }
                let synced = sanitize_synced_rgb(config, None);
                return match apply_synced_rgb(state, synced, true).await {
                    Ok(()) => IpcResponse::ok(IpcPayload::Ack),
                    Err(err) => error_to_ipc(err),
                };
            }

            let normalized = normalize_rgb_config(config);
            match key.as_str() {
                "g733" => match apply_g733_rgb(state, normalized.clone()).await {
                    Ok(()) => {
                        let mut guard = state.write().await;
                        persist_rgb_in_state(&mut guard, "g733", normalized);
                        IpcResponse::ok(IpcPayload::Ack)
                    }
                    Err(err) => error_to_ipc(err),
                },
                "g403" => match apply_g403_rgb(state, &normalized).await {
                    Ok(()) => {
                        let mut guard = state.write().await;
                        persist_rgb_in_state(&mut guard, "g403", normalized);
                        IpcResponse::ok(IpcPayload::Ack)
                    }
                    Err(err) => error_to_ipc(err),
                },
                "all" | "sync" => match apply_synced_rgb(state, normalized, false).await {
                    Ok(()) => IpcResponse::ok(IpcPayload::Ack),
                    Err(err) => error_to_ipc(err),
                },
                _ => IpcResponse::err(
                    "unsupported",
                    format!(
                        "unknown RGB device '{device}' (expected 'g733', 'g403', 'all', or 'sync')"
                    ),
                ),
            }
        }
        IpcCommand::SetSyncLightsyncDevices {
            enabled,
            source_device,
        } => handle_set_sync_lightsync_devices(state, enabled, source_device.as_deref()).await,
    }
}

pub(crate) fn apply_imported_config_in_state(
    guard: &mut DaemonState,
    imported: AppConfig,
) -> Result<logihub_core::models::Profile, LogiHubError> {
    imported.save_to_path(&guard.config_path)?;
    let active_prof = imported
        .profiles
        .get(&imported.active_profile)
        .cloned()
        .ok_or_else(|| {
            LogiHubError::Config(format!(
                "active_profile '{}' missing after validation",
                imported.active_profile
            ))
        })?;

    guard.config = imported;
    guard.status.active_profile = active_prof.name.clone();
    guard.status.active_auto_app = None;
    guard.status.sync_lightsync_devices = active_prof.sync_lightsync_devices;
    guard.status.notifications = guard.config.notifications.clone();
    guard.status.auto_profile = guard.config.auto_profile.clone();
    guard.mark_manual_profile_switch();
    guard.status.g733.sidetone = Some(active_prof.headset.sidetone.min(100));
    guard.status.g733.inactive_timeout_min = Some(active_prof.headset.inactive_timeout_min);
    guard.status.g733.rgb = active_prof.headset.rgb.clone();
    guard.status.audio.active_eq_preset = active_prof.easyeffects_preset.clone();
    guard.status.g403.rgb = active_prof.mouse.rgb.clone();
    guard.status.g403.dpi_stages = active_prof.mouse.dpi_stages.clone();
    guard.status.g403.active_dpi = Some(active_prof.mouse.active_dpi);
    guard.status.g403.polling_rate_hz = Some(active_prof.mouse.polling_rate_hz);
    guard.status.g403.buttons = active_prof.mouse.buttons.clone();
    if !active_prof.mouse.buttons.is_empty() {
        guard.status.g403.buttons = active_prof.mouse.buttons.clone();
    }
    guard.publish_status();
    Ok(active_prof)
}

pub(crate) fn reset_state_to_defaults(guard: &mut DaemonState) -> logihub_core::models::Profile {
    let mut cfg = AppConfig::default();
    if let Some(default_prof) = cfg.profiles.get_mut("default") {
        default_prof.mouse.buttons = vec![
            ButtonMapping {
                index: 0,
                action: "button 1".into(),
            },
            ButtonMapping {
                index: 1,
                action: "button 2".into(),
            },
            ButtonMapping {
                index: 2,
                action: "button 3".into(),
            },
            ButtonMapping {
                index: 3,
                action: "button 4".into(),
            },
            ButtonMapping {
                index: 4,
                action: "button 5".into(),
            },
            ButtonMapping {
                index: 5,
                action: "dpi_cycle_up".into(),
            },
        ];
    }
    let active_prof = cfg
        .profiles
        .get("default")
        .cloned()
        .expect("default profile always exists");
    guard.config = cfg;
    guard.status.active_profile = "default".to_string();
    guard.status.active_auto_app = None;
    guard.status.sync_lightsync_devices = active_prof.sync_lightsync_devices;
    guard.status.notifications = guard.config.notifications.clone();
    guard.status.auto_profile = guard.config.auto_profile.clone();
    guard.mark_manual_profile_switch();
    guard.status.g733.sidetone = Some(active_prof.headset.sidetone.min(100));
    guard.status.g733.inactive_timeout_min = Some(active_prof.headset.inactive_timeout_min);
    guard.status.g733.rgb = active_prof.headset.rgb.clone();
    guard.status.audio.active_eq_preset = active_prof.easyeffects_preset.clone();
    guard.status.g403.rgb = active_prof.mouse.rgb.clone();
    guard.status.g403.dpi_stages = active_prof.mouse.dpi_stages.clone();
    guard.status.g403.active_dpi = Some(active_prof.mouse.active_dpi);
    guard.status.g403.polling_rate_hz = Some(active_prof.mouse.polling_rate_hz);
    guard.status.g403.buttons = active_prof.mouse.buttons.clone();
    if let Err(err) = guard.config.save_to_path(&guard.config_path) {
        warn!(error = %err, "failed to persist factory default config");
    }
    guard.publish_status();
    active_prof
}

async fn handle_set_sync_lightsync_devices(
    state: &Arc<RwLock<DaemonState>>,
    enabled: bool,
    source_device: Option<&str>,
) -> IpcResponse {
    let source_norm = match source_device.map(|s| s.trim().to_ascii_lowercase()) {
        Some(ref s) if s == "g733" || s == "g403" => Some(s.clone()),
        Some(other) => {
            return IpcResponse::err(
                "unsupported",
                format!("unknown source_device '{other}' (expected 'g733' or 'g403')"),
            );
        }
        None => None,
    };

    let (synced_to_apply, g733_connected, g403_connected) = {
        let mut guard = state.write().await;
        let active_name = guard.config.active_profile.clone();
        let g403_connected = guard.status.g403.connected;
        let g733_connected = guard.status.g733.connected;

        let Some(profile) = guard.config.profiles.get_mut(&active_name) else {
            return IpcResponse::err(
                "profile_not_found",
                format!("active profile '{active_name}' not found"),
            );
        };

        if !enabled {
            profile.sync_lightsync_devices = false;
            guard.status.sync_lightsync_devices = false;
            if let Err(err) = guard.config.save_to_path(&guard.config_path) {
                warn!(error = %err, "failed to persist sync_lightsync_devices=false");
            }
            guard.publish_status();
            return IpcResponse::ok(IpcPayload::Ack);
        }

        let reference = match source_norm.as_deref() {
            Some("g403") => {
                sanitize_synced_rgb(profile.mouse.rgb.clone(), Some(&profile.headset.rgb))
            }
            Some("g733") => {
                sanitize_synced_rgb(profile.headset.rgb.clone(), Some(&profile.mouse.rgb))
            }
            _ => {
                if profile.headset.rgb.effect == RgbEffect::BatteryReactive {
                    sanitize_synced_rgb(profile.mouse.rgb.clone(), None)
                } else if g403_connected && !g733_connected {
                    sanitize_synced_rgb(profile.mouse.rgb.clone(), Some(&profile.headset.rgb))
                } else {
                    sanitize_synced_rgb(profile.headset.rgb.clone(), Some(&profile.mouse.rgb))
                }
            }
        };

        profile.sync_lightsync_devices = true;
        profile.headset.rgb = reference.clone();
        profile.mouse.rgb = reference.clone();

        guard.status.sync_lightsync_devices = true;
        guard.status.g733.rgb = reference.clone();
        guard.status.g403.rgb = reference.clone();

        if let Err(err) = guard.config.save_to_path(&guard.config_path) {
            warn!(error = %err, "failed to persist sync_lightsync_devices=true");
        }
        guard.publish_status();
        (reference, g733_connected, g403_connected)
    };

    if !g733_connected && !g403_connected {
        return IpcResponse::ok(IpcPayload::Ack);
    }

    let cfg_g733 = synced_to_apply.clone();
    let cfg_g403 = synced_to_apply.clone();
    let res = crate::profiles::apply_synced_rgb_with(
        state,
        synced_to_apply,
        true,
        async move {
            if g733_connected {
                apply_g733_rgb(state, cfg_g733).await
            } else {
                Err(LogiHubError::DeviceNotFound("g733 offline".into()))
            }
        },
        async move {
            if g403_connected {
                apply_g403_rgb(state, &cfg_g403).await
            } else {
                Err(LogiHubError::DeviceNotFound("g403 offline".into()))
            }
        },
    )
    .await;

    match res {
        Ok(()) | Err(LogiHubError::DeviceNotFound(_)) => IpcResponse::ok(IpcPayload::Ack),
        Err(err) => error_to_ipc(err),
    }
}

async fn handle_audio_op<F, P>(state: &Arc<RwLock<DaemonState>>, op: F, persist: P) -> IpcResponse
where
    F: FnOnce() -> Result<(), LogiHubError> + Send + 'static,
    P: FnOnce(&mut logihub_core::models::Profile, &logihub_core::models::AudioState),
{
    let res = tokio::task::spawn_blocking(move || {
        op()?;
        WpctlAudioBackend::new().read_state()
    })
    .await;
    match res {
        Ok(Ok(mut audio)) => {
            let mut guard = state.write().await;
            let active = guard.config.active_profile.clone();
            if let Some(profile) = guard.config.profiles.get_mut(&active) {
                persist(profile, &audio);
                audio.active_eq_preset = profile.easyeffects_preset.clone();
            } else {
                audio.active_eq_preset = guard.status.audio.active_eq_preset.clone();
            }
            guard.status.audio = audio;
            if let Err(err) = guard.config.save_to_path(&guard.config_path) {
                warn!(error = %err, "failed to persist audio setting");
            }
            guard.publish_status();
            IpcResponse::ok(IpcPayload::Ack)
        }
        Ok(Err(err)) => {
            if matches!(err, LogiHubError::Unsupported(_)) {
                let mut guard = state.write().await;
                guard.status.audio.pipewire_available = false;
                guard.status.audio.warning = Some(err.to_string());
                guard.publish_status();
            }
            error_to_ipc(err)
        }
        Err(err) => IpcResponse::err("hardware_error", err.to_string()),
    }
}

async fn handle_set_eq_preset(
    state: &Arc<RwLock<DaemonState>>,
    preset: Option<String>,
) -> IpcResponse {
    let validated = match preset.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => match validate_eq_preset_name(raw) {
            Ok(valid) => Some(valid),
            Err(err) => return IpcResponse::err("invalid_preset", err.to_string()),
        },
        None => None,
    };

    let for_task = validated.clone();
    let res = tokio::task::spawn_blocking(move || {
        let backend = WpctlAudioBackend::new();
        let apply_res = backend.apply_eq_preset(for_task.as_deref());
        (apply_res, backend.read_state().ok())
    })
    .await;

    match res {
        Ok((Ok(applied), refreshed)) => {
            let mut guard = state.write().await;
            if let Some(mut audio) = refreshed {
                audio.active_eq_preset = applied.clone();
                guard.status.audio = audio;
            } else {
                guard.status.audio.active_eq_preset = applied.clone();
                guard.status.audio.warning = None;
            }
            let active = guard.config.active_profile.clone();
            if let Some(profile) = guard.config.profiles.get_mut(&active) {
                profile.easyeffects_preset = applied;
            }
            if let Err(err) = guard.config.save_to_path(&guard.config_path) {
                warn!(error = %err, "failed to persist EQ preset");
            }
            guard.publish_status();
            IpcResponse::ok(IpcPayload::Ack)
        }
        Ok((Err(LogiHubError::Unsupported(_)), refreshed)) => {
            let mut guard = state.write().await;
            if let Some(audio) = refreshed {
                guard.status.audio = audio;
            }
            guard.status.audio.easyeffects_available = false;
            guard.status.audio.active_eq_preset = validated.clone();
            guard.status.audio.warning = validated.as_ref().map(|p| {
                format!("EasyEffects is not installed; EQ preset '{p}' saved to profile only")
            });
            let active = guard.config.active_profile.clone();
            if let Some(profile) = guard.config.profiles.get_mut(&active) {
                profile.easyeffects_preset = validated;
            }
            if let Err(err) = guard.config.save_to_path(&guard.config_path) {
                warn!(error = %err, "failed to persist EQ preset");
            }
            guard.publish_status();
            IpcResponse::ok(IpcPayload::Ack)
        }
        Ok((Err(err), _)) => error_to_ipc(err),
        Err(err) => IpcResponse::err("hardware_error", err.to_string()),
    }
}

pub(crate) fn persist_g403_active_dpi(guard: &mut DaemonState, dpi: u16) {
    guard.status.g403.active_dpi = Some(dpi);
    if let Some(profile) = guard.config.profiles.get_mut(&guard.config.active_profile) {
        profile.mouse.active_dpi = dpi;
    }
    if let Err(err) = guard.config.save_to_path(&guard.config_path) {
        warn!(error = %err, "failed to persist G403 active DPI");
    }
}

pub(crate) fn persist_g403_dpi_stages(guard: &mut DaemonState, stages: Vec<u16>) {
    guard.status.g403.dpi_stages = stages.clone();
    if let Some(profile) = guard.config.profiles.get_mut(&guard.config.active_profile) {
        profile.mouse.dpi_stages = stages;
        if let Some(active) = guard.status.g403.active_dpi {
            profile.mouse.active_dpi = active;
        }
    }
    if let Err(err) = guard.config.save_to_path(&guard.config_path) {
        warn!(error = %err, "failed to persist G403 DPI stages");
    }
}

pub(crate) fn persist_g403_polling_rate(guard: &mut DaemonState, rate_hz: u16) {
    guard.status.g403.polling_rate_hz = Some(rate_hz);
    if let Some(profile) = guard.config.profiles.get_mut(&guard.config.active_profile) {
        profile.mouse.polling_rate_hz = rate_hz;
    }
    if let Err(err) = guard.config.save_to_path(&guard.config_path) {
        warn!(error = %err, "failed to persist G403 polling rate");
    }
}

/// Persists a G403 button mapping to the active profile in `config.toml` and mirrors it
/// into `status.g403.buttons` so the subsequent `publish_status()` immediately updates subscribers.
pub(crate) fn persist_g403_button(guard: &mut DaemonState, index: u8, action: String) {
    if let Some(existing) = guard
        .status
        .g403
        .buttons
        .iter_mut()
        .find(|b| b.index == index)
    {
        existing.action = action.clone();
    } else {
        guard.status.g403.buttons.push(ButtonMapping {
            index,
            action: action.clone(),
        });
    }
    if let Some(profile) = guard.config.profiles.get_mut(&guard.config.active_profile) {
        if let Some(existing) = profile.mouse.buttons.iter_mut().find(|b| b.index == index) {
            existing.action = action;
        } else {
            profile.mouse.buttons.push(ButtonMapping { index, action });
        }
    }
    if let Err(err) = guard.config.save_to_path(&guard.config_path) {
        warn!(error = %err, "failed to persist G403 button mapping");
    }
}

async fn handle_g403_op<F, P>(state: &Arc<RwLock<DaemonState>>, op: F, persist: P) -> IpcResponse
where
    F: std::future::Future<Output = Result<(), LogiHubError>>,
    P: FnOnce(&mut DaemonState),
{
    match op.await {
        Ok(()) => {
            let hid_actor = state.read().await.hid_actor.clone();
            let refreshed_opt = G403HybridBackend::new(hid_actor).read_state().await.ok();
            let mut guard = state.write().await;
            if let Some(mut refreshed) = refreshed_opt {
                refreshed.rgb = guard.status.g403.rgb.clone();
                if refreshed.buttons.is_empty() {
                    refreshed.buttons = guard.status.g403.buttons.clone();
                }
                guard.status.g403 = refreshed;
            }
            persist(&mut guard);
            guard.publish_status();
            IpcResponse::ok(IpcPayload::Ack)
        }
        Err(err) => error_to_ipc(err),
    }
}

fn error_to_ipc(err: LogiHubError) -> IpcResponse {
    let code = match &err {
        LogiHubError::DeviceNotFound(_) => "device_offline",
        LogiHubError::Unsupported(_) => "unsupported",
        LogiHubError::Hardware(_) => "hardware_error",
        LogiHubError::Config(_) => "config_error",
        LogiHubError::Io(_) => "io_error",
        LogiHubError::Serialization(_) => "serialization_error",
        LogiHubError::Ipc(_) => "ipc_error",
    };
    IpcResponse::err(code, err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use logihub_core::config::AppConfig;
    use logihub_core::models::RgbConfig;
    use std::time::{SystemTime, UNIX_EPOCH};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixStream;

    fn temp_path(name: &str, ext: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!("logihub_ipc_{name}_{nanos}.{ext}"))
    }

    async fn send_line(socket_path: &PathBuf, line: &str) -> IpcResponse {
        let stream = UnixStream::connect(socket_path)
            .await
            .expect("connect to test socket");
        let (reader, mut writer) = stream.into_split();
        writer
            .write_all(format!("{line}\n").as_bytes())
            .await
            .expect("write request");

        let mut buf_reader = BufReader::new(reader);
        let mut resp_line = String::new();
        buf_reader
            .read_line(&mut resp_line)
            .await
            .expect("read response");
        serde_json::from_str(&resp_line).expect("decode response")
    }

    async fn spawn_test_server() -> (
        PathBuf,
        PathBuf,
        watch::Sender<bool>,
        tokio::task::JoinHandle<Result<(), LogiHubError>>,
    ) {
        let socket_path = temp_path("srv", "sock");
        let config_path = temp_path("cfg", "toml");
        let state = Arc::new(RwLock::new(DaemonState::new(
            AppConfig::default(),
            config_path.clone(),
        )));
        let (tx, rx) = watch::channel(false);
        let srv_socket = socket_path.clone();
        let handle = tokio::spawn(async move { run_ipc_server(srv_socket, state, rx).await });

        for _ in 0..50 {
            if socket_path.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        (socket_path, config_path, tx, handle)
    }

    #[tokio::test]
    async fn ipc_commands_and_error_cases() {
        let (socket_path, config_path, tx, handle) = spawn_test_server().await;

        let perms = fs::metadata(&socket_path)
            .expect("socket metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(perms, 0o600);

        let ping = send_line(
            &socket_path,
            &serde_json::to_string(&IpcRequest::new(IpcCommand::Ping)).unwrap(),
        )
        .await;
        assert_eq!(ping.result, Ok(IpcPayload::Pong));

        let status = send_line(
            &socket_path,
            &serde_json::to_string(&IpcRequest::new(IpcCommand::GetStatus)).unwrap(),
        )
        .await;
        assert!(matches!(status.result, Ok(IpcPayload::Status(_))));

        let battery = send_line(
            &socket_path,
            &serde_json::to_string(&IpcRequest::new(IpcCommand::GetG733Battery)).unwrap(),
        )
        .await;
        assert!(matches!(battery.result, Ok(IpcPayload::Battery(_))));

        let profiles = send_line(
            &socket_path,
            &serde_json::to_string(&IpcRequest::new(IpcCommand::ListProfiles)).unwrap(),
        )
        .await;
        match profiles.result {
            Ok(IpcPayload::Profiles(list)) => {
                assert!(list.contains(&"default".to_string()));
                assert!(list.contains(&"gaming".to_string()));
            }
            other => panic!("unexpected profiles response: {other:?}"),
        }

        let load_ok = send_line(
            &socket_path,
            &serde_json::to_string(&IpcRequest::new(IpcCommand::LoadProfile {
                name: "gaming".to_string(),
            }))
            .unwrap(),
        )
        .await;
        assert_eq!(load_ok.result, Ok(IpcPayload::Ack));

        let load_missing = send_line(
            &socket_path,
            &serde_json::to_string(&IpcRequest::new(IpcCommand::LoadProfile {
                name: "nonexistent".to_string(),
            }))
            .unwrap(),
        )
        .await;
        assert_eq!(
            load_missing.result.unwrap_err().code,
            "profile_not_found".to_string()
        );

        let unknown_rgb = send_line(
            &socket_path,
            &serde_json::to_string(&IpcRequest::new(IpcCommand::SetRgb {
                device: "unknown".to_string(),
                config: RgbConfig::default(),
            }))
            .unwrap(),
        )
        .await;
        assert_eq!(
            unknown_rgb.result.unwrap_err().code,
            "unsupported".to_string()
        );

        let malformed = send_line(&socket_path, "{not valid json").await;
        assert_eq!(
            malformed.result.unwrap_err().code,
            "invalid_request".to_string()
        );

        let wrong_version = send_line(
            &socket_path,
            &serde_json::to_string(&IpcRequest {
                version: 99,
                command: IpcCommand::Ping,
            })
            .unwrap(),
        )
        .await;
        assert_eq!(
            wrong_version.result.unwrap_err().code,
            "version_mismatch".to_string()
        );

        // Abrupt disconnect without sending bytes must not crash the server.
        let stream = UnixStream::connect(&socket_path)
            .await
            .expect("connect for abrupt close");
        drop(stream);

        let ping_after = send_line(
            &socket_path,
            &serde_json::to_string(&IpcRequest::new(IpcCommand::Ping)).unwrap(),
        )
        .await;
        assert_eq!(ping_after.result, Ok(IpcPayload::Pong));

        let _ = tx.send(true);
        handle
            .await
            .expect("join server")
            .expect("server clean exit");
        assert!(!socket_path.exists());
        let _ = fs::remove_file(&config_path);
    }

    #[test]
    fn set_rgb_persists_to_state_and_config_and_clears_battery_reactive() {
        use logihub_core::models::RgbEffect;
        let dir = std::env::temp_dir().join(format!("logihub-rgb-persist-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let config_path = dir.join("config.toml");

        let mut config = AppConfig::default();
        if let Some(p) = config.profiles.get_mut(&config.active_profile) {
            p.headset.rgb = RgbConfig {
                enabled: true,
                effect: RgbEffect::BatteryReactive,
                color_hex: "#00FF00".into(),
                speed: 5,
                battery_reactive: true,
                ..RgbConfig::default()
            };
        }
        let mut state = DaemonState::new(config, config_path.clone());

        // Passing stale `battery_reactive: true` with `Fixed` must normalize and persist.
        persist_rgb_in_state(
            &mut state,
            "g733",
            RgbConfig {
                enabled: false,
                effect: RgbEffect::Fixed,
                color_hex: "#FF00AA".into(),
                speed: 7,
                battery_reactive: true,
                ..RgbConfig::default()
            },
        );
        persist_rgb_in_state(
            &mut state,
            "g403",
            RgbConfig {
                enabled: true,
                effect: RgbEffect::Breathing,
                color_hex: "#00B8FC".into(),
                speed: 4,
                battery_reactive: true,
                ..RgbConfig::default()
            },
        );

        assert_eq!(state.status.g733.rgb.effect, RgbEffect::Fixed);
        assert!(state.status.g733.rgb.enabled);
        assert!(!state.status.g733.rgb.battery_reactive);
        assert_eq!(state.status.g733.rgb.color_hex, "#FF00AA");

        assert_eq!(state.status.g403.rgb.effect, RgbEffect::Breathing);
        assert!(!state.status.g403.rgb.battery_reactive);

        let reloaded = AppConfig::load_from_path(&config_path).0;
        let prof = reloaded.profiles.get(&reloaded.active_profile).unwrap();
        assert_eq!(prof.headset.rgb.effect, RgbEffect::Fixed);
        assert_eq!(prof.headset.rgb.color_hex, "#FF00AA");
        assert!(!prof.headset.rgb.battery_reactive);
        assert_eq!(prof.mouse.rgb.effect, RgbEffect::Breathing);
        assert_eq!(prof.mouse.rgb.color_hex, "#00B8FC");

        // Verify G403 DPI, stages, polling rate, and buttons persist to config.toml too.
        persist_g403_dpi_stages(&mut state, vec![400, 1200, 2400]);
        persist_g403_active_dpi(&mut state, 1200);
        persist_g403_polling_rate(&mut state, 500);
        persist_g403_button(&mut state, 5, "dpi_cycle_down".into());

        let reloaded2 = AppConfig::load_from_path(&config_path).0;
        let prof2 = reloaded2.profiles.get(&reloaded2.active_profile).unwrap();
        assert_eq!(prof2.mouse.dpi_stages, vec![400, 1200, 2400]);
        assert_eq!(prof2.mouse.active_dpi, 1200);
        assert_eq!(prof2.mouse.polling_rate_hz, 500);
        assert_eq!(prof2.mouse.buttons.len(), 1);
        assert_eq!(prof2.mouse.buttons[0].action, "dpi_cycle_down");

        // Reset to factory defaults must restore clean default config and persist to disk.
        let reset_prof = reset_state_to_defaults(&mut state);
        assert_eq!(reset_prof.mouse.active_dpi, 800);
        assert_eq!(reset_prof.mouse.polling_rate_hz, 1000);
        assert_eq!(state.status.active_profile, "default");
        assert_eq!(state.status.g403.active_dpi, Some(800));
        let reloaded3 = AppConfig::load_from_path(&config_path).0;
        let prof3 = reloaded3.profiles.get("default").unwrap();
        assert_eq!(prof3.mouse.active_dpi, 800);
        assert_eq!(prof3.mouse.polling_rate_hz, 1000);
        assert_eq!(prof3.headset.sidetone, 20);
        assert_eq!(prof3.headset.inactive_timeout_min, 15);

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn subscribe_gui_tracks_active_gui_subscribers() {
        let socket_path = temp_path("gui_sub", "sock");
        let config_path = temp_path("gui_sub_cfg", "toml");
        let state = Arc::new(RwLock::new(DaemonState::new(
            AppConfig::default(),
            config_path.clone(),
        )));
        let (tx, rx) = watch::channel(false);
        let srv_socket = socket_path.clone();
        let srv_state = Arc::clone(&state);
        let handle = tokio::spawn(async move { run_ipc_server(srv_socket, srv_state, rx).await });

        for _ in 0..50 {
            if socket_path.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        assert!(!state.read().await.has_gui_subscribers());

        let stream = UnixStream::connect(&socket_path)
            .await
            .expect("connect gui subscriber");
        let (reader, mut writer) = stream.into_split();
        writer
            .write_all(
                format!(
                    "{}\n",
                    serde_json::to_string(&IpcRequest::new(IpcCommand::SubscribeGui)).unwrap()
                )
                .as_bytes(),
            )
            .await
            .expect("write SubscribeGui");

        let mut buf_reader = BufReader::new(reader);
        let mut initial_line = String::new();
        buf_reader
            .read_line(&mut initial_line)
            .await
            .expect("read initial status");
        let resp: IpcResponse = serde_json::from_str(&initial_line).expect("decode initial");
        assert!(matches!(resp.result, Ok(IpcPayload::Status(_))));
        assert!(state.read().await.has_gui_subscribers());

        drop(writer);
        drop(buf_reader);

        for _ in 0..50 {
            if !state.read().await.has_gui_subscribers() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!state.read().await.has_gui_subscribers());

        let _ = tx.send(true);
        handle
            .await
            .expect("join server")
            .expect("server clean exit");
        let _ = fs::remove_file(&config_path);
    }

    async fn sync_rgb_parallel_helper<F733, F403>(
        state: &Arc<RwLock<DaemonState>>,
        normalized: RgbConfig,
        run_g733: F733,
        run_g403: F403,
    ) -> IpcResponse
    where
        F733: std::future::Future<Output = Result<(), LogiHubError>>,
        F403: std::future::Future<Output = Result<(), LogiHubError>>,
    {
        match crate::profiles::apply_synced_rgb_with(state, normalized, false, run_g733, run_g403)
            .await
        {
            Ok(()) => IpcResponse::ok(IpcPayload::Ack),
            Err(err) => error_to_ipc(err),
        }
    }

    #[tokio::test]
    async fn sync_rgb_parallel_runs_concurrently_and_persists_both() {
        use logihub_core::models::RgbEffect;
        use tokio::sync::Barrier;

        let config_path = temp_path("sync_both", "toml");
        let state = Arc::new(RwLock::new(DaemonState::new(
            AppConfig::default(),
            config_path.clone(),
        )));
        let target = normalize_rgb_config(RgbConfig {
            enabled: true,
            effect: RgbEffect::Fixed,
            color_hex: "#112233".into(),
            speed: 7,
            brightness: 80,
            sync_zones: true,
            secondary_color_hex: None,
            battery_reactive: false,
        });

        let barrier = Arc::new(Barrier::new(2));
        let b733 = Arc::clone(&barrier);
        let b403 = Arc::clone(&barrier);

        let resp = timeout(
            Duration::from_millis(500),
            sync_rgb_parallel_helper(
                &state,
                target.clone(),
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
        .expect("parallel sync must not deadlock");

        assert_eq!(resp.result, Ok(IpcPayload::Ack));
        let guard = state.read().await;
        assert_eq!(guard.status.g733.rgb, target);
        assert_eq!(guard.status.g403.rgb, target);
        let active = guard
            .config
            .profiles
            .get(&guard.config.active_profile)
            .expect("active profile");
        assert_eq!(active.headset.rgb, target);
        assert_eq!(active.mouse.rgb, target);
        let _ = fs::remove_file(&config_path);
    }

    #[tokio::test]
    async fn sync_rgb_parallel_tolerates_one_offline_device() {
        use logihub_core::models::RgbEffect;

        let config_path = temp_path("sync_one_offline", "toml");
        let state = Arc::new(RwLock::new(DaemonState::new(
            AppConfig::default(),
            config_path.clone(),
        )));
        let initial_g403 = state.read().await.status.g403.rgb.clone();
        let target = normalize_rgb_config(RgbConfig {
            enabled: true,
            effect: RgbEffect::Cycle,
            color_hex: "#AA5500".into(),
            speed: 4,
            brightness: 90,
            sync_zones: true,
            secondary_color_hex: None,
            battery_reactive: false,
        });

        let resp = sync_rgb_parallel_helper(&state, target.clone(), async { Ok(()) }, async {
            Err(LogiHubError::DeviceNotFound("g403 offline".into()))
        })
        .await;

        assert_eq!(resp.result, Ok(IpcPayload::Ack));
        let guard = state.read().await;
        assert_eq!(guard.status.g733.rgb, target);
        assert_eq!(guard.status.g403.rgb, initial_g403);
        let _ = fs::remove_file(&config_path);
    }

    #[tokio::test]
    async fn sync_rgb_parallel_reports_hardware_error_and_both_offline() {
        let config_path = temp_path("sync_errors", "toml");
        let state = Arc::new(RwLock::new(DaemonState::new(
            AppConfig::default(),
            config_path.clone(),
        )));
        let target = RgbConfig::default();

        let hw_resp = sync_rgb_parallel_helper(&state, target.clone(), async { Ok(()) }, async {
            Err(LogiHubError::Hardware("ratbagd failed".into()))
        })
        .await;
        assert_eq!(hw_resp.result.unwrap_err().code, "hardware_error");

        let offline_resp = sync_rgb_parallel_helper(
            &state,
            target,
            async { Err(LogiHubError::DeviceNotFound("g733 offline".into())) },
            async { Err(LogiHubError::DeviceNotFound("g403 offline".into())) },
        )
        .await;
        assert_eq!(offline_resp.result.unwrap_err().code, "device_offline");
        let _ = fs::remove_file(&config_path);
    }

    #[tokio::test]
    async fn update_notification_settings_pushes_status_to_gui_subscriber() {
        use logihub_core::models::NotificationSettings;

        let socket_path = temp_path("gui_push_notif", "sock");
        let config_path = temp_path("gui_push_notif_cfg", "toml");
        let state = Arc::new(RwLock::new(DaemonState::new(
            AppConfig::default(),
            config_path.clone(),
        )));
        let (tx, rx) = watch::channel(false);
        let srv_socket = socket_path.clone();
        let srv_state = Arc::clone(&state);
        let handle = tokio::spawn(async move { run_ipc_server(srv_socket, srv_state, rx).await });

        for _ in 0..50 {
            if socket_path.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let stream = UnixStream::connect(&socket_path)
            .await
            .expect("connect gui subscriber");
        let (reader, mut writer) = stream.into_split();
        writer
            .write_all(
                format!(
                    "{}\n",
                    serde_json::to_string(&IpcRequest::new(IpcCommand::SubscribeGui)).unwrap()
                )
                .as_bytes(),
            )
            .await
            .expect("write SubscribeGui");

        let mut buf_reader = BufReader::new(reader);
        let mut line = String::new();
        buf_reader.read_line(&mut line).await.expect("initial push");
        let init_resp: IpcResponse = serde_json::from_str(&line).expect("decode initial");
        assert!(matches!(init_resp.result, Ok(IpcPayload::Status(_))));

        let updated = NotificationSettings {
            enabled: false,
            thresholds: vec![15, 5],
            notify_full: false,
            notify_power_events: false,
        };
        let cmd_stream = UnixStream::connect(&socket_path)
            .await
            .expect("connect command client");
        let (cmd_reader, mut cmd_writer) = cmd_stream.into_split();
        cmd_writer
            .write_all(
                format!(
                    "{}\n",
                    serde_json::to_string(&IpcRequest::new(
                        IpcCommand::UpdateNotificationSettings {
                            settings: updated.clone(),
                        }
                    ))
                    .unwrap()
                )
                .as_bytes(),
            )
            .await
            .expect("write UpdateNotificationSettings");
        let mut cmd_buf = BufReader::new(cmd_reader);
        let mut ack_line = String::new();
        cmd_buf.read_line(&mut ack_line).await.expect("read ack");
        let ack_resp: IpcResponse = serde_json::from_str(&ack_line).expect("decode ack");
        assert_eq!(ack_resp.result, Ok(IpcPayload::Ack));

        line.clear();
        tokio::time::timeout(Duration::from_secs(2), buf_reader.read_line(&mut line))
            .await
            .expect("push timeout")
            .expect("read push");
        let push_resp: IpcResponse = serde_json::from_str(&line).expect("decode push");
        match push_resp.result {
            Ok(IpcPayload::Status(status)) => assert_eq!(status.notifications, updated),
            other => panic!("unexpected push payload: {other:?}"),
        }

        drop(writer);
        drop(buf_reader);
        let _ = tx.send(true);
        handle
            .await
            .expect("join server")
            .expect("server clean exit");
        let _ = fs::remove_file(&config_path);
    }

    #[tokio::test]
    async fn export_config_and_invalid_import_preserve_existing_config() {
        let socket_path = temp_path("cfg_export_invalid", "sock");
        let config_path = temp_path("cfg_export_invalid", "toml");
        let initial = AppConfig {
            active_profile: "work".to_string(),
            ..Default::default()
        };
        initial.save_to_path(&config_path).expect("save initial");

        let state = Arc::new(RwLock::new(DaemonState::new(
            initial.clone(),
            config_path.clone(),
        )));
        let (tx, rx) = watch::channel(false);
        let srv_socket = socket_path.clone();
        let srv_state = Arc::clone(&state);
        let handle = tokio::spawn(async move { run_ipc_server(srv_socket, srv_state, rx).await });

        for _ in 0..50 {
            if socket_path.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let export_resp = send_line(
            &socket_path,
            &serde_json::to_string(&IpcRequest::new(IpcCommand::ExportConfig)).unwrap(),
        )
        .await;
        let exported_toml = match export_resp.result {
            Ok(IpcPayload::ConfigToml(t)) => t,
            other => panic!("expected ConfigToml, got {other:?}"),
        };
        assert_eq!(
            AppConfig::from_validated_toml(&exported_toml).unwrap(),
            initial
        );

        // Malformed TOML must fail cleanly without altering disk or memory.
        let bad_resp = send_line(
            &socket_path,
            &serde_json::to_string(&IpcRequest::new(IpcCommand::ImportConfig {
                toml_data: "active_profile = [broken".to_string(),
            }))
            .unwrap(),
        )
        .await;
        match bad_resp.result {
            Err(err) => assert_eq!(err.code, "invalid_config"),
            other => panic!("expected invalid_config error, got {other:?}"),
        }

        // Semantically invalid config (unknown active_profile) must also fail cleanly.
        let bad_semantic = send_line(
            &socket_path,
            &serde_json::to_string(&IpcRequest::new(IpcCommand::ImportConfig {
                toml_data: exported_toml.replace(
                    "active_profile = \"work\"",
                    "active_profile = \"nonexistent\"",
                ),
            }))
            .unwrap(),
        )
        .await;
        match bad_semantic.result {
            Err(err) => assert_eq!(err.code, "invalid_config"),
            other => panic!("expected invalid_config error, got {other:?}"),
        }

        assert_eq!(state.read().await.config, initial);
        let (on_disk, warn) = AppConfig::load_from_path(&config_path);
        assert!(warn.is_none());
        assert_eq!(on_disk, initial);

        let _ = tx.send(true);
        handle
            .await
            .expect("join server")
            .expect("server clean exit");
        let _ = fs::remove_file(&config_path);
    }

    #[tokio::test]
    async fn apply_imported_config_persists_and_pushes_gui_status() {
        let socket_path = temp_path("cfg_import_push", "sock");
        let config_path = temp_path("cfg_import_push", "toml");
        let initial = AppConfig::default();
        initial.save_to_path(&config_path).expect("save initial");

        let state = Arc::new(RwLock::new(DaemonState::new(initial, config_path.clone())));
        let (tx, rx) = watch::channel(false);
        let srv_socket = socket_path.clone();
        let srv_state = Arc::clone(&state);
        let handle = tokio::spawn(async move { run_ipc_server(srv_socket, srv_state, rx).await });

        for _ in 0..50 {
            if socket_path.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let stream = UnixStream::connect(&socket_path)
            .await
            .expect("connect gui subscriber");
        let (reader, mut writer) = stream.into_split();
        writer
            .write_all(
                format!(
                    "{}\n",
                    serde_json::to_string(&IpcRequest::new(IpcCommand::SubscribeGui)).unwrap()
                )
                .as_bytes(),
            )
            .await
            .expect("write SubscribeGui");

        let mut buf_reader = BufReader::new(reader);
        let mut line = String::new();
        buf_reader.read_line(&mut line).await.expect("initial push");

        let mut next_cfg = AppConfig {
            active_profile: "gaming".to_string(),
            ..Default::default()
        };
        next_cfg.notifications.enabled = false;
        next_cfg.notifications.thresholds = vec![15, 5];
        let toml_text = next_cfg.to_pretty_toml().unwrap();
        let validated = AppConfig::from_validated_toml(&toml_text).unwrap();

        {
            let mut guard = state.write().await;
            let active_prof =
                apply_imported_config_in_state(&mut guard, validated).expect("apply imported");
            assert_eq!(active_prof.name, "gaming");
        }

        line.clear();
        tokio::time::timeout(Duration::from_secs(2), buf_reader.read_line(&mut line))
            .await
            .expect("push timeout")
            .expect("read push");
        let push_resp: IpcResponse = serde_json::from_str(&line).expect("decode push");
        match push_resp.result {
            Ok(IpcPayload::Status(status)) => {
                assert_eq!(status.active_profile, "gaming");
                assert!(!status.notifications.enabled);
                assert_eq!(status.notifications.thresholds, vec![15, 5]);
            }
            other => panic!("unexpected push payload: {other:?}"),
        }

        let (reloaded, warn) = AppConfig::load_from_path(&config_path);
        assert!(warn.is_none());
        assert_eq!(reloaded, next_cfg);

        drop(writer);
        drop(buf_reader);
        let _ = tx.send(true);
        handle
            .await
            .expect("join server")
            .expect("server clean exit");
        let _ = fs::remove_file(&config_path);
    }

    #[tokio::test]
    async fn dispatch_set_eq_preset_rejects_invalid_names() {
        let cfg_path = temp_path("eq_reject", "toml");
        let state = Arc::new(RwLock::new(DaemonState::new(
            AppConfig::default(),
            cfg_path.clone(),
        )));

        for bad in ["--version", "../etc/passwd", "foo/bar", "bad;cmd"] {
            let resp = dispatch_command(
                IpcCommand::SetEqPreset {
                    preset: Some(bad.to_string()),
                },
                &state,
            )
            .await;
            let err = resp.result.expect_err("invalid EQ preset must error");
            assert_eq!(err.code, "invalid_preset");
        }
        let _ = fs::remove_file(&cfg_path);
    }

    #[tokio::test]
    async fn update_auto_profile_settings_validates_persists_0600_and_pushes() {
        use logihub_core::models::{AutoProfileRule, AutoProfileSettings};
        use std::os::unix::fs::PermissionsExt;

        let socket_path = temp_path("autoprofile_sock", "sock");
        let config_path = temp_path("autoprofile_cfg", "toml");
        let state = Arc::new(RwLock::new(DaemonState::new(
            AppConfig::default(),
            config_path.clone(),
        )));
        let (tx, rx) = watch::channel(false);
        let srv_state = Arc::clone(&state);
        let srv_sock = socket_path.clone();
        let handle = tokio::spawn(async move { run_ipc_server(srv_sock, srv_state, rx).await });

        for _ in 0..40 {
            if socket_path.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Subscribe to push events.
        let sub_stream = tokio::net::UnixStream::connect(&socket_path)
            .await
            .expect("connect subscriber");
        let (sub_read, mut sub_write) = sub_stream.into_split();
        let mut sub_line =
            serde_json::to_string(&IpcRequest::new(IpcCommand::SubscribeGui)).unwrap();
        sub_line.push('\n');
        sub_write.write_all(sub_line.as_bytes()).await.unwrap();

        let mut reader = tokio::io::BufReader::new(sub_read);
        let mut line = String::new();
        tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut line))
            .await
            .expect("initial status")
            .unwrap();

        // Reject invalid target profile.
        let bad_req = IpcRequest::new(IpcCommand::UpdateAutoProfileSettings {
            settings: AutoProfileSettings {
                enabled: true,
                rules: vec![AutoProfileRule {
                    app_matcher: "cs2".to_string(),
                    profile_name: "ghost".to_string(),
                    enabled: true,
                }],
            },
        });
        let bad_resp = dispatch_command(bad_req.command, &state).await;
        assert_eq!(bad_resp.result.unwrap_err().code, "invalid_config");

        // Accept valid rules via real Unix socket and verify push + 0600 persistence.
        let good_settings = AutoProfileSettings {
            enabled: true,
            rules: vec![AutoProfileRule {
                app_matcher: "  cs2  ".to_string(),
                profile_name: "gaming".to_string(),
                enabled: true,
            }],
        };
        let cmd_stream = tokio::net::UnixStream::connect(&socket_path)
            .await
            .expect("connect cmd");
        let (cmd_read, mut cmd_write) = cmd_stream.into_split();
        let mut req_json =
            serde_json::to_string(&IpcRequest::new(IpcCommand::UpdateAutoProfileSettings {
                settings: good_settings,
            }))
            .unwrap();
        req_json.push('\n');
        cmd_write.write_all(req_json.as_bytes()).await.unwrap();

        let mut cmd_reader = tokio::io::BufReader::new(cmd_read);
        let mut cmd_line = String::new();
        cmd_reader.read_line(&mut cmd_line).await.unwrap();
        let cmd_resp: IpcResponse = serde_json::from_str(&cmd_line).unwrap();
        assert!(matches!(cmd_resp.result, Ok(IpcPayload::Ack)));

        line.clear();
        tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut line))
            .await
            .expect("push status")
            .unwrap();
        let push_resp: IpcResponse = serde_json::from_str(&line).unwrap();
        match push_resp.result {
            Ok(IpcPayload::Status(status)) => {
                assert!(status.auto_profile.enabled);
                assert_eq!(status.auto_profile.rules.len(), 1);
                assert_eq!(status.auto_profile.rules[0].app_matcher, "cs2");
            }
            other => panic!("unexpected push: {other:?}"),
        }

        let mode = fs::metadata(&config_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let (reloaded, warn) = AppConfig::load_from_path(&config_path);
        assert!(warn.is_none());
        assert!(reloaded.auto_profile.enabled);
        assert_eq!(reloaded.auto_profile.rules[0].app_matcher, "cs2");

        drop(sub_write);
        drop(reader);
        let _ = tx.send(true);
        handle.await.unwrap().unwrap();
        let _ = fs::remove_file(&config_path);
    }

    #[tokio::test]
    async fn set_sync_lightsync_devices_disables_battery_reactive_persists_and_blocks_reactive_until_disabled()
     {
        let cfg_path = temp_path("sync_toggle", "toml");
        let mut cfg = AppConfig::default();
        if let Some(p) = cfg.profiles.get_mut("default") {
            p.headset.rgb.effect = RgbEffect::BatteryReactive;
            p.headset.rgb.battery_reactive = true;
            p.mouse.rgb = RgbConfig {
                enabled: true,
                effect: RgbEffect::Breathing,
                color_hex: "#FF2A54".into(),
                speed: 7,
                battery_reactive: false,
                brightness: 85,
                sync_zones: true,
                secondary_color_hex: None,
            };
        }
        let state = Arc::new(RwLock::new(DaemonState::new(cfg, cfg_path.clone())));

        let enable_resp = dispatch_command(
            IpcCommand::SetSyncLightsyncDevices {
                enabled: true,
                source_device: Some("g403".into()),
            },
            &state,
        )
        .await;
        assert_eq!(enable_resp.result, Ok(IpcPayload::Ack));

        {
            let guard = state.read().await;
            assert!(guard.status.sync_lightsync_devices);
            assert_eq!(guard.status.g733.rgb.effect, RgbEffect::Breathing);
            assert_eq!(guard.status.g733.rgb.color_hex, "#FF2A54");
            assert_eq!(guard.status.g733.rgb.speed, 7);
            assert_eq!(guard.status.g733.rgb.brightness, 85);
            assert!(!guard.status.g733.rgb.battery_reactive);
            assert_eq!(guard.status.g403.rgb, guard.status.g733.rgb);
            let prof = guard.config.profiles.get("default").unwrap();
            assert!(prof.sync_lightsync_devices);
            assert!(!prof.headset.rgb.battery_reactive);
        }

        // BatteryReactive must be blocked while cross-device sync is enabled.
        let blocked = dispatch_command(
            IpcCommand::SetRgb {
                device: "g733".into(),
                config: RgbConfig {
                    enabled: true,
                    effect: RgbEffect::BatteryReactive,
                    battery_reactive: true,
                    ..RgbConfig::default()
                },
            },
            &state,
        )
        .await;
        assert_eq!(blocked.result.unwrap_err().code, "unsupported");

        // Disabling cross-device sync restores independent control.
        let disable_resp = dispatch_command(
            IpcCommand::SetSyncLightsyncDevices {
                enabled: false,
                source_device: None,
            },
            &state,
        )
        .await;
        assert_eq!(disable_resp.result, Ok(IpcPayload::Ack));
        assert!(!state.read().await.status.sync_lightsync_devices);

        let (reloaded, warn) = AppConfig::load_from_path(&cfg_path);
        assert!(warn.is_none());
        assert!(!reloaded.profiles["default"].sync_lightsync_devices);
        assert_eq!(
            reloaded.profiles["default"].headset.rgb.color_hex,
            "#FF2A54"
        );
        let _ = fs::remove_file(&cfg_path);
    }
}
