//! Event-driven USB (`udev` netlink) and `ratbagd` D-Bus hotplug monitors with debouncing.

use std::os::fd::AsRawFd;
use std::time::Duration;

use futures_util::stream::StreamExt;
use tokio::sync::{mpsc, watch};
use tracing::{debug, warn};
use zbus::{Connection, MatchRule, MessageStream};

/// Debounce window collapsing rapid kernel `udev` / `ratbagd` event bursts.
pub const HOTPLUG_DEBOUNCE: Duration = Duration::from_millis(200);

/// Hardware hotplug notification emitted by kernel `udev` or `ratbagd` D-Bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotplugEvent {
    /// A Logitech (`046d`) `hidraw` device was added, removed, bound, or unbound.
    UsbChanged,
    /// `ratbagd` reported a change in its managed mouse devices.
    MouseChanged,
}

/// Kernel `udev` event action filtered for hotplug topology changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UdevAction {
    Add,
    Remove,
    Bind,
    Unbind,
    #[default]
    Other,
}

/// Extracted metadata from a `udev` event used for pure Logitech `046d` filtering.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UdevEventInfo<'a> {
    pub subsystem: Option<&'a str>,
    pub action: UdevAction,
    pub id_vendor_id: Option<&'a str>,
    pub sys_id_vendor: Option<&'a str>,
    pub hid_id: Option<&'a str>,
    pub product: Option<&'a str>,
    pub devpath: Option<&'a str>,
}

/// Returns `true` only when `info` represents a Logitech (`046d`) `hidraw` add/remove/bind/unbind.
pub fn is_relevant_logitech_udev_event(info: &UdevEventInfo<'_>) -> bool {
    if info.subsystem != Some("hidraw") {
        return false;
    }

    if !matches!(
        info.action,
        UdevAction::Add | UdevAction::Remove | UdevAction::Bind | UdevAction::Unbind
    ) {
        return false;
    }

    let vendor_eq = |val: Option<&str>| val.is_some_and(|v| v.trim().eq_ignore_ascii_case("046d"));

    vendor_eq(info.id_vendor_id)
        || vendor_eq(info.sys_id_vendor)
        || info
            .hid_id
            .is_some_and(|h| h.to_ascii_uppercase().contains(":0000046D:"))
        || info.product.is_some_and(|p| {
            let lower = p.to_ascii_lowercase();
            lower.starts_with("46d/") || lower.starts_with("046d/")
        })
        || info.devpath.is_some_and(|d| {
            let upper = d.to_ascii_uppercase();
            upper.contains(":046D:") || upper.contains("/046D:")
        })
}

