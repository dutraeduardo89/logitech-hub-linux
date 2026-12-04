//! Desktop GUI client for Pineapple Hub powered by `iced`.

mod helpers;

use std::path::PathBuf;
use std::time::Duration;

use iced::widget::{
    Column, Space, button, column, container, horizontal_rule, pick_list, row, scrollable, slider,
    text, text_input,
};
use iced::{Alignment, Element, Length, Subscription, Task, Theme};
use pineapple_core::ipc::{
    IpcCommand, IpcPayload, IpcRequest, default_socket_path, send_ipc_request,
};
use pineapple_core::models::{ChargingState, DeviceStatus, RgbConfig, RgbEffect};

use crate::helpers::{
    RgbEffectOption, all_rgb_effects, format_remaining_time, parse_dpi_stages_csv,
};

const POLL_INTERVAL: Duration = Duration::from_secs(5);
const COLOR_PRESETS: &[(&str, &str)] = &[
    ("Cyan", "#00B4D8"),
    ("Amber", "#FFAA00"),
    ("Crimson", "#FF2A54"),
    ("Emerald", "#00E676"),
];
const TIMEOUT_OPTIONS: &[u8] = &[0, 5, 10, 15, 30, 60];
const POLLING_RATES: &[u16] = &[125, 250, 500, 1000];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    G733,
    G403,
    Profiles,
}

#[derive(Debug, Clone)]
struct DaemonSnapshot {
    daemon_online: bool,
    status: DeviceStatus,
    profiles: Vec<String>,
    error: Option<String>,
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
enum Message {
    SelectTab(Tab),
    RefreshNow,
    Tick,
    SnapshotLoaded(DaemonSnapshot),
    CommandDone(Result<String, String>),
    // G733 controls
    SidetoneChanged(u8),
    ApplySidetone,
    SetInactiveTimeout(u8),
    G733EffectChanged(RgbEffectOption),
    G733ColorChanged(String),
    G733SpeedChanged(u8),
    ApplyG733Led,
    // G403 controls
    SelectActiveDpi(u16),
    DpiStagesInputChanged(String),
    ApplyDpiStages,
    SetPollingRate(u16),
    SetOnboardProfile(u8),
    G403EffectChanged(RgbEffectOption),
    G403ColorChanged(String),
    G403SpeedChanged(u8),
    ApplyG403Led,
    // Profiles
    LoadProfile(String),
}

struct PineappleApp {
    socket_path: PathBuf,
    active_tab: Tab,
    daemon_online: bool,
    status: DeviceStatus,
    profiles: Vec<String>,
    banner: String,
    // G733 form state
    sidetone_input: u8,
    g733_rgb: RgbConfig,
    // G403 form state
    dpi_stages_input: String,
    g403_rgb: RgbConfig,
}

impl Default for PineappleApp {
    fn default() -> Self {
        Self {
            socket_path: default_socket_path(),
            active_tab: Tab::G733,
            daemon_online: false,
            status: DeviceStatus::default(),
            profiles: vec![
                "default".to_string(),
                "gaming".to_string(),
                "work".to_string(),
            ],
            banner: "Connecting to pineapple-daemon...".to_string(),
            sidetone_input: 20,
            g733_rgb: RgbConfig::default(),
            dpi_stages_input: "800, 1600, 3200".to_string(),
            g403_rgb: RgbConfig::default(),
        }
    }
}

impl PineappleApp {
    fn boot() -> (Self, Task<Message>) {
        let app = Self::default();
        let socket = app.socket_path.clone();
        (
            app,
            Task::perform(
                async move { fetch_snapshot(socket) },
                Message::SnapshotLoaded,
            ),
        )
    }

    fn theme(&self) -> Theme {
        Theme::Dark
    }

