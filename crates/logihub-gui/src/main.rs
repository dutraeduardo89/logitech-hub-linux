//! Authentic Logitech G HUB-inspired Desktop GUI (`logihub-gui`) powered by Tauri v2.
//!
//! Connects directly to `logihub daemon` over the local Unix Domain Socket for
//! zero-delay push updates and exits completely (0 MB RAM) when the window closes.

mod helpers;
mod single_instance;

use std::path::{Path, PathBuf};
use std::time::Duration;

use logihub_core::config::{default_config_path, write_atomic_secure};
use logihub_core::ipc::{
    IpcCommand, IpcPayload, IpcRequest, default_socket_path, send_ipc_request,
    subscribe_ipc_gui_events,
};
use logihub_core::models::{AutoProfileSettings, DeviceStatus};
use serde::Serialize;
use tauri::{Emitter, Manager};

#[derive(Debug, Clone, Serialize)]
struct SnapshotDto {
    daemon_online: bool,
    status: DeviceStatus,
    profiles: Vec<String>,
    error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct AppInfoDto {
    version: String,
    socket_path: String,
    config_path: String,
}

#[derive(Debug, Clone, Serialize)]
struct ExportConfigResult {
    path: String,
    toml: String,
}

fn fetch_snapshot_blocking(socket_path: &Path) -> SnapshotDto {
    let status_resp = match send_ipc_request(socket_path, &IpcRequest::new(IpcCommand::GetStatus)) {
        Ok(resp) => resp,
        Err(err) => {
            return SnapshotDto {
                daemon_online: false,
                status: DeviceStatus::default(),
                profiles: Vec::new(),
                error: Some(err.to_string()),
            };
        }
    };

    let status = match status_resp.result {
        Ok(IpcPayload::Status(s)) => *s,
        Ok(_) => {
            return SnapshotDto {
                daemon_online: false,
                status: DeviceStatus::default(),
                profiles: Vec::new(),
                error: Some("unexpected IPC response for GetStatus".to_string()),
            };
        }
        Err(err) => {
            return SnapshotDto {
                daemon_online: false,
                status: DeviceStatus::default(),
                profiles: Vec::new(),
                error: Some(format!("[{}] {}", err.code, err.message)),
            };
        }
    };

    let profiles = match send_ipc_request(socket_path, &IpcRequest::new(IpcCommand::ListProfiles)) {
        Ok(resp) => match resp.result {
            Ok(IpcPayload::Profiles(list)) => list,
            _ => Vec::new(),
        },
        Err(_) => Vec::new(),
    };

    SnapshotDto {
        daemon_online: true,
        status,
        profiles,
        error: None,
    }
}

#[tauri::command]
async fn get_snapshot() -> SnapshotDto {
    tokio::task::spawn_blocking(move || fetch_snapshot_blocking(&default_socket_path()))
        .await
        .unwrap_or_else(|e| SnapshotDto {
            daemon_online: false,
            status: DeviceStatus::default(),
            profiles: Vec::new(),
            error: Some(format!("snapshot task failed: {e}")),
        })
}

#[tauri::command]
async fn dispatch_ipc(command: IpcCommand) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        let socket = default_socket_path();
        let resp =
            send_ipc_request(&socket, &IpcRequest::new(command)).map_err(|e| e.to_string())?;
        match resp.result {
            Ok(IpcPayload::Ack) => Ok("Applied".to_string()),
            Ok(IpcPayload::Pong) => Ok("Pong".to_string()),
            Ok(IpcPayload::ProfileToml(toml)) | Ok(IpcPayload::ConfigToml(toml)) => Ok(toml),
            Ok(_) => Ok("Updated".to_string()),
            Err(err) => Err(format!("[{}] {}", err.code, err.message)),
        }
    })
    .await
    .map_err(|e| format!("IPC task failed: {e}"))?
}

#[tauri::command]
async fn export_profile_to_file(name: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        let socket = default_socket_path();
        let resp = send_ipc_request(
            &socket,
            &IpcRequest::new(IpcCommand::ExportProfile { name: name.clone() }),
        )
        .map_err(|e| e.to_string())?;
        let toml_data = match resp.result {
            Ok(IpcPayload::ProfileToml(t)) => t,
            Ok(_) => return Err("unexpected IPC payload for export".to_string()),
            Err(err) => return Err(format!("[{}] {}", err.code, err.message)),
        };
        let dir = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".local/share/logitech-hub-linux/exports");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let out_path = dir.join(format!("{name}.toml"));
        std::fs::write(&out_path, toml_data).map_err(|e| e.to_string())?;
        Ok(format!("Exported '{name}' to {}", out_path.display()))
    })
    .await
    .map_err(|e| format!("export task failed: {e}"))?
}

