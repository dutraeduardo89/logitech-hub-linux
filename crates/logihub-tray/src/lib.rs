//! System tray client for Logitech Hub Linux (`logihub-tray`).

mod tray;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use ksni::blocking::TrayMethods;
use logihub_core::ipc::{
    IpcCommand, IpcPayload, IpcRequest, default_socket_path, send_ipc_request, subscribe_ipc_events,
};

use crate::tray::{LogiHubTray, TrayState};

const RECONNECT_DELAY: Duration = Duration::from_secs(3);

fn fetch_profiles(socket_path: &Path) -> Vec<String> {
    match send_ipc_request(socket_path, &IpcRequest::new(IpcCommand::ListProfiles)) {
        Ok(p_resp) => match p_resp.result {
            Ok(IpcPayload::Profiles(list)) => list,
            _ => Vec::new(),
        },
        Err(_) => Vec::new(),
    }
}

fn fetch_tray_state(socket_path: &Path) -> TrayState {
    let status_resp = send_ipc_request(socket_path, &IpcRequest::new(IpcCommand::GetStatus));
    let Ok(resp) = status_resp else {
        return TrayState::default();
    };
    let Ok(IpcPayload::Status(status)) = resp.result else {
        return TrayState::default();
    };

    TrayState {
        daemon_online: true,
        status: *status,
        profiles: fetch_profiles(socket_path),
    }
}

/// Runs the `logihub-tray` StatusNotifierItem system tray until the user selects Quit.
pub fn run_tray() {
    let socket_path = default_socket_path();
    let running = Arc::new(AtomicBool::new(true));
    let initial_state = fetch_tray_state(&socket_path);

    let handle = match (LogiHubTray {
        state: initial_state,
        socket_path: socket_path.clone(),
        running: Arc::clone(&running),
    })
    .spawn()
    {
        Ok(h) => h,
        Err(err) => {
            eprintln!("failed to start system tray: {err}");
            std::process::exit(1);
        }
    };

    while running.load(Ordering::SeqCst) {
        let mut profiles = fetch_profiles(&socket_path);
        let sub_res = subscribe_ipc_events(&socket_path, |status| {
            if profiles.is_empty()
                || (!status.active_profile.is_empty()
                    && !profiles.iter().any(|p| p == &status.active_profile))
            {
                let refreshed = fetch_profiles(&socket_path);
                if !refreshed.is_empty() {
                    profiles = refreshed;
                }
            }
            let profs = profiles.clone();
            handle.update(|tray| {
                tray.state = TrayState {
                    daemon_online: true,
                    status,
                    profiles: profs,
                };
            });
            running.load(Ordering::SeqCst)
        });

        if !running.load(Ordering::SeqCst) {
            break;
        }
        // Reset to offline on both socket errors and clean EOF (daemon restart) before reconnecting.
        if sub_res.is_err() || sub_res.is_ok() {
            handle.update(|tray| {
                tray.state = TrayState::default();
            });
        }
        thread::sleep(RECONNECT_DELAY);
    }

    handle.shutdown();
}