    fn subscription(&self) -> Subscription<Message> {
        iced::time::every(POLL_INTERVAL).map(|_| Message::Tick)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::SelectTab(tab) => {
                self.active_tab = tab;
                Task::none()
            }
            Message::RefreshNow | Message::Tick => {
                let socket = self.socket_path.clone();
                Task::perform(
                    async move { fetch_snapshot(socket) },
                    Message::SnapshotLoaded,
                )
            }
            Message::SnapshotLoaded(snap) => {
                let first_sync = !self.daemon_online && snap.daemon_online;
                self.daemon_online = snap.daemon_online;
                if snap.daemon_online {
                    self.status = snap.status;
                    if !snap.profiles.is_empty() {
                        self.profiles = snap.profiles;
                    }
                    if first_sync {
                        if let Some(st) = self.status.g733.sidetone {
                            self.sidetone_input = st;
                        }
                        self.g733_rgb = self.status.g733.rgb.clone();
                        self.g403_rgb = self.status.g403.rgb.clone();
                        if !self.status.g403.dpi_stages.is_empty() {
                            self.dpi_stages_input = self
                                .status
                                .g403
                                .dpi_stages
                                .iter()
                                .map(ToString::to_string)
                                .collect::<Vec<_>>()
                                .join(", ");
                        }
                        self.banner = "Connected to pineapple-daemon".to_string();
                    }
                } else if let Some(err) = snap.error {
                    self.banner = err;
                }
                Task::none()
            }
            Message::CommandDone(res) => {
                match res {
                    Ok(msg) => {
                        self.banner = msg;
                        let socket = self.socket_path.clone();
                        return Task::perform(
                            async move { fetch_snapshot(socket) },
                            Message::SnapshotLoaded,
                        );
                    }
                    Err(err) => {
                        self.banner = format!("Error: {err}");
                    }
                }
                Task::none()
            }
            Message::SidetoneChanged(val) => {
                self.sidetone_input = val;
                Task::none()
            }
            Message::ApplySidetone => self.run_ipc(
                IpcCommand::SetG733Sidetone {
                    level: self.sidetone_input,
                },
                format!("G733 sidetone set to {}%", self.sidetone_input),
            ),
            Message::SetInactiveTimeout(minutes) => self.run_ipc(
                IpcCommand::SetG733InactiveTimeout { minutes },
                if minutes == 0 {
                    "G733 inactive timeout disabled".to_string()
                } else {
                    format!("G733 inactive timeout set to {minutes} min")
                },
            ),
            Message::G733EffectChanged(opt) => {
                self.g733_rgb.effect = opt.0;
                self.g733_rgb.enabled = opt.0 != RgbEffect::Off;
                self.g733_rgb.battery_reactive = opt.0 == RgbEffect::BatteryReactive;
                Task::none()
            }
            Message::G733ColorChanged(hex) => {
                self.g733_rgb.color_hex = hex;
                Task::none()
            }
            Message::G733SpeedChanged(speed) => {
                self.g733_rgb.speed = speed;
                Task::none()
            }
            Message::ApplyG733Led => self.run_ipc(
                IpcCommand::SetRgb {
                    device: "g733".to_string(),
                    config: self.g733_rgb.clone(),
                },
                "Applied G733 LED settings".to_string(),
            ),
            Message::SelectActiveDpi(dpi) => {
                self.run_ipc(IpcCommand::SetG403Dpi { dpi }, format!("G403 DPI: {dpi}"))
            }
            Message::DpiStagesInputChanged(val) => {
                self.dpi_stages_input = val;
                Task::none()
            }
            Message::ApplyDpiStages => match parse_dpi_stages_csv(&self.dpi_stages_input) {
                Ok(stages) => self.run_ipc(
                    IpcCommand::SetG403DpiStages { stages },
                    "Updated G403 DPI stages".to_string(),
                ),
                Err(err) => {
                    self.banner = format!("Error: {err}");
                    Task::none()
                }
            },
            Message::SetPollingRate(rate_hz) => self.run_ipc(
                IpcCommand::SetG403PollingRate { rate_hz },
                format!("G403 polling rate: {rate_hz} Hz"),
            ),
            Message::SetOnboardProfile(index) => self.run_ipc(
                IpcCommand::SetG403Profile { index },
                format!("G403 onboard profile: {index}"),
            ),
            Message::G403EffectChanged(opt) => {
                self.g403_rgb.effect = opt.0;
                self.g403_rgb.enabled = opt.0 != RgbEffect::Off;
                self.g403_rgb.battery_reactive = opt.0 == RgbEffect::BatteryReactive;
                Task::none()
            }
            Message::G403ColorChanged(hex) => {
                self.g403_rgb.color_hex = hex;
                Task::none()
            }
            Message::G403SpeedChanged(speed) => {
                self.g403_rgb.speed = speed;
                Task::none()
            }
            Message::ApplyG403Led => self.run_ipc(
                IpcCommand::SetRgb {
                    device: "g403".to_string(),
                    config: self.g403_rgb.clone(),
                },
                "Applied G403 LED settings".to_string(),
            ),
            Message::LoadProfile(name) => self.run_ipc(
                IpcCommand::LoadProfile { name: name.clone() },
                format!("Loaded profile '{name}'"),
            ),
        }
    }

