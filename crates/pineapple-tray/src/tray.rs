//! StatusNotifierItem (`ksni`) tray implementation and status formatting helpers.

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ksni::menu::{CheckmarkItem, StandardItem, SubMenu};
use ksni::{MenuItem, Tray};
use pineapple_core::ipc::{IpcCommand, IpcRequest, send_ipc_request};
use pineapple_core::models::{ChargingState, DeviceStatus, RgbConfig, RgbEffect};

/// Snapshot of daemon and device state rendered by the tray menu.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrayState {
    /// Whether `pineapple-daemon` is reachable over IPC.
    pub daemon_online: bool,
    /// Latest device status from `pineapple-daemon`.
    pub status: DeviceStatus,
    /// Available profile names from `pineapple-daemon`.
    pub profiles: Vec<String>,
}

/// Formats the compact tray label (e.g. `82%`, `82%+`, `100%`, `--`).
pub fn format_tray_label(state: &TrayState) -> String {
    if !state.daemon_online || !state.status.g733.connected {
        return "--".to_string();
    }
    let Some(pct) = state.status.g733.battery.percentage else {
        return "--".to_string();
    };
    match state.status.g733.battery.charging {
        ChargingState::Charging => format!("{pct}%+"),
        _ => format!("{pct}%"),
    }
}

/// Formats the G733 status line for the tray menu.
pub fn format_g733_line(state: &TrayState) -> String {
    if !state.daemon_online {
        return "Daemon: Offline (reconnecting...)".to_string();
    }
    let g733 = &state.status.g733;
    if !g733.connected {
        return "G733: Offline".to_string();
    }
    let pct = g733
        .battery
        .percentage
        .map_or_else(|| "n/a".to_string(), |p| format!("{p}%"));
    let charging = match g733.battery.charging {
        ChargingState::Discharging => "Discharging",
        ChargingState::Charging => "Charging",
        ChargingState::Full => "Full",
        ChargingState::Unknown => "Unknown",
    };
    if let Some(mins) = g733.battery.estimated_minutes {
        let hours = mins / 60;
        let rem_mins = mins % 60;
        let suffix = if g733.battery.charging == ChargingState::Charging {
            "to full"
        } else {
            "left"
        };
        if hours > 0 {
            format!("G733: {pct} ({charging}) • ~{hours}h {rem_mins}m {suffix}")
        } else {
            format!("G733: {pct} ({charging}) • ~{rem_mins}m {suffix}")
        }
    } else {
        format!("G733: {pct} ({charging})")
    }
}

/// Formats the G403 HERO status line for the tray menu.
pub fn format_g403_line(state: &TrayState) -> String {
    if !state.daemon_online || !state.status.g403.connected {
        return "G403 HERO: Offline".to_string();
    }
    let dpi = state
        .status
        .g403
        .active_dpi
        .map_or_else(|| "n/a".to_string(), |d| format!("{d} DPI"));
    let rate = state
        .status
        .g403
        .polling_rate_hz
        .map_or_else(|| "n/a".to_string(), |r| format!("{r} Hz"));
    format!("G403 HERO: {dpi} • {rate}")
}

/// Chooses an appropriate freedesktop icon name for the current G733 battery state.
pub fn tray_icon_name(state: &TrayState) -> &'static str {
    if !state.daemon_online || !state.status.g733.connected {
        return "audio-headset";
    }
    match (
        state.status.g733.battery.charging,
        state.status.g733.battery.percentage,
    ) {
        (ChargingState::Full, _) => "battery-full-charged",
        (ChargingState::Charging, _) => "battery-good-charging",
        (_, Some(p)) if p <= 10 => "battery-caution",
        (_, Some(p)) if p <= 25 => "battery-low",
        (_, Some(p)) if p <= 70 => "battery-good",
        (_, Some(_)) => "battery-full",
        _ => "audio-headset",
    }
}

/// `ksni` StatusNotifierItem tray handle.
pub struct PineappleTray {
    /// Current state snapshot.
    pub state: TrayState,
    /// Daemon Unix socket path.
    pub socket_path: PathBuf,
    /// Shutdown signal shared with the polling loop.
    pub running: Arc<AtomicBool>,
}

impl Tray for PineappleTray {
    fn id(&self) -> String {
        "logitech-hub-linux".to_string()
    }

    fn title(&self) -> String {
        format!("Logitech Hub Linux ({})", format_tray_label(&self.state))
    }

