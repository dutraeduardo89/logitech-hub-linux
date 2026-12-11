//! StatusNotifierItem (`ksni`) tray implementation and status formatting helpers.

use std::path::PathBuf;
use std::process::{self, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use ksni::menu::{CheckmarkItem, StandardItem, SubMenu};
use ksni::{MenuItem, ToolTip, Tray};
use logihub_core::ipc::{IpcCommand, IpcRequest, send_ipc_request};
use logihub_core::models::{ChargingState, DeviceStatus, RgbConfig, RgbEffect};

/// Snapshot of daemon and device state rendered by the tray menu.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrayState {
    /// Whether `logihub-daemon` is reachable over IPC.
    pub daemon_online: bool,
    /// Latest device status from `logihub-daemon`.
    pub status: DeviceStatus,
    /// Available profile names from `logihub-daemon`.
    pub profiles: Vec<String>,
}

/// Formats the compact tray label (e.g. `82%`, `82%+`, `100%`, `CHG`, `FULL`, `--`).
pub fn format_tray_label(state: &TrayState) -> String {
    if !state.daemon_online || !state.status.g733.connected {
        return "--".to_string();
    }
    let battery = &state.status.g733.battery;
    match battery.percentage {
        Some(pct) => {
            if battery.charging == ChargingState::Charging {
                format!("{pct}%+")
            } else {
                format!("{pct}%")
            }
        }
        None => match battery.charging {
            ChargingState::Charging => "CHG".to_string(),
            ChargingState::Full => "FULL".to_string(),
            _ => "--".to_string(),
        },
    }
}

/// Formats the G733 status line for the tray menu and tooltip.
pub fn format_g733_line(state: &TrayState) -> String {
    if !state.daemon_online {
        return "Daemon: Offline (reconnecting...)".to_string();
    }
    let g733 = &state.status.g733;
    if !g733.connected {
        return "G733: Offline".to_string();
    }
    let charging = match g733.battery.charging {
        ChargingState::Discharging => "Discharging",
        ChargingState::Charging => "Charging",
        ChargingState::Full => "Fully Charged",
        ChargingState::Unknown => "Unknown",
    };
    let base = match g733.battery.percentage {
        Some(pct) => format!("G733: {pct}% ({charging})"),
        None => format!("G733: {charging}"),
    };
    if let Some(mins) = if g733.battery.charging == ChargingState::Charging {
        g733.battery
            .estimated_charge_minutes
            .or(g733.battery.estimated_minutes)
    } else {
        g733.battery.estimated_minutes
    } {
        let hours = mins / 60;
        let rem_mins = mins % 60;
        let suffix = if g733.battery.charging == ChargingState::Charging {
            "to full"
        } else {
            "left"
        };
        if hours > 0 {
            format!("{base} • ~{hours}h {rem_mins}m {suffix}")
        } else {
            format!("{base} • ~{rem_mins}m {suffix}")
        }
    } else {
        base
    }
}

/// Formats the G403 HERO status line for the tray menu and tooltip.
pub fn format_g403_line(state: &TrayState) -> String {
    if !state.daemon_online || !state.status.g403.connected {
        return "G403 HERO: Offline".to_string();
    }
    let g403 = &state.status.g403;
    let mut parts = Vec::new();
    if let Some(dpi) = g403.active_dpi {
        parts.push(format!("{dpi} DPI"));
    }
    if let Some(rate) = g403.polling_rate_hz {
        parts.push(format!("{rate} Hz"));
    }
    if let Some(idx) = g403.active_profile {
        parts.push(format!("Slot {}", idx + 1));
    }
    let summary = if parts.is_empty() {
        "Connected".to_string()
    } else {
        parts.join(" • ")
    };
    format!("G403 HERO: {summary}")
}

/// Returns the active profile label, defaulting to `"default"` when empty.
pub fn active_profile_label(state: &TrayState) -> &str {
    if state.status.active_profile.is_empty() {
        "default"
    } else {
        &state.status.active_profile
    }
}