    fn run_ipc(&self, command: IpcCommand, success_msg: String) -> Task<Message> {
        let socket = self.socket_path.clone();
        Task::perform(
            async move {
                let resp = send_ipc_request(&socket, &IpcRequest::new(command))
                    .map_err(|err| err.to_string())?;
                match resp.result {
                    Ok(_) => Ok(success_msg),
                    Err(err) => Err(format!("[{}] {}", err.code, err.message)),
                }
            },
            Message::CommandDone,
        )
    }

    fn view(&self) -> Element<'_, Message> {
        let header = row![
            text("Pineapple Hub").size(24),
            Space::with_width(Length::Fill),
            text(if self.daemon_online {
                format!("Daemon: Online  |  Profile: {}", self.status.active_profile)
            } else {
                "Daemon: Offline".to_string()
            })
            .size(14),
            button("Refresh").on_press(Message::RefreshNow),
        ]
        .spacing(12)
        .align_y(Alignment::Center);

        let tabs = row![
            tab_button("G733 Headset", Tab::G733, self.active_tab),
            tab_button("G403 HERO", Tab::G403, self.active_tab),
            tab_button("Profiles & Status", Tab::Profiles, self.active_tab),
        ]
        .spacing(8);

        let body: Element<'_, Message> = match self.active_tab {
            Tab::G733 => self.view_g733(),
            Tab::G403 => self.view_g403(),
            Tab::Profiles => self.view_profiles(),
        };

        let footer = text(&self.banner).size(13);

        container(
            column![
                header,
                tabs,
                horizontal_rule(1),
                scrollable(body).height(Length::Fill),
                horizontal_rule(1),
                footer,
            ]
            .spacing(12)
            .padding(16),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    fn view_g733(&self) -> Element<'_, Message> {
        let g733 = &self.status.g733;
        let conn_label = if g733.connected {
            "Connected"
        } else {
            "Disconnected"
        };
        let pct_label = g733
            .battery
            .percentage
            .map_or_else(|| "n/a".to_string(), |p| format!("{p}%"));
        let mv_label = g733
            .battery
            .voltage_mv
            .map_or_else(|| "n/a".to_string(), |v| format!("{v} mV"));
        let charge_label = match g733.battery.charging {
            ChargingState::Discharging => "Discharging",
            ChargingState::Charging => "Charging",
            ChargingState::Full => "Full",
            ChargingState::Unknown => "Unknown",
        };
        let remaining = format_remaining_time(g733.battery.estimated_minutes);

        let telemetry = column![
            text("Logitech G733 LIGHTSPEED").size(20),
            text(format!("Status: {conn_label}")),
            text(format!(
                "Battery: {pct_label} ({mv_label}) — {charge_label}"
            )),
            text(format!("Estimated Runtime: {remaining}")),
        ]
        .spacing(6);

        let sidetone_row = row![
            text(format!("Sidetone: {}%", self.sidetone_input)).width(Length::Fixed(140.0)),
            slider(0..=100, self.sidetone_input, Message::SidetoneChanged)
                .width(Length::Fixed(240.0)),
            button("Apply").on_press(Message::ApplySidetone),
        ]
        .spacing(12)
        .align_y(Alignment::Center);

        let mut timeout_row =
            row![text("Auto-off Timeout:").width(Length::Fixed(140.0))].spacing(8);
        for &mins in TIMEOUT_OPTIONS {
            let label = if mins == 0 {
                "Off".to_string()
            } else {
                format!("{mins}m")
            };
            timeout_row =
                timeout_row.push(button(text(label)).on_press(Message::SetInactiveTimeout(mins)));
        }

        let led_section = rgb_editor(
            "Headset RGB Lighting",
            &self.g733_rgb,
            Message::G733EffectChanged,
            Message::G733ColorChanged,
            Message::G733SpeedChanged,
            Message::ApplyG733Led,
        );

        column![
            telemetry,
            horizontal_rule(1),
            text("Audio & Power").size(17),
            sidetone_row,
            timeout_row.align_y(Alignment::Center),
            horizontal_rule(1),
            led_section,
        ]
        .spacing(12)
        .into()
    }

    fn view_g403(&self) -> Element<'_, Message> {
        let g403 = &self.status.g403;
        let conn_label = if g403.connected {
            "Connected (ratbagd)"
        } else {
            "Disconnected"
        };
        let active_dpi = g403
            .active_dpi
            .map_or_else(|| "n/a".to_string(), |d| format!("{d} DPI"));
        let rate_label = g403
            .polling_rate_hz
            .map_or_else(|| "n/a".to_string(), |r| format!("{r} Hz"));

        let mut dpi_buttons = row![text("Active DPI:").width(Length::Fixed(140.0))].spacing(8);
        for &dpi in &g403.dpi_stages {
            let label = if g403.active_dpi == Some(dpi) {
                format!("[{dpi}]")
            } else {
                dpi.to_string()
            };
            dpi_buttons =
                dpi_buttons.push(button(text(label)).on_press(Message::SelectActiveDpi(dpi)));
        }

        let stages_row = row![
            text("DPI Stages (CSV):").width(Length::Fixed(140.0)),
            text_input("400, 800, 1600, 3200", &self.dpi_stages_input)
                .on_input(Message::DpiStagesInputChanged)
                .width(Length::Fixed(260.0)),
            button("Apply Stages").on_press(Message::ApplyDpiStages),
        ]
        .spacing(12)
        .align_y(Alignment::Center);

        let mut rate_row = row![text("Polling Rate:").width(Length::Fixed(140.0))].spacing(8);
        for &rate in POLLING_RATES {
            let label = if g403.polling_rate_hz == Some(rate) {
                format!("[{rate} Hz]")
            } else {
                format!("{rate} Hz")
            };
            rate_row = rate_row.push(button(text(label)).on_press(Message::SetPollingRate(rate)));
        }

        let mut profile_row = row![text("Onboard Profile:").width(Length::Fixed(140.0))].spacing(8);
        for idx in 0..=2u8 {
            let label = if g403.active_profile == Some(idx) {
                format!("[Slot {idx}]")
            } else {
                format!("Slot {idx}")
            };
            profile_row =
                profile_row.push(button(text(label)).on_press(Message::SetOnboardProfile(idx)));
        }

        let led_section = rgb_editor(
            "Mouse RGB Lighting",
            &self.g403_rgb,
            Message::G403EffectChanged,
            Message::G403ColorChanged,
            Message::G403SpeedChanged,
            Message::ApplyG403Led,
        );

        column![
            text("Logitech G403 HERO").size(20),
            text(format!("Status: {conn_label}")),
            text(format!(
                "Current: {active_dpi}  |  Polling Rate: {rate_label}"
            )),
            horizontal_rule(1),
            dpi_buttons.align_y(Alignment::Center),
            stages_row,
            rate_row.align_y(Alignment::Center),
            profile_row.align_y(Alignment::Center),
            horizontal_rule(1),
            led_section,
        ]
        .spacing(12)
        .into()
    }

    fn view_profiles(&self) -> Element<'_, Message> {
        let mut profile_buttons = row![].spacing(10);
        for name in &self.profiles {
            let label = if self.status.active_profile == *name {
                format!("{name} (active)")
            } else {
                name.clone()
            };
            profile_buttons = profile_buttons
                .push(button(text(label)).on_press(Message::LoadProfile(name.clone())));
        }

        let health = column![
            text("Backend Health").size(17),
            text(format!(
                "Daemon IPC: {}",
                if self.daemon_online {
                    "Online"
                } else {
                    "Offline"
                }
            )),
            text(format!(
                "G733 HID++: {}",
                if self.status.g733.connected {
                    "Connected"
                } else {
                    "Disconnected"
                }
            )),
            text(format!(
                "G403 ratbagd: {}",
                if self.status.g403.connected {
                    "Connected"
                } else {
                    "Disconnected"
                }
            )),
            text("LED Backends: Native HID++ (G733) & ratbagd (G403)"),
        ]
        .spacing(6);

        column![
            text("Profiles & System Status").size(20),
            text(format!("Active profile: {}", self.status.active_profile)),
            profile_buttons,
            row![button("Reload Status").on_press(Message::RefreshNow)],
            horizontal_rule(1),
            health,
        ]
        .spacing(12)
        .into()
    }
}

