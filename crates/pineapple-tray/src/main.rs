//! System tray client for Pineapple Hub.

mod tray;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use ksni::blocking::TrayMethods;
use pineapple_core::ipc::{
    IpcCommand, IpcPayload, IpcRequest, default_socket_path, send_ipc_request,
};

use crate::tray::{PineappleTray, TrayState};

const POLL_INTERVAL: Duration = Duration::from_secs(10);

fn fetch_tray_state(socket_path: &Path) -> TrayState {
    let status_resp = send_ipc_request(socket_path, &IpcRequest::new(IpcCommand::GetStatus));
    let Ok(resp) = status_resp else {
        return TrayState::default();
    };
    let Ok(IpcPayload::Status(status)) = resp.result else {
        return TrayState::default();
    };

    let profiles = match send_ipc_request(socket_path, &IpcRequest::new(IpcCommand::ListProfiles)) {
        Ok(p_resp) => match p_resp.result {
            Ok(IpcPayload::Profiles(list)) => list,
            _ => Vec::new(),
        },
        Err(_) => Vec::new(),
    };

    TrayState {
        daemon_online: true,
        status: *status,
        profiles,
    }
}

fn main() {
    let socket_path = default_socket_path();
    let running = Arc::new(AtomicBool::new(true));
    let initial_state = fetch_tray_state(&socket_path);

    let handle = match (PineappleTray {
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
        thread::sleep(POLL_INTERVAL);
        if !running.load(Ordering::SeqCst) {
            break;
        }
        let next = fetch_tray_state(&socket_path);
        handle.update(|tray| {
            tray.state = next;
        });
    }

    handle.shutdown();
}