/// Spawns a blocking `udev` netlink monitor thread watching `hidraw` for Logitech (`046d`).
pub fn spawn_udev_monitor(tx: mpsc::Sender<HotplugEvent>, shutdown: watch::Receiver<bool>) {
    std::thread::Builder::new()
        .name("logihub-udev".to_string())
        .spawn(move || {
            let socket = match udev::MonitorBuilder::new()
                .and_then(|b| b.match_subsystem("hidraw"))
                .and_then(|b| b.listen())
            {
                Ok(s) => s,
                Err(err) => {
                    warn!(error = %err, "failed to start udev hidraw hotplug monitor");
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
                if ready == 0 || (pollfd.revents & libc::POLLIN) == 0 {
                    continue;
                }

                for event in socket.iter() {
                    let action = match event.event_type() {
                        udev::EventType::Add => UdevAction::Add,
                        udev::EventType::Remove => UdevAction::Remove,
                        udev::EventType::Bind => UdevAction::Bind,
                        udev::EventType::Unbind => UdevAction::Unbind,
                        _ => UdevAction::Other,
                    };

                    let dev = event.device();
                    let usb_parent = dev
                        .parent_with_subsystem_devtype("usb", "usb_device")
                        .ok()
                        .flatten();
                    let id_vendor_id = dev
                        .property_value("ID_VENDOR_ID")
                        .or_else(|| {
                            usb_parent
                                .as_ref()
                                .and_then(|p| p.property_value("ID_VENDOR_ID"))
                        })
                        .and_then(|v| v.to_str());
                    let sys_id_vendor = dev
                        .attribute_value("idVendor")
                        .or_else(|| {
                            usb_parent
                                .as_ref()
                                .and_then(|p| p.attribute_value("idVendor"))
                        })
                        .and_then(|v| v.to_str());
                    let hid_id = dev.property_value("HID_ID").and_then(|v| v.to_str());
                    let product = dev.property_value("PRODUCT").and_then(|v| v.to_str());
                    let devpath = dev.devpath().to_str();
                    let subsystem = event
                        .subsystem()
                        .or_else(|| dev.subsystem())
                        .and_then(|s| s.to_str());

                    let info = UdevEventInfo {
                        subsystem,
                        action,
                        id_vendor_id,
                        sys_id_vendor,
                        hid_id,
                        product,
                        devpath,
                    };

                    if is_relevant_logitech_udev_event(&info) {
                        debug!(?info, "udev Logitech hidraw event");
                        if tx.blocking_send(HotplugEvent::UsbChanged).is_err() {
                            return;
                        }
                    }
                }
            }
        })
        .ok();
}

/// Collapses bursts of hotplug events within `debounce_window` into one emission per kind.
pub async fn run_hotplug_debouncer(
    mut raw_rx: mpsc::Receiver<HotplugEvent>,
    out_tx: mpsc::Sender<HotplugEvent>,
    debounce_window: Duration,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut pending_usb = false;
    let mut pending_mouse = false;
    let mut timer_active = false;
    let timer = tokio::time::sleep(debounce_window);
    tokio::pin!(timer);

    loop {
        tokio::select! {
            biased;
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
            _ = &mut timer, if timer_active => {
                timer_active = false;
                if pending_usb {
                    pending_usb = false;
                    if out_tx.send(HotplugEvent::UsbChanged).await.is_err() {
                        break;
                    }
                }
                if pending_mouse {
                    pending_mouse = false;
                    if out_tx.send(HotplugEvent::MouseChanged).await.is_err() {
                        break;
                    }
                }
            }
            event = raw_rx.recv() => {
                match event {
                    Some(HotplugEvent::UsbChanged) => {
                        pending_usb = true;
                        timer.as_mut().reset(tokio::time::Instant::now() + debounce_window);
                        timer_active = true;
                    }
                    Some(HotplugEvent::MouseChanged) => {
                        pending_mouse = true;
                        timer.as_mut().reset(tokio::time::Instant::now() + debounce_window);
                        timer_active = true;
                    }
                    None => break,
                }
            }
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::sleep;

    #[test]
    fn udev_filter_accepts_logitech_hidraw_and_ignores_other_vendors() {
        let base = UdevEventInfo {
            subsystem: Some("hidraw"),
            action: UdevAction::Add,
            ..Default::default()
        };

        for action in [
            UdevAction::Add,
            UdevAction::Remove,
            UdevAction::Bind,
            UdevAction::Unbind,
        ] {
            assert!(is_relevant_logitech_udev_event(&UdevEventInfo {
                action,
                id_vendor_id: Some("046d"),
                ..base.clone()
            }));
        }

        assert!(is_relevant_logitech_udev_event(&UdevEventInfo {
            action: UdevAction::Remove,
            sys_id_vendor: Some("046D"),
            ..base.clone()
        }));
        assert!(is_relevant_logitech_udev_event(&UdevEventInfo {
            action: UdevAction::Remove,
            hid_id: Some("0003:0000046d:00000ab5"),
            ..base.clone()
        }));
        assert!(is_relevant_logitech_udev_event(&UdevEventInfo {
            action: UdevAction::Add,
            product: Some("46d/ab5/111"),
            ..base.clone()
        }));
        assert!(is_relevant_logitech_udev_event(&UdevEventInfo {
            action: UdevAction::Remove,
            devpath: Some(
                "/devices/pci0000:00/0000:00:14.0/usb1/1-2/1-2:1.3/0003:046D:0AB5.0004/hidraw/hidraw2"
            ),
            ..base.clone()
        }));

        // Other vendors must be ignored even on hidraw add/remove.
        assert!(!is_relevant_logitech_udev_event(&UdevEventInfo {
            id_vendor_id: Some("1532"),
            ..base.clone()
        }));
        assert!(!is_relevant_logitech_udev_event(&UdevEventInfo {
            hid_id: Some("0003:0000046E:00001234"),
            ..base.clone()
        }));
        assert!(!is_relevant_logitech_udev_event(&base));

        // Non-relevant actions and non-hidraw subsystems must be ignored.
        assert!(!is_relevant_logitech_udev_event(&UdevEventInfo {
            action: UdevAction::Other,
            id_vendor_id: Some("046d"),
            ..base.clone()
        }));
        assert!(!is_relevant_logitech_udev_event(&UdevEventInfo {
            subsystem: Some("usb"),
            action: UdevAction::Add,
            id_vendor_id: Some("046d"),
            ..Default::default()
        }));
    }

    #[tokio::test]
    async fn hotplug_debouncer_collapses_burst_into_single_event() {
        let (raw_tx, raw_rx) = mpsc::channel(16);
        let (out_tx, mut out_rx) = mpsc::channel(16);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let debounce = Duration::from_millis(30);

        let task = tokio::spawn(run_hotplug_debouncer(raw_rx, out_tx, debounce, shutdown_rx));

        for _ in 0..5 {
            raw_tx.send(HotplugEvent::UsbChanged).await.unwrap();
            sleep(Duration::from_millis(5)).await;
        }
        assert!(
            out_rx.try_recv().is_err(),
            "debouncer must wait for burst to settle"
        );

        let first = tokio::time::timeout(Duration::from_millis(500), out_rx.recv())
            .await
            .expect("debouncer timed out")
            .expect("debouncer channel closed");
        assert_eq!(first, HotplugEvent::UsbChanged);
        sleep(Duration::from_millis(40)).await;
        assert!(
            out_rx.try_recv().is_err(),
            "expected only a single debounced emission"
        );

        shutdown_tx.send(true).unwrap();
        task.await.unwrap();
    }
}
