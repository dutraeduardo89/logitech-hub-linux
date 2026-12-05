//! Event-driven USB (`udev`) and `ratbagd` D-Bus hotplug monitors.

use std::os::fd::AsRawFd;
use std::time::Duration;

use futures_util::stream::StreamExt;
use tokio::sync::{mpsc, watch};
use tracing::{debug, warn};
use zbus::{Connection, MatchRule, MessageStream};

/// Hardware hotplug notification emitted by kernel `udev` or `ratbagd` D-Bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotplugEvent {
    /// A Logitech (`046d`) USB or hidraw device was added or removed.
    UsbChanged,
    /// `ratbagd` reported a change in its managed mouse devices.
    MouseChanged,
}

/// Spawns a blocking `udev` netlink monitor thread watching `hidraw` and `usb` for `046d`.
pub fn spawn_udev_monitor(tx: mpsc::Sender<HotplugEvent>, shutdown: watch::Receiver<bool>) {
    std::thread::Builder::new()
        .name("logihub-udev".to_string())
        .spawn(move || {
            let socket = match udev::MonitorBuilder::new()
                .and_then(|b| b.match_subsystem("hidraw"))
                .and_then(|b| b.match_subsystem("usb"))
                .and_then(|b| b.listen())
            {
                Ok(s) => s,
                Err(err) => {
                    warn!(error = %err, "failed to start udev hotplug monitor");
                    return;
                }
            };

            let raw_fd = socket.as_raw_fd();
            let mut pollfd = libc::pollfd {
                fd: raw_fd,
                events: libc::POLLIN,
                revents: 0,
            };

            loop {
                if *shutdown.borrow() {
                    break;
                }
                let ready = unsafe { libc::poll(&mut pollfd, 1, 500) };
                if ready < 0 {
                    let err = std::io::Error::last_os_error();
                    if err.kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    warn!(error = %err, "udev poll error");
                    break;
                }
                if ready == 0 {
                    continue;
                }

                for event in socket.iter() {
                    let dev = event.device();
                    let is_logitech = dev
                        .property_value("ID_VENDOR_ID")
                        .and_then(|v| v.to_str())
                        .is_some_and(|v| v.eq_ignore_ascii_case("046d"))
                        || dev
                            .attribute_value("idVendor")
                            .and_then(|v| v.to_str())
                            .is_some_and(|v| v.eq_ignore_ascii_case("046d"))
                        || dev
                            .devpath()
                            .to_str()
                            .is_some_and(|p| p.to_ascii_uppercase().contains("046D"));

                    if is_logitech || event.subsystem().and_then(|s| s.to_str()) == Some("hidraw") {
                        debug!(event_type = ?event.event_type(), "udev Logitech event");
                        if tx.blocking_send(HotplugEvent::UsbChanged).is_err() {
                            return;
                        }
                    }
                }
            }
        })
        .ok();
}

/// Subscribes to `org.freedesktop.DBus.Properties.PropertiesChanged` on `ratbagd` Manager.
pub async fn run_ratbag_monitor(
    tx: mpsc::Sender<HotplugEvent>,
    mut shutdown: watch::Receiver<bool>,
) {
    let conn = match Connection::system().await {
        Ok(c) => c,
        Err(err) => {
            debug!(error = %err, "system D-Bus unavailable for ratbagd monitor");
            return;
        }
    };

    let rule = match MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.freedesktop.DBus.Properties")
        .and_then(|b| b.member("PropertiesChanged"))
        .and_then(|b| b.path("/org/freedesktop/ratbag1"))
    {
        Ok(r) => r.build(),
        Err(err) => {
            warn!(error = %err, "failed to build ratbagd D-Bus match rule");
            return;
        }
    };

    let mut stream = match MessageStream::for_match_rule(rule, &conn, Some(16)).await {
        Ok(s) => s,
        Err(err) => {
            debug!(error = %err, "failed to subscribe to ratbagd PropertiesChanged");
            tokio::time::sleep(Duration::from_secs(1)).await;
            return;
        }
    };

    loop {
        tokio::select! {
            msg = stream.next() => {
                match msg {
                    Some(Ok(_)) => {
                        debug!("ratbagd PropertiesChanged signal received");
                        if tx.send(HotplugEvent::MouseChanged).await.is_err() {
                            break;
                        }
                    }
                    Some(Err(err)) => {
                        debug!(error = %err, "ratbagd monitor stream error");
                    }
                    None => break,
                }
            }
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
        }
    }
}