fn tab_button(label: &str, tab: Tab, current: Tab) -> Element<'_, Message> {
    let text_label = if tab == current {
        format!("[ {label} ]")
    } else {
        label.to_string()
    };
    button(text(text_label))
        .on_press(Message::SelectTab(tab))
        .into()
}

fn rgb_editor<'a>(
    title: &'a str,
    cfg: &'a RgbConfig,
    on_effect: fn(RgbEffectOption) -> Message,
    on_color: fn(String) -> Message,
    on_speed: fn(u8) -> Message,
    on_apply: Message,
) -> Column<'a, Message> {
    let effects = all_rgb_effects();
    let selected = Some(RgbEffectOption(cfg.effect));

    let mut presets = row![text("Presets:").width(Length::Fixed(140.0))].spacing(8);
    for &(name, hex) in COLOR_PRESETS {
        presets = presets.push(button(text(name)).on_press(on_color(hex.to_string())));
    }

    column![
        text(title).size(17),
        row![
            text("Effect:").width(Length::Fixed(140.0)),
            pick_list(effects, selected, on_effect).width(Length::Fixed(200.0)),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
        row![
            text("Hex Color:").width(Length::Fixed(140.0)),
            text_input("#00B4D8", &cfg.color_hex)
                .on_input(on_color)
                .width(Length::Fixed(140.0)),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
        presets.align_y(Alignment::Center),
        row![
            text(format!("Speed: {}", cfg.speed)).width(Length::Fixed(140.0)),
            slider(1..=10, cfg.speed, on_speed).width(Length::Fixed(200.0)),
            button("Apply LED").on_press(on_apply),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    ]
    .spacing(10)
}

fn fetch_snapshot(socket_path: PathBuf) -> DaemonSnapshot {
    let status_resp = match send_ipc_request(&socket_path, &IpcRequest::new(IpcCommand::GetStatus))
    {
        Ok(resp) => resp,
        Err(err) => {
            return DaemonSnapshot {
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
            return DaemonSnapshot {
                daemon_online: false,
                status: DeviceStatus::default(),
                profiles: Vec::new(),
                error: Some("unexpected IPC response for GetStatus".to_string()),
            };
        }
        Err(err) => {
            return DaemonSnapshot {
                daemon_online: false,
                status: DeviceStatus::default(),
                profiles: Vec::new(),
                error: Some(format!("[{}] {}", err.code, err.message)),
            };
        }
    };

    let profiles = match send_ipc_request(&socket_path, &IpcRequest::new(IpcCommand::ListProfiles))
    {
        Ok(resp) => match resp.result {
            Ok(IpcPayload::Profiles(list)) => list,
            _ => Vec::new(),
        },
        Err(_) => Vec::new(),
    };

    DaemonSnapshot {
        daemon_online: true,
        status,
        profiles,
        error: None,
    }
}

fn main() -> iced::Result {
    iced::application("Pineapple Hub", PineappleApp::update, PineappleApp::view)
        .subscription(PineappleApp::subscription)
        .theme(PineappleApp::theme)
        .window_size((860.0, 620.0))
        .run_with(PineappleApp::boot)
}