    fn icon_name(&self) -> String {
        tray_icon_name(&self.state).to_string()
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let profile_items: Vec<MenuItem<Self>> = self
            .state
            .profiles
            .iter()
            .map(|name| {
                let target = name.clone();
                let checked = self.state.status.active_profile == *name;
                CheckmarkItem {
                    label: name.clone(),
                    checked,
                    activate: Box::new(move |this: &mut Self| {
                        let req = IpcRequest::new(IpcCommand::LoadProfile {
                            name: target.clone(),
                        });
                        if send_ipc_request(&this.socket_path, &req).is_ok() {
                            this.state.status.active_profile = target.clone();
                        }
                    }),
                    ..Default::default()
                }
                .into()
            })
            .collect();

        let led_submenu = SubMenu {
            label: "Lighting".to_string(),
            submenu: vec![
                StandardItem {
                    label: "LEDs Off".to_string(),
                    activate: Box::new(|this: &mut Self| {
                        let off = RgbConfig {
                            enabled: false,
                            effect: RgbEffect::Off,
                            ..RgbConfig::default()
                        };
                        for dev in ["g733", "g403"] {
                            let req = IpcRequest::new(IpcCommand::SetRgb {
                                device: dev.to_string(),
                                config: off.clone(),
                            });
                            let _ = send_ipc_request(&this.socket_path, &req);
                        }
                    }),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: "Battery Reactive".to_string(),
                    activate: Box::new(|this: &mut Self| {
                        let reactive = RgbConfig {
                            enabled: true,
                            effect: RgbEffect::BatteryReactive,
                            battery_reactive: true,
                            ..RgbConfig::default()
                        };
                        let req = IpcRequest::new(IpcCommand::SetRgb {
                            device: "g733".to_string(),
                            config: reactive,
                        });
                        let _ = send_ipc_request(&this.socket_path, &req);
                    }),
                    ..Default::default()
                }
                .into(),
            ],
            ..Default::default()
        };

        vec![
            StandardItem {
                label: format_g733_line(&self.state),
                enabled: false,
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: format_g403_line(&self.state),
                enabled: false,
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            SubMenu {
                label: format!("Profile ({})", self.state.status.active_profile),
                enabled: !profile_items.is_empty(),
                submenu: profile_items,
                ..Default::default()
            }
            .into(),
            led_submenu.into(),
            MenuItem::Separator,
            StandardItem {
                label: "Open Logitech Hub Linux".to_string(),
                activate: Box::new(|_this: &mut Self| {
                    launch_gui();
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Quit Tray".to_string(),
                activate: Box::new(|this: &mut Self| {
                    this.running.store(false, Ordering::SeqCst);
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}

fn launch_gui() {
    let sibling = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|dir| dir.join("logihub-gui")))
        .filter(|p| p.exists());

    let program = sibling.unwrap_or_else(|| PathBuf::from("logihub-gui"));
    let _ = Command::new(program).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;
    use pineapple_core::models::{BatteryState, G403State, G733State};

    #[test]
    fn label_and_lines_handle_offline_and_online_states() {
        let offline = TrayState::default();
        assert_eq!(format_tray_label(&offline), "--");
        assert_eq!(
            format_g733_line(&offline),
            "Daemon: Offline (reconnecting...)"
        );
        assert_eq!(format_g403_line(&offline), "G403 HERO: Offline");

        let online = TrayState {
            daemon_online: true,
            status: DeviceStatus {
                g733: G733State {
                    connected: true,
                    battery: BatteryState {
                        voltage_mv: Some(4011),
                        percentage: Some(82),
                        charging: ChargingState::Discharging,
                        estimated_minutes: Some(840),
                    },
                    ..Default::default()
                },
                g403: G403State {
                    connected: true,
                    active_dpi: Some(800),
                    polling_rate_hz: Some(1000),
                    ..Default::default()
                },
                active_profile: "default".to_string(),
                ..Default::default()
            },
            profiles: vec!["default".to_string(), "gaming".to_string()],
        };

        assert_eq!(format_tray_label(&online), "82%");
        assert_eq!(
            format_g733_line(&online),
            "G733: 82% (Discharging) • ~14h 0m left"
        );
        assert_eq!(format_g403_line(&online), "G403 HERO: 800 DPI • 1000 Hz");
        assert_eq!(tray_icon_name(&online), "battery-full");
    }

    #[test]
    fn charging_label_appends_plus() {
        let state = TrayState {
            daemon_online: true,
            status: DeviceStatus {
                g733: G733State {
                    connected: true,
                    battery: BatteryState {
                        percentage: Some(55),
                        charging: ChargingState::Charging,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(format_tray_label(&state), "55%+");
        assert_eq!(tray_icon_name(&state), "battery-good-charging");
    }
}