#[tauri::command]
async fn import_profile_from_file(path: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        let toml_data =
            std::fs::read_to_string(&path).map_err(|e| format!("failed to read {path}: {e}"))?;
        let socket = default_socket_path();
        let resp = send_ipc_request(
            &socket,
            &IpcRequest::new(IpcCommand::ImportProfile { toml_data }),
        )
        .map_err(|e| e.to_string())?;
        match resp.result {
            Ok(IpcPayload::Ack) => Ok(format!("Imported profile from {path}")),
            Ok(_) => Ok("Imported profile".to_string()),
            Err(err) => Err(format!("[{}] {}", err.code, err.message)),
        }
    })
    .await
    .map_err(|e| format!("import task failed: {e}"))?
}

#[tauri::command]
async fn get_app_info() -> AppInfoDto {
    AppInfoDto {
        version: env!("CARGO_PKG_VERSION").to_string(),
        socket_path: default_socket_path().display().to_string(),
        config_path: default_config_path().display().to_string(),
    }
}

#[tauri::command]
async fn export_config_toml() -> Result<ExportConfigResult, String> {
    tokio::task::spawn_blocking(move || {
        let socket = default_socket_path();
        let resp = send_ipc_request(&socket, &IpcRequest::new(IpcCommand::ExportConfig))
            .map_err(|e| e.to_string())?;
        let toml_data = match resp.result {
            Ok(IpcPayload::ConfigToml(t)) => t,
            Ok(_) => return Err("unexpected IPC payload for config export".to_string()),
            Err(err) => return Err(format!("[{}] {}", err.code, err.message)),
        };
        let dir = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".local/share/logitech-hub-linux/exports");
        let out_path = dir.join("config.toml");
        write_atomic_secure(&out_path, &toml_data).map_err(|e| e.to_string())?;
        Ok(ExportConfigResult {
            path: out_path.display().to_string(),
            toml: toml_data,
        })
    })
    .await
    .map_err(|e| format!("config export task failed: {e}"))?
}

#[tauri::command]
async fn import_config_toml(toml_data: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        let socket = default_socket_path();
        let resp = send_ipc_request(
            &socket,
            &IpcRequest::new(IpcCommand::ImportConfig { toml_data }),
        )
        .map_err(|e| e.to_string())?;
        match resp.result {
            Ok(IpcPayload::Ack) => Ok("Configuration validated, saved, and applied".to_string()),
            Ok(_) => Ok("Configuration imported".to_string()),
            Err(err) => Err(format!("[{}] {}", err.code, err.message)),
        }
    })
    .await
    .map_err(|e| format!("config import task failed: {e}"))?
}

#[tauri::command]
async fn import_config_from_file(path: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        let meta = std::fs::metadata(&path).map_err(|e| format!("failed to stat {path}: {e}"))?;
        if meta.len() > 1_048_576 {
            return Err("config.toml exceeds 1 MiB size limit".to_string());
        }
        let toml_data =
            std::fs::read_to_string(&path).map_err(|e| format!("failed to read {path}: {e}"))?;
        let socket = default_socket_path();
        let resp = send_ipc_request(
            &socket,
            &IpcRequest::new(IpcCommand::ImportConfig { toml_data }),
        )
        .map_err(|e| e.to_string())?;
        match resp.result {
            Ok(IpcPayload::Ack) => Ok(format!("Imported config.toml from {path}")),
            Ok(_) => Ok("Configuration imported".to_string()),
            Err(err) => Err(format!("[{}] {}", err.code, err.message)),
        }
    })
    .await
    .map_err(|e| format!("config import task failed: {e}"))?
}

#[tauri::command]
async fn get_startup_status() -> bool {
    tokio::task::spawn_blocking(|| {
        std::process::Command::new("systemctl")
            .args(["--user", "is-enabled", "logitech-hub-linux.service"])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    })
    .await
    .unwrap_or(false)
}