/// Formats the StatusNotifierItem tooltip title and multiline description.
pub fn format_tooltip(state: &TrayState) -> (String, String) {
    if !state.daemon_online {
        return (
            "Logitech Hub Linux".to_string(),
            "Daemon: Offline (reconnecting...)".to_string(),
        );
    }
    let title = format!("Logitech Hub Linux ({})", format_tray_label(state));
    let description = format!(
        "{}\n{}\nProfile: {}",
        format_g733_line(state),
        format_g403_line(state),
        active_profile_label(state),
    );
    (title, description)
}

/// Builds `(profile_name, is_active)` pairs for the profile selector menu.
pub fn build_profile_entries(state: &TrayState) -> Vec<(String, bool)> {
    state
        .profiles
        .iter()
        .map(|name| (name.clone(), name == &state.status.active_profile))
        .collect()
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
pub struct LogiHubTray {
    /// Current state snapshot.
    pub state: TrayState,
    /// Daemon Unix socket path.
    pub socket_path: PathBuf,
    /// Shutdown signal shared with the polling loop.
    pub running: Arc<AtomicBool>,
}

impl Tray for LogiHubTray {
    fn id(&self) -> String {
        "logitech-hub-linux".to_string()
    }

    fn title(&self) -> String {
        format!("Logitech Hub Linux ({})", format_tray_label(&self.state))
    }

    fn icon_name(&self) -> String {
        tray_icon_name(&self.state).to_string()
    }

    fn tool_tip(&self) -> ToolTip {
        let (title, description) = format_tooltip(&self.state);
        ToolTip {
            icon_name: tray_icon_name(&self.state).to_string(),
            title,
            description,
            ..Default::default()
        }
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let profile_items: Vec<MenuItem<Self>> = build_profile_entries(&self.state)
            .into_iter()
            .map(|(name, checked)| {
                let target = name.clone();
                CheckmarkItem {
                    label: name,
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

        let active_profile = active_profile_label(&self.state).to_string();
        let led_submenu = SubMenu {
            label: "Lighting".to_string(),
            enabled: self.state.daemon_online,
            submenu: vec![
                StandardItem {
                    label: "LEDs Off".to_string(),
                    enabled: self.state.daemon_online,
                    activate: Box::new(|this: &mut Self| {
                        let off = RgbConfig {
                            enabled: false,
                            effect: RgbEffect::Off,
                            ..RgbConfig::default()
                        };
                        let req = IpcRequest::new(IpcCommand::SetRgb {
                            device: "all".to_string(),
                            config: off,
                        });
                        let _ = send_ipc_request(&this.socket_path, &req);
                    }),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: "Restore Profile".to_string(),
                    enabled: self.state.daemon_online,
                    activate: Box::new(move |this: &mut Self| {
                        let req = IpcRequest::new(IpcCommand::LoadProfile {
                            name: active_profile.clone(),
                        });
                        let _ = send_ipc_request(&this.socket_path, &req);
                    }),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: "Battery Reactive".to_string(),
                    enabled: self.state.daemon_online,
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

        let profile_menu_label = if self.state.daemon_online {
            format!("Profile ({})", active_profile_label(&self.state))
        } else {
            "Profile (Offline)".to_string()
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
                label: profile_menu_label,
                enabled: self.state.daemon_online && !profile_items.is_empty(),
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
                    process::exit(0);
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}

/// Spawns `logihub-gui` off the tray thread; `logihub-gui` handles single-instance focus via its `0600` socket.
fn launch_gui() {
    thread::spawn(|| {
        let sibling = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|dir| dir.join("logihub-gui")))
            .filter(|p| p.exists());

        let program = sibling.unwrap_or_else(|| PathBuf::from("logihub-gui"));
        let _ = Command::new(program)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use logihub_core::models::{BatteryState, G403State, G733State};

    fn online_state() -> TrayState {
        TrayState {
            daemon_online: true,
            status: DeviceStatus {
                g733: G733State {
                    connected: true,
                    battery: BatteryState {
                        voltage_mv: Some(4011),
                        percentage: Some(82),
                        charging: ChargingState::Discharging,
                        estimated_minutes: Some(840),
                        estimated_charge_minutes: None,
                    },
                    ..Default::default()
                },
                g403: G403State {
                    connected: true,
                    active_dpi: Some(800),
                    polling_rate_hz: Some(1000),
                    active_profile: Some(1),
                    ..Default::default()
                },
                active_profile: "gaming".to_string(),
                ..Default::default()
            },
            profiles: vec!["default".to_string(), "gaming".to_string()],
        }
    }

    #[test]
    fn offline_daemon_formats_label_lines_and_tooltip() {
        let offline = TrayState::default();
        assert_eq!(format_tray_label(&offline), "--");
        assert_eq!(
            format_g733_line(&offline),
            "Daemon: Offline (reconnecting...)"
        );
        assert_eq!(format_g403_line(&offline), "G403 HERO: Offline");
        assert_eq!(tray_icon_name(&offline), "audio-headset");
        assert_eq!(
            format_tooltip(&offline),
            (
                "Logitech Hub Linux".to_string(),
                "Daemon: Offline (reconnecting...)".to_string(),
            )
        );
    }

    #[test]
    fn online_discharging_formats_lines_and_tooltip() {
        let online = online_state();
        assert_eq!(format_tray_label(&online), "82%");
        assert_eq!(
            format_g733_line(&online),
            "G733: 82% (Discharging) • ~14h 0m left"
        );
        assert_eq!(
            format_g403_line(&online),
            "G403 HERO: 800 DPI • 1000 Hz • Slot 2"
        );
        assert_eq!(tray_icon_name(&online), "battery-full");

        let (title, desc) = format_tooltip(&online);
        assert_eq!(title, "Logitech Hub Linux (82%)");
        assert_eq!(
            desc,
            "G733: 82% (Discharging) • ~14h 0m left\nG403 HERO: 800 DPI • 1000 Hz • Slot 2\nProfile: gaming"
        );
    }

    #[test]
    fn charging_and_fully_charged_states() {
        let mut charging = online_state();
        charging.status.g733.battery = BatteryState {
            percentage: Some(55),
            charging: ChargingState::Charging,
            estimated_minutes: Some(45),
            ..Default::default()
        };
        assert_eq!(format_tray_label(&charging), "55%+");
        assert_eq!(
            format_g733_line(&charging),
            "G733: 55% (Charging) • ~45m to full"
        );
        assert_eq!(tray_icon_name(&charging), "battery-good-charging");

        let mut full = online_state();
        full.status.g733.battery = BatteryState {
            percentage: Some(100),
            charging: ChargingState::Full,
            ..Default::default()
        };
        assert_eq!(format_tray_label(&full), "100%");
        assert_eq!(format_g733_line(&full), "G733: 100% (Fully Charged)");
        assert_eq!(tray_icon_name(&full), "battery-full-charged");
    }

    #[test]
    fn missing_live_percentage_never_shows_frozen_value() {
        let mut state = online_state();
        state.status.g733.battery = BatteryState {
            percentage: None,
            charging: ChargingState::Charging,
            ..Default::default()
        };
        assert_eq!(format_tray_label(&state), "CHG");
        assert_eq!(format_g733_line(&state), "G733: Charging");

        state.status.g733.battery.charging = ChargingState::Full;
        assert_eq!(format_tray_label(&state), "FULL");
        assert_eq!(format_g733_line(&state), "G733: Fully Charged");

        state.status.g733.battery.charging = ChargingState::Unknown;
        assert_eq!(format_tray_label(&state), "--");
        assert_eq!(format_g733_line(&state), "G733: Unknown");
    }

    #[test]
    fn g403_connected_without_telemetry_and_profile_entries() {
        let mut state = online_state();
        state.status.g403 = G403State {
            connected: true,
            ..Default::default()
        };
        assert_eq!(format_g403_line(&state), "G403 HERO: Connected");
        assert_eq!(
            build_profile_entries(&state),
            vec![("default".to_string(), false), ("gaming".to_string(), true),]
        );
    }

    #[test]
    fn tray_icon_thresholds_map_correctly() {
        let mut state = online_state();
        state.status.g733.battery.charging = ChargingState::Discharging;

        state.status.g733.battery.percentage = Some(10);
        assert_eq!(tray_icon_name(&state), "battery-caution");

        state.status.g733.battery.percentage = Some(25);
        assert_eq!(tray_icon_name(&state), "battery-low");

        state.status.g733.battery.percentage = Some(65);
        assert_eq!(tray_icon_name(&state), "battery-good");

        state.status.g733.battery.percentage = None;
        assert_eq!(tray_icon_name(&state), "audio-headset");
    }
}