#[tauri::command]
async fn set_startup_enabled(enabled: bool) -> Result<bool, String> {
    tokio::task::spawn_blocking(move || {
        let action = if enabled { "enable" } else { "disable" };
        let output = std::process::Command::new("systemctl")
            .args(["--user", action, "logitech-hub-linux.service"])
            .output()
            .map_err(|e| format!("failed to invoke systemctl: {e}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!("systemctl --user {action} failed: {}", stderr.trim()));
        }

        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            let autostart_dir = home.join(".config/autostart");
            let tray_desktop = autostart_dir.join("logitech-hub-linux-tray.desktop");
            if enabled {
                let _ = std::fs::create_dir_all(&autostart_dir);
                let content = "[Desktop Entry]\nType=Application\nName=Logitech Hub Linux Tray\nExec=logihub tray\nIcon=logitech-hub-linux\nTerminal=false\nX-GNOME-Autostart-enabled=true\n";
                let _ = std::fs::write(&tray_desktop, content);
            } else {
                let _ = std::fs::remove_file(&tray_desktop);
            }
        }
        Ok(enabled)
    })
    .await
    .map_err(|e| format!("startup task failed: {e}"))?
}

/// Validates, persists (`0600`), and pushes updated Auto-Profile Switching rules to the daemon.
#[tauri::command]
async fn update_auto_profile_settings(settings: AutoProfileSettings) -> Result<String, String> {
    dispatch_ipc(IpcCommand::UpdateAutoProfileSettings { settings }).await
}

/// Enables or disables cross-device LIGHTSYNC RGB synchronization on the active profile.
#[tauri::command]
async fn set_sync_lightsync_devices(
    enabled: bool,
    source_device: Option<String>,
) -> Result<String, String> {
    dispatch_ipc(IpcCommand::SetSyncLightsyncDevices {
        enabled,
        source_device,
    })
    .await
}

fn focus_main_window(app: &tauri::AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    }
}

fn main() {
    let instance_guard = match single_instance::acquire(&single_instance::default_gui_socket_path())
    {
        Ok(single_instance::AcquireOutcome::Primary(guard)) => Some(guard),
        Ok(single_instance::AcquireOutcome::SecondaryNotified) => return,
        Err(err) => {
            eprintln!("warning: single-instance guard unavailable: {err}");
            None
        }
    };

    // SAFETY: Called at process start on the single main thread before spawning threads or initializing GTK/WebKit.
    for (key, value) in helpers::missing_webkit_env_defaults(|k| std::env::var_os(k).is_some()) {
        unsafe {
            std::env::set_var(key, value);
        }
    }

    let focus_listener =
        instance_guard
            .as_ref()
            .and_then(|guard| match guard.try_clone_listener() {
                Ok(listener) => Some(listener),
                Err(err) => {
                    eprintln!("warning: failed to clone single-instance listener: {err}");
                    None
                }
            });

    tauri::Builder::default()
        .setup(move |app| {
            if let Some(win) = app.get_webview_window("main")
                && let Ok(icon) =
                    tauri::image::Image::from_bytes(include_bytes!("../icons/128x128.png"))
            {
                let _ = win.set_icon(icon);
            }
            if let Some(listener) = focus_listener {
                let focus_handle = app.handle().clone();
                single_instance::spawn_focus_listener(listener, move || {
                    focus_main_window(&focus_handle);
                });
            }
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                let socket = default_socket_path();
                let mut was_disconnected = false;
                loop {
                    let _res = subscribe_ipc_gui_events(&socket, |status| {
                        if was_disconnected {
                            was_disconnected = false;
                            let _ = handle.emit("daemon-online", true);
                        }
                        let _ = handle.emit("device-status", &status);
                        true
                    });
                    was_disconnected = true;
                    let _ = handle.emit("daemon-online", false);
                    std::thread::sleep(Duration::from_secs(2));
                }
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { .. } = event {
                window.app_handle().exit(0);
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_snapshot,
            dispatch_ipc,
            export_profile_to_file,
            import_profile_from_file,
            get_app_info,
            export_config_toml,
            import_config_toml,
            import_config_from_file,
            get_startup_status,
            set_startup_enabled,
            update_auto_profile_settings,
            set_sync_lightsync_devices
        ])
        .run(tauri::generate_context!())
        .expect("failed to run Logitech Hub Linux GUI");

    drop(instance_guard);
}
