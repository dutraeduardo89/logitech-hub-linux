//! Authentic G HUB-inspired Desktop GUI for Logitech Hub Linux (`logihub-gui`).

mod helpers;
mod theme;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use iced::widget::{
    Column, Space, button, checkbox, column, container, horizontal_rule, pick_list, progress_bar,
    row, scrollable, slider, svg, text, text_input, vertical_rule,
};
use iced::{Alignment, Element, Length, Subscription, Task, Theme};
use pineapple_core::ipc::{
    IpcCommand, IpcPayload, IpcRequest, default_socket_path, send_ipc_request, subscribe_ipc_events,
};
use pineapple_core::models::{
    ChargingState, ConnectionKind, DetectedDevice, DeviceCategory, DeviceStatus,
    NotificationSettings, RgbConfig, RgbEffect,
};

use crate::helpers::{
    AudioNodeOption, RgbEffectOption, all_rgb_effects, button_action_options,
    format_remaining_time, parse_dpi_stages_csv,
};

const FALLBACK_POLL_INTERVAL: Duration = Duration::from_secs(15);
const COLOR_PRESETS: &[(&str, &str)] = &[
    ("Cyan", "#00B8FC"),
    ("Amber", "#FFAA00"),
    ("Crimson", "#FF2A54"),
    ("Emerald", "#00E676"),
];
const TIMEOUT_OPTIONS: &[u8] = &[0, 5, 10, 15, 30, 60];
const POLLING_RATES: &[u16] = &[125, 250, 500, 1000];
const MILESTONES: &[u8] = &[75, 50, 25, 10, 5];

const SVG_G733: &[u8] = include_bytes!("../../../assets/devices/g733.svg");
const SVG_G403: &[u8] = include_bytes!("../../../assets/devices/g403.svg");
const SVG_GENERIC_MOUSE: &[u8] = include_bytes!("../../../assets/devices/generic-mouse.svg");
const SVG_GENERIC_HEADSET: &[u8] = include_bytes!("../../../assets/devices/generic-headset.svg");
const SVG_GENERIC_KEYBOARD: &[u8] = include_bytes!("../../../assets/devices/generic-keyboard.svg");

#[derive(Debug, Clone, PartialEq, Eq)]
enum Screen {
    Home,
    Device {
        id: String,
        name: String,
        category: DeviceCategory,
        image_key: String,
    },
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RailSection {
    Lighting,
    Assignments,
    Sensitivity,
    Audio,
    Power,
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
    GoHome,
    OpenSettings,
    OpenDevice(DetectedDevice),
    SelectRail(RailSection),
    ToggleShowOffline(bool),
    RefreshNow,
    Tick,
    SnapshotLoaded(DaemonSnapshot),
    PushStatus(DeviceStatus),
    CommandDone(Result<String, String>),
    // G733 & Audio
    OutputVolumeChanged(u8),
    ApplyOutputVolume,
    ToggleOutputMute,
    InputVolumeChanged(u8),
    ApplyInputVolume,
    ToggleInputMute,
    SelectOutputDevice(AudioNodeOption),
    SelectInputDevice(AudioNodeOption),
    SidetoneChanged(u8),
    ApplySidetone,
    SetInactiveTimeout(u8),
    G733EffectChanged(RgbEffectOption),
    G733ColorChanged(String),
    G733SpeedChanged(u8),
    ApplyG733Led,
    // G403
    SelectActiveDpi(u16),
    DpiStagesInputChanged(String),
    ApplyDpiStages,
    SetPollingRate(u16),
    SetOnboardProfile(u8),
    AssignmentFilterChanged(String),
    ButtonDraftChanged(u8, String),
    ApplyButtonMapping(u8),
    G403EffectChanged(RgbEffectOption),
    G403ColorChanged(String),
    G403SpeedChanged(u8),
    ApplyG403Led,
    // Profiles & Notifications
    LoadProfile(String),
    ExportActiveProfile,
    ImportPathChanged(String),
    ImportProfileFromPath,
    ToggleNotifEnabled(bool),
    ToggleNotifFull(bool),
    ToggleNotifPower(bool),
    ToggleMilestone(u8, bool),
    SaveNotificationSettings,
}

struct LogitechHubApp {
    socket_path: PathBuf,
    screen: Screen,
    rail: RailSection,
    show_offline: bool,
    daemon_online: bool,
    status: DeviceStatus,
    profiles: Vec<String>,
    banner: String,
    // G733 & Audio form state
    output_vol_input: u8,
    input_vol_input: u8,
    sidetone_input: u8,
    g733_rgb: RgbConfig,
    // G403 form state
    dpi_stages_input: String,
    assignment_filter: String,
    button_drafts: BTreeMap<u8, String>,
    g403_rgb: RgbConfig,
    // Profiles & Notifications
    import_path_input: String,
    notif_draft: NotificationSettings,
}

impl Default for LogitechHubApp {
    fn default() -> Self {
        Self {
            socket_path: default_socket_path(),
            screen: Screen::Home,
            rail: RailSection::Lighting,
            show_offline: true,
            daemon_online: false,
            status: DeviceStatus::default(),
            profiles: vec![
                "default".to_string(),
                "gaming".to_string(),
                "work".to_string(),
            ],
            banner: "Connecting to logihub-daemon...".to_string(),
            output_vol_input: 50,
            input_vol_input: 100,
            sidetone_input: 20,
            g733_rgb: RgbConfig::default(),
            dpi_stages_input: "800, 1600, 3200".to_string(),
            assignment_filter: String::new(),
            button_drafts: BTreeMap::new(),
            g403_rgb: RgbConfig::default(),
            import_path_input: String::new(),
            notif_draft: NotificationSettings::default(),
        }
    }
}

impl LogitechHubApp {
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
        let fallback = iced::time::every(FALLBACK_POLL_INTERVAL).map(|_| Message::Tick);
        let push = Subscription::run(ipc_push_stream);
        Subscription::batch([fallback, push])
    }

    fn sync_drafts_from_status(&mut self) {
        if let Some(v) = self.status.audio.output_volume {
            self.output_vol_input = v;
        }
        if let Some(v) = self.status.audio.input_volume {
            self.input_vol_input = v;
        }
        if let Some(st) = self.status.g733.sidetone {
            self.sidetone_input = st;
        }
        self.g733_rgb = self.status.g733.rgb.clone();
        self.g403_rgb = self.status.g403.rgb.clone();
        self.notif_draft = self.status.notifications.clone();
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
        for btn in &self.status.g403.buttons {
            self.button_drafts
                .entry(btn.index)
                .or_insert_with(|| btn.action.clone());
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::GoHome => {
                self.screen = Screen::Home;
                Task::none()
            }
            Message::OpenSettings => {
                self.screen = Screen::Settings;
                Task::none()
            }
            Message::OpenDevice(dev) => {
                self.rail = match dev.category {
                    DeviceCategory::Mouse => RailSection::Sensitivity,
                    DeviceCategory::Headset => RailSection::Lighting,
                    _ => RailSection::Lighting,
                };
                self.screen = Screen::Device {
                    id: dev.id,
                    name: dev.name,
                    category: dev.category,
                    image_key: dev.image_key,
                };
                Task::none()
            }
            Message::SelectRail(rail) => {
                self.rail = rail;
                Task::none()
            }
            Message::ToggleShowOffline(show) => {
                self.show_offline = show;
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
                        self.sync_drafts_from_status();
                    }
                    self.banner =
                        format!("Connected • Active profile: {}", self.status.active_profile);
                } else {
                    self.banner = snap
                        .error
                        .unwrap_or_else(|| "logihub-daemon offline".to_string());
                }
                Task::none()
            }
            Message::PushStatus(status) => {
                let first_sync = !self.daemon_online;
                self.daemon_online = true;
                self.status = status;
                if first_sync {
                    self.sync_drafts_from_status();
                }
                Task::none()
            }
            Message::CommandDone(res) => {
                match res {
                    Ok(msg) => self.banner = msg,
                    Err(err) => self.banner = format!("Error: {err}"),
                }
                let socket = self.socket_path.clone();
                Task::perform(
                    async move { fetch_snapshot(socket) },
                    Message::SnapshotLoaded,
                )
            }
            // G733 & Audio
            Message::OutputVolumeChanged(v) => {
                self.output_vol_input = v;
                Task::none()
            }
            Message::ApplyOutputVolume => self.run_ipc(IpcCommand::SetOutputVolume {
                volume: self.output_vol_input,
            }),
            Message::ToggleOutputMute => {
                let muted = !self.status.audio.output_muted;
                self.run_ipc(IpcCommand::SetOutputMute { muted })
            }
            Message::InputVolumeChanged(v) => {
                self.input_vol_input = v;
                Task::none()
            }
            Message::ApplyInputVolume => self.run_ipc(IpcCommand::SetInputVolume {
                volume: self.input_vol_input,
            }),
            Message::ToggleInputMute => {
                let muted = !self.status.audio.input_muted;
                self.run_ipc(IpcCommand::SetInputMute { muted })
            }
            Message::SelectOutputDevice(node) => {
                self.run_ipc(IpcCommand::SetDefaultOutput { id: node.0.id })
            }
            Message::SelectInputDevice(node) => {
                self.run_ipc(IpcCommand::SetDefaultInput { id: node.0.id })
            }
            Message::SidetoneChanged(v) => {
                self.sidetone_input = v;
                Task::none()
            }
            Message::ApplySidetone => self.run_ipc(IpcCommand::SetG733Sidetone {
                level: self.sidetone_input,
            }),
            Message::SetInactiveTimeout(minutes) => {
                self.run_ipc(IpcCommand::SetG733InactiveTimeout { minutes })
            }
            Message::G733EffectChanged(opt) => {
                self.g733_rgb.effect = opt.0;
                self.g733_rgb.battery_reactive = opt.0 == RgbEffect::BatteryReactive;
                self.g733_rgb.enabled = opt.0 != RgbEffect::Off;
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
            Message::ApplyG733Led => self.run_ipc(IpcCommand::SetRgb {
                device: "g733".to_string(),
                config: self.g733_rgb.clone(),
            }),
            // G403
            Message::SelectActiveDpi(dpi) => self.run_ipc(IpcCommand::SetG403Dpi { dpi }),
            Message::DpiStagesInputChanged(s) => {
                self.dpi_stages_input = s;
                Task::none()
            }
            Message::ApplyDpiStages => match parse_dpi_stages_csv(&self.dpi_stages_input) {
                Ok(stages) => self.run_ipc(IpcCommand::SetG403DpiStages { stages }),
                Err(err) => {
                    self.banner = format!("Invalid DPI stages: {err}");
                    Task::none()
                }
            },
            Message::SetPollingRate(hz) => {
                self.run_ipc(IpcCommand::SetG403PollingRate { rate_hz: hz })
            }
            Message::SetOnboardProfile(index) => self.run_ipc(IpcCommand::SetG403Profile { index }),
            Message::AssignmentFilterChanged(s) => {
                self.assignment_filter = s;
                Task::none()
            }
            Message::ButtonDraftChanged(button, action) => {
                self.button_drafts.insert(button, action);
                Task::none()
            }
            Message::ApplyButtonMapping(button) => {
                let action = self
                    .button_drafts
                    .get(&button)
                    .cloned()
                    .unwrap_or_else(|| format!("button {}", button + 1));
                self.run_ipc(IpcCommand::SetG403Button {
                    index: button,
                    action,
                })
            }
            Message::G403EffectChanged(opt) => {
                self.g403_rgb.effect = opt.0;
                self.g403_rgb.battery_reactive = opt.0 == RgbEffect::BatteryReactive;
                self.g403_rgb.enabled = opt.0 != RgbEffect::Off;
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
            Message::ApplyG403Led => self.run_ipc(IpcCommand::SetRgb {
                device: "g403".to_string(),
                config: self.g403_rgb.clone(),
            }),
            // Profiles & Notifications
            Message::LoadProfile(name) => self.run_ipc(IpcCommand::LoadProfile { name }),
            Message::ExportActiveProfile => {
                let socket = self.socket_path.clone();
                let name = self.status.active_profile.clone();
                Task::perform(
                    async move { export_profile_to_disk(&socket, &name) },
                    Message::CommandDone,
                )
            }
            Message::ImportPathChanged(p) => {
                self.import_path_input = p;
                Task::none()
            }
            Message::ImportProfileFromPath => {
                let path = self.import_path_input.trim().to_string();
                if path.is_empty() {
                    self.banner = "Enter a TOML profile file path to import".to_string();
                    return Task::none();
                }
                match std::fs::read_to_string(&path) {
                    Ok(toml_data) => self.run_ipc(IpcCommand::ImportProfile { toml_data }),
                    Err(e) => {
                        self.banner = format!("Failed to read {path}: {e}");
                        Task::none()
                    }
                }
            }
            Message::ToggleNotifEnabled(v) => {
                self.notif_draft.enabled = v;
                Task::none()
            }
            Message::ToggleNotifFull(v) => {
                self.notif_draft.notify_full = v;
                Task::none()
            }
            Message::ToggleNotifPower(v) => {
                self.notif_draft.notify_power_events = v;
                Task::none()
            }
            Message::ToggleMilestone(m, checked) => {
                if checked {
                    if !self.notif_draft.thresholds.contains(&m) {
                        self.notif_draft.thresholds.push(m);
                        self.notif_draft.thresholds.sort_by(|a, b| b.cmp(a));
                    }
                } else {
                    self.notif_draft.thresholds.retain(|&x| x != m);
                }
                Task::none()
            }
            Message::SaveNotificationSettings => {
                self.run_ipc(IpcCommand::UpdateNotificationSettings {
                    settings: self.notif_draft.clone(),
                })
            }
        }
    }

    fn run_ipc(&self, cmd: IpcCommand) -> Task<Message> {
        let socket = self.socket_path.clone();
        Task::perform(
            async move {
                let resp =
                    send_ipc_request(&socket, &IpcRequest::new(cmd)).map_err(|e| e.to_string())?;
                match resp.result {
                    Ok(IpcPayload::Ack) => Ok("Applied successfully".to_string()),
                    Ok(IpcPayload::ProfileToml(toml)) => {
                        Ok(format!("Exported {} bytes", toml.len()))
                    }
                    Ok(_) => Ok("Updated".to_string()),
                    Err(e) => Err(format!("[{}] {}", e.code, e.message)),
                }
            },
            Message::CommandDone,
        )
    }

    fn view(&self) -> Element<'_, Message> {
        let top_bar = self.view_top_bar();

        let body: Element<'_, Message> = match &self.screen {
            Screen::Home => self.view_home(),
            Screen::Device {
                id,
                name,
                category,
                image_key,
            } => self.view_device_detail(id, name, *category, image_key),
            Screen::Settings => self.view_settings(),
        };

        let footer = container(
            row![
                text(&self.banner).size(12).color(theme::TEXT_MUTED),
                Space::with_width(Length::Fill),
                text(if self.daemon_online {
                    "IPC: LIVE"
                } else {
                    "IPC: OFFLINE"
                })
                .size(12)
                .color(if self.daemon_online {
                    theme::STATUS_GREEN
                } else {
                    theme::STATUS_RED
                }),
            ]
            .align_y(Alignment::Center),
        )
        .padding([8, 18])
        .style(theme::topbar_style);

        container(column![top_bar, body, footer].height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::canvas_style)
            .into()
    }

    fn view_top_bar(&self) -> Element<'_, Message> {
        let left: Element<'_, Message> = match &self.screen {
            Screen::Home => row![
                text("G").size(22).color(theme::ACCENT_CYAN),
                text("LOGITECH HUB LINUX")
                    .size(16)
                    .color(theme::TEXT_PRIMARY),
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .into(),
            Screen::Device { name, .. } => row![
                button(text("<  Back").size(13))
                    .on_press(Message::GoHome)
                    .padding([6, 12])
                    .style(theme::subtle_button_style),
                text(name).size(16).color(theme::TEXT_PRIMARY),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .into(),
            Screen::Settings => row![
                button(text("<  Back").size(13))
                    .on_press(Message::GoHome)
                    .padding([6, 12])
                    .style(theme::subtle_button_style),
                text("Profiles & Settings")
                    .size(16)
                    .color(theme::TEXT_PRIMARY),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .into(),
        };

        let profile_picker = row![
            text("DESKTOP:").size(12).color(theme::TEXT_MUTED),
            pick_list(
                self.profiles.clone(),
                Some(self.status.active_profile.clone()),
                Message::LoadProfile
            )
            .width(Length::Fixed(130.0)),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let mut right = row![].spacing(10).align_y(Alignment::Center);
        if let Some(app) = &self.status.active_auto_app {
            right = right.push(
                container(
                    text(format!("AUTO: {app}"))
                        .size(11)
                        .color(theme::ACCENT_CYAN),
                )
                .padding([4, 8])
                .style(theme::pill_style),
            );
        }
        right = right.push(profile_picker);
        if matches!(self.screen, Screen::Home) {
            right = right.push(
                checkbox("Show Offline", self.show_offline).on_toggle(Message::ToggleShowOffline),
            );
        }
        right = right.push(
            button(text("Settings").size(13))
                .on_press(Message::OpenSettings)
                .padding([6, 12])
                .style(theme::subtle_button_style),
        );
        right = right.push(
            button(text("Refresh").size(13))
                .on_press(Message::RefreshNow)
                .padding([6, 12])
                .style(theme::subtle_button_style),
        );

        container(
            row![left, Space::with_width(Length::Fill), right]
                .align_y(Alignment::Center)
                .width(Length::Fill),
        )
        .padding([12, 20])
        .style(theme::topbar_style)
        .into()
    }

    fn view_home(&self) -> Element<'_, Message> {
        let mut devices = self.status.devices.clone();
        if devices.is_empty() {
            devices = default_fallback_devices(&self.status);
        }

        let visible: Vec<DetectedDevice> = devices
            .into_iter()
            .filter(|d| self.show_offline || d.online)
            .collect();

        if visible.is_empty() {
            return container(
                column![
                    text("No online Logitech devices detected")
                        .size(20)
                        .color(theme::TEXT_PRIMARY),
                    text("Plug in your receiver/cable or toggle 'Show Offline' above.")
                        .size(13)
                        .color(theme::TEXT_MUTED),
                ]
                .spacing(8)
                .align_x(Alignment::Center),
            )
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .into();
        }

        let mut grid_col = column![].spacing(18);
        for chunk in visible.chunks(3) {
            let mut r = row![].spacing(18);
            for dev in chunk {
                r = r.push(self.view_device_card(dev));
            }
            grid_col = grid_col.push(r);
        }

        scrollable(container(grid_col).padding(28).width(Length::Fill))
            .height(Length::Fill)
            .into()
    }

    fn view_device_card(&self, dev: &DetectedDevice) -> Element<'_, Message> {
        let online_color = if dev.online {
            theme::STATUS_GREEN
        } else {
            theme::TEXT_MUTED
        };
        let conn_label = match dev.connection {
            ConnectionKind::Lightspeed => "LIGHTSPEED",
            ConnectionKind::Usb => "USB",
        };

        let subtitle = if dev.id == "g733" {
            let g733 = &self.status.g733;
            if g733.connected {
                let pct = g733
                    .battery
                    .percentage
                    .map_or("--%".into(), |p| format!("{p}%"));
                let chg = match g733.battery.charging {
                    ChargingState::Charging => "Charging",
                    ChargingState::Full => "Full",
                    ChargingState::Discharging => "Battery",
                    ChargingState::Unknown => "",
                };
                format!(
                    "{pct} {chg} • {}",
                    format_remaining_time(g733.battery.estimated_minutes)
                )
            } else {
                "Headset powered off".to_string()
            }
        } else if dev.id == "g403" {
            let g403 = &self.status.g403;
            if g403.connected {
                let dpi = g403.active_dpi.map_or("--".into(), |d| format!("{d} DPI"));
                let hz = g403
                    .polling_rate_hz
                    .map_or("--".into(), |h| format!("{h} Hz"));
                format!("{dpi} • {hz}")
            } else {
                "Mouse disconnected".to_string()
            }
        } else {
            format!("VID:PID {}:{}", dev.vid, dev.pid)
        };

        let art = svg(device_svg_handle(&dev.image_key))
            .width(Length::Fixed(140.0))
            .height(Length::Fixed(140.0));

        let card = column![
            row![
                text(dev.name.clone()).size(16).color(theme::TEXT_PRIMARY),
                Space::with_width(Length::Fill),
                text(if dev.online { "ONLINE" } else { "OFFLINE" })
                    .size(11)
                    .color(online_color),
            ]
            .align_y(Alignment::Center),
            row![
                container(text(conn_label).size(10).color(theme::ACCENT_CYAN))
                    .padding([2, 6])
                    .style(theme::pill_style),
                text(subtitle).size(12).color(theme::TEXT_MUTED),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            container(art)
                .center_x(Length::Fill)
                .center_y(Length::Fixed(160.0)),
            row![
                Space::with_width(Length::Fill),
                button(text("Configure").size(13))
                    .on_press(Message::OpenDevice(dev.clone()))
                    .padding([7, 16])
                    .style(theme::accent_button_style),
            ],
        ]
        .spacing(10);

        container(card)
            .width(Length::Fixed(290.0))
            .padding(18)
            .style(theme::card_style)
            .into()
    }

    fn view_device_detail(
        &self,
        id: &str,
        name: &str,
        category: DeviceCategory,
        image_key: &str,
    ) -> Element<'_, Message> {
        let rail_items: Vec<(RailSection, &str)> = match (id, category) {
            ("g403", _) | (_, DeviceCategory::Mouse) => vec![
                (RailSection::Sensitivity, "DPI"),
                (RailSection::Assignments, "Keys"),
                (RailSection::Lighting, "RGB"),
            ],
            _ => vec![
                (RailSection::Lighting, "RGB"),
                (RailSection::Audio, "Audio"),
                (RailSection::Power, "Power"),
            ],
        };

        let mut rail_col = column![].spacing(10).align_x(Alignment::Center);
        for (section, label) in rail_items {
            let active = self.rail == section;
            rail_col = rail_col.push(
                button(
                    container(text(label).size(12))
                        .width(Length::Fill)
                        .center_x(Length::Fill),
                )
                .on_press(Message::SelectRail(section))
                .width(Length::Fixed(46.0))
                .height(Length::Fixed(46.0))
                .style(theme::rail_button_style(active)),
            );
        }

        let rail_panel = container(rail_col)
            .width(Length::Fixed(64.0))
            .height(Length::Fill)
            .padding([16, 8])
            .style(theme::topbar_style);

        let config_panel =
            container(scrollable(self.view_device_config_panel(id, category)).height(Length::Fill))
                .width(Length::Fixed(370.0))
                .height(Length::Fill)
                .padding(20)
                .style(theme::card_style);

        let showcase = self.view_device_showcase(id, name, image_key);

        row![rail_panel, vertical_rule(1), config_panel, showcase,]
            .height(Length::Fill)
            .width(Length::Fill)
            .into()
    }

    fn view_device_config_panel(&self, id: &str, category: DeviceCategory) -> Element<'_, Message> {
        let is_mouse = id == "g403" || category == DeviceCategory::Mouse;
        match (is_mouse, self.rail) {
            (true, RailSection::Sensitivity) => self.view_g403_sensitivity_panel(),
            (true, RailSection::Assignments) => self.view_g403_assignments_panel(),
            (true, _) => column![
                text("LIGHTSYNC RGB").size(18).color(theme::TEXT_PRIMARY),
                text("Configure G403 HERO logo & scroll wheel lighting via ratbagd.")
                    .size(12)
                    .color(theme::TEXT_MUTED),
                horizontal_rule(1),
                rgb_controls(
                    &self.g403_rgb,
                    Message::G403EffectChanged,
                    Message::G403ColorChanged,
                    Message::G403SpeedChanged,
                    Message::ApplyG403Led,
                ),
            ]
            .spacing(12)
            .into(),
            (false, RailSection::Audio) => self.view_g733_audio_panel(),
            (false, RailSection::Power) => self.view_g733_power_panel(),
            (false, _) => column![
                text("LIGHTSYNC RGB").size(18).color(theme::TEXT_PRIMARY),
                text("Configure G733 front light bars via native HID++ 2.0.")
                    .size(12)
                    .color(theme::TEXT_MUTED),
                horizontal_rule(1),
                rgb_controls(
                    &self.g733_rgb,
                    Message::G733EffectChanged,
                    Message::G733ColorChanged,
                    Message::G733SpeedChanged,
                    Message::ApplyG733Led,
                ),
            ]
            .spacing(12)
            .into(),
        }
    }

    fn view_g403_sensitivity_panel(&self) -> Element<'_, Message> {
        let g403 = &self.status.g403;
        let active_dpi = g403.active_dpi.map_or("--".into(), |d| format!("{d} DPI"));

        let mut stage_row = row![].spacing(8);
        for &dpi in &g403.dpi_stages {
            let is_active = g403.active_dpi == Some(dpi);
            stage_row = stage_row.push(
                button(text(format!("{dpi}")).size(12))
                    .on_press(Message::SelectActiveDpi(dpi))
                    .padding([6, 10])
                    .style(if is_active {
                        theme::accent_button_style
                    } else {
                        theme::subtle_button_style
                    }),
            );
        }

        let mut rate_row = row![].spacing(8);
        for &hz in POLLING_RATES {
            let is_active = g403.polling_rate_hz == Some(hz);
            rate_row = rate_row.push(
                button(text(format!("{hz} Hz")).size(12))
                    .on_press(Message::SetPollingRate(hz))
                    .padding([6, 10])
                    .style(if is_active {
                        theme::accent_button_style
                    } else {
                        theme::subtle_button_style
                    }),
            );
        }

        let mut profile_row = row![].spacing(8);
        for idx in 0..3u8 {
            let is_active = g403.active_profile == Some(idx);
            profile_row = profile_row.push(
                button(text(format!("Slot {idx}")).size(12))
                    .on_press(Message::SetOnboardProfile(idx))
                    .padding([6, 12])
                    .style(if is_active {
                        theme::accent_button_style
                    } else {
                        theme::subtle_button_style
                    }),
            );
        }

        column![
            text("Sensitivity (DPI)")
                .size(18)
                .color(theme::TEXT_PRIMARY),
            row![
                text("Active DPI:").size(13).color(theme::TEXT_MUTED),
                text(active_dpi).size(15).color(theme::ACCENT_CYAN),
            ]
            .spacing(8),
            horizontal_rule(1),
            text("DPI Stages").size(13).color(theme::TEXT_PRIMARY),
            stage_row,
            row![
                text_input("400, 800, 1600, 3200", &self.dpi_stages_input)
                    .on_input(Message::DpiStagesInputChanged)
                    .width(Length::Fill),
                button(text("Apply").size(12))
                    .on_press(Message::ApplyDpiStages)
                    .padding([7, 14])
                    .style(theme::accent_button_style),
            ]
            .spacing(8),
            horizontal_rule(1),
            text("Report Rate (Hz)").size(13).color(theme::TEXT_PRIMARY),
            rate_row,
            horizontal_rule(1),
            text("Onboard Memory Slot")
                .size(13)
                .color(theme::TEXT_PRIMARY),
            profile_row,
        ]
        .spacing(12)
        .into()
    }

    fn view_g403_assignments_panel(&self) -> Element<'_, Message> {
        let options = button_action_options();
        let filter = self.assignment_filter.to_lowercase();

        let mut list = column![].spacing(8);
        for btn in 0..6u8 {
            let current = self
                .button_drafts
                .get(&btn)
                .or_else(|| {
                    self.status
                        .g403
                        .buttons
                        .iter()
                        .find(|b| b.index == btn)
                        .map(|b| &b.action)
                })
                .cloned()
                .unwrap_or_else(|| format!("button {}", btn + 1));
            let label = format!("G{} • {current}", btn + 1);
            if !filter.is_empty() && !label.to_lowercase().contains(&filter) {
                continue;
            }
            list = list.push(
                container(
                    row![
                        text(format!("G{}", btn + 1))
                            .size(13)
                            .color(theme::ACCENT_CYAN)
                            .width(Length::Fixed(34.0)),
                        pick_list(options.clone(), Some(current), move |val| {
                            Message::ButtonDraftChanged(btn, val)
                        })
                        .width(Length::Fill),
                        button(text("Set").size(12))
                            .on_press(Message::ApplyButtonMapping(btn))
                            .padding([6, 12])
                            .style(theme::accent_button_style),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding(8)
                .style(theme::pill_style),
            );
        }

        column![
            text("Assignments").size(18).color(theme::TEXT_PRIMARY),
            text("Select a command for each programmable G-key.")
                .size(12)
                .color(theme::TEXT_MUTED),
            text_input("Search for a command...", &self.assignment_filter)
                .on_input(Message::AssignmentFilterChanged),
            horizontal_rule(1),
            list,
        ]
        .spacing(10)
        .into()
    }

    fn view_g733_audio_panel(&self) -> Element<'_, Message> {
        let audio = &self.status.audio;
        let out_opts: Vec<AudioNodeOption> =
            audio.outputs.iter().cloned().map(AudioNodeOption).collect();
        let in_opts: Vec<AudioNodeOption> =
            audio.inputs.iter().cloned().map(AudioNodeOption).collect();
        let sel_out = out_opts.iter().find(|o| o.0.is_default).cloned();
        let sel_in = in_opts.iter().find(|o| o.0.is_default).cloned();

        column![
            text("Audio & Sidetone").size(18).color(theme::TEXT_PRIMARY),
            text("PipeWire output/input routing and G733 hardware sidetone.")
                .size(12)
                .color(theme::TEXT_MUTED),
            horizontal_rule(1),
            text("Output Device").size(13).color(theme::TEXT_PRIMARY),
            pick_list(out_opts, sel_out, Message::SelectOutputDevice).width(Length::Fill),
            row![
                text(format!("Volume: {}%", self.output_vol_input))
                    .size(12)
                    .width(Length::Fixed(96.0)),
                slider(0..=100, self.output_vol_input, Message::OutputVolumeChanged)
                    .width(Length::Fill),
                button(text("Set").size(12))
                    .on_press(Message::ApplyOutputVolume)
                    .padding([5, 10])
                    .style(theme::accent_button_style),
                button(text(if audio.output_muted { "Unmute" } else { "Mute" }).size(12))
                    .on_press(Message::ToggleOutputMute)
                    .padding([5, 10])
                    .style(theme::subtle_button_style),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
            horizontal_rule(1),
            text("Microphone Input").size(13).color(theme::TEXT_PRIMARY),
            pick_list(in_opts, sel_in, Message::SelectInputDevice).width(Length::Fill),
            row![
                text(format!("Mic: {}%", self.input_vol_input))
                    .size(12)
                    .width(Length::Fixed(96.0)),
                slider(0..=100, self.input_vol_input, Message::InputVolumeChanged)
                    .width(Length::Fill),
                button(text("Set").size(12))
                    .on_press(Message::ApplyInputVolume)
                    .padding([5, 10])
                    .style(theme::accent_button_style),
                button(text(if audio.input_muted { "Unmute" } else { "Mute" }).size(12))
                    .on_press(Message::ToggleInputMute)
                    .padding([5, 10])
                    .style(theme::subtle_button_style),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
            horizontal_rule(1),
            text("Hardware Sidetone")
                .size(13)
                .color(theme::TEXT_PRIMARY),
            row![
                text(format!("Level: {}%", self.sidetone_input))
                    .size(12)
                    .width(Length::Fixed(96.0)),
                slider(0..=100, self.sidetone_input, Message::SidetoneChanged).width(Length::Fill),
                button(text("Apply").size(12))
                    .on_press(Message::ApplySidetone)
                    .padding([5, 10])
                    .style(theme::accent_button_style),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ]
        .spacing(10)
        .into()
    }

    fn view_g733_power_panel(&self) -> Element<'_, Message> {
        let g733 = &self.status.g733;
        let pct_u8 = g733.battery.percentage.unwrap_or(0).min(100);
        let pct = f32::from(pct_u8);
        let mv = g733
            .battery
            .voltage_mv
            .map_or("-- mV".into(), |v| format!("{v} mV"));
        let rem = format_remaining_time(g733.battery.estimated_minutes);

        let mut timeout_row = row![].spacing(6);
        for &mins in TIMEOUT_OPTIONS {
            let label = if mins == 0 {
                "Never".to_string()
            } else {
                format!("{mins}m")
            };
            let active = g733.inactive_timeout_min == Some(mins);
            timeout_row = timeout_row.push(
                button(text(label).size(12))
                    .on_press(Message::SetInactiveTimeout(mins))
                    .padding([6, 10])
                    .style(if active {
                        theme::accent_button_style
                    } else {
                        theme::subtle_button_style
                    }),
            );
        }

        column![
            text("Power & Battery").size(18).color(theme::TEXT_PRIMARY),
            horizontal_rule(1),
            row![
                text(format!("{pct_u8}%"))
                    .size(28)
                    .color(theme::ACCENT_CYAN),
                Space::with_width(Length::Fill),
                column![
                    text(mv).size(13).color(theme::TEXT_PRIMARY),
                    text(rem).size(12).color(theme::TEXT_MUTED),
                ]
                .align_x(Alignment::End),
            ]
            .align_y(Alignment::Center),
            progress_bar(0.0..=100.0, pct)
                .height(Length::Fixed(8.0))
                .style(move |_t: &Theme| progress_bar::Style {
                    background: iced::Background::Color(theme::BG_ELEVATED),
                    bar: iced::Background::Color(theme::ACCENT_CYAN),
                    border: iced::Border {
                        color: theme::BORDER_SUBTLE,
                        width: 0.0,
                        radius: if pct >= 5.0 { 4.0 } else { 0.0 }.into(),
                    },
                }),
            horizontal_rule(1),
            text("Inactive Auto-Off Timeout")
                .size(13)
                .color(theme::TEXT_PRIMARY),
            timeout_row,
        ]
        .spacing(12)
        .into()
    }

    fn view_device_showcase(&self, id: &str, name: &str, image_key: &str) -> Element<'_, Message> {
        let art = svg(device_svg_handle(image_key))
            .width(Length::Fixed(270.0))
            .height(Length::Fixed(270.0));

        let overlay_info: Element<'_, Message> = if id == "g403" {
            let callout = |idx: u8, fallback: &str| {
                let mapped = self
                    .status
                    .g403
                    .buttons
                    .iter()
                    .find(|b| b.index == idx)
                    .map(|b| b.action.clone())
                    .unwrap_or_else(|| fallback.to_string());
                container(
                    row![
                        text(format!("G{}", idx + 1))
                            .size(11)
                            .color(theme::ACCENT_CYAN),
                        text(mapped).size(12).color(theme::TEXT_PRIMARY),
                    ]
                    .spacing(6),
                )
                .padding([5, 10])
                .style(theme::pill_style)
            };

            row![
                column![
                    callout(0, "button 1"),
                    callout(3, "button 4"),
                    callout(4, "button 5"),
                ]
                .spacing(16),
                art,
                column![
                    callout(1, "button 2"),
                    callout(2, "button 3"),
                    callout(5, "dpi_cycle_up"),
                ]
                .spacing(16),
            ]
            .spacing(24)
            .align_y(Alignment::Center)
            .into()
        } else {
            let g733 = &self.status.g733;
            let pct = g733
                .battery
                .percentage
                .map_or("Offline".into(), |p| format!("{p}%"));
            column![
                art,
                row![
                    container(text(format!("Battery: {pct}")).size(12))
                        .padding([6, 12])
                        .style(theme::pill_style),
                    container(text(format_remaining_time(g733.battery.estimated_minutes)).size(12))
                        .padding([6, 12])
                        .style(theme::pill_style),
                ]
                .spacing(12),
            ]
            .spacing(18)
            .align_x(Alignment::Center)
            .into()
        };

        container(
            column![
                text(name.to_string()).size(20).color(theme::TEXT_PRIMARY),
                overlay_info,
            ]
            .spacing(20)
            .align_x(Alignment::Center),
        )
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .style(theme::canvas_style)
        .into()
    }

    fn view_settings(&self) -> Element<'_, Message> {
        let mut milestone_row = row![].spacing(12);
        for &m in MILESTONES {
            let checked = self.notif_draft.thresholds.contains(&m);
            milestone_row = milestone_row.push(
                checkbox(format!("{m}%"), checked)
                    .on_toggle(move |c| Message::ToggleMilestone(m, c)),
            );
        }

        let profiles_card = container(
            column![
                text("Profiles & Portability")
                    .size(18)
                    .color(theme::TEXT_PRIMARY),
                row![
                    text(format!("Active: {}", self.status.active_profile))
                        .size(13)
                        .color(theme::ACCENT_CYAN),
                    Space::with_width(Length::Fill),
                    button(text("Export Active Profile TOML").size(12))
                        .on_press(Message::ExportActiveProfile)
                        .padding([7, 14])
                        .style(theme::accent_button_style),
                ]
                .align_y(Alignment::Center),
                row![
                    text_input("/path/to/profile.toml", &self.import_path_input)
                        .on_input(Message::ImportPathChanged)
                        .width(Length::Fill),
                    button(text("Import Profile").size(12))
                        .on_press(Message::ImportProfileFromPath)
                        .padding([7, 14])
                        .style(theme::subtle_button_style),
                ]
                .spacing(8),
            ]
            .spacing(12),
        )
        .padding(20)
        .style(theme::card_style);

        let notif_card = container(
            column![
                text("Desktop Battery Notifications")
                    .size(18)
                    .color(theme::TEXT_PRIMARY),
                checkbox("Enable Desktop Notifications", self.notif_draft.enabled)
                    .on_toggle(Message::ToggleNotifEnabled),
                checkbox(
                    "Notify when Battery Full (100%)",
                    self.notif_draft.notify_full
                )
                .on_toggle(Message::ToggleNotifFull),
                checkbox(
                    "Notify on Charger Plug / Unplug",
                    self.notif_draft.notify_power_events
                )
                .on_toggle(Message::ToggleNotifPower),
                text("Discharge Milestones:")
                    .size(13)
                    .color(theme::TEXT_MUTED),
                milestone_row,
                row![
                    Space::with_width(Length::Fill),
                    button(text("Save Notification Settings").size(12))
                        .on_press(Message::SaveNotificationSettings)
                        .padding([8, 16])
                        .style(theme::accent_button_style),
                ],
            ]
            .spacing(12),
        )
        .padding(20)
        .style(theme::card_style);

        scrollable(
            container(column![profiles_card, notif_card].spacing(18))
                .padding(28)
                .width(Length::Fill),
        )
        .height(Length::Fill)
        .into()
    }
}

fn rgb_controls<'a>(
    cfg: &RgbConfig,
    on_effect: fn(RgbEffectOption) -> Message,
    on_color: fn(String) -> Message,
    on_speed: fn(u8) -> Message,
    on_apply: Message,
) -> Column<'a, Message> {
    let effects = all_rgb_effects();
    let selected = Some(RgbEffectOption(cfg.effect));

    let mut presets = row![text("Presets:").size(12).width(Length::Fixed(80.0))].spacing(6);
    for &(name, hex) in COLOR_PRESETS {
        presets = presets.push(
            button(text(name).size(11))
                .on_press(on_color(hex.to_string()))
                .padding([4, 8])
                .style(theme::subtle_button_style),
        );
    }

    column![
        row![
            text("Effect:").size(12).width(Length::Fixed(80.0)),
            pick_list(effects, selected, on_effect).width(Length::Fill),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
        row![
            text("Hex Color:").size(12).width(Length::Fixed(80.0)),
            text_input("#00B8FC", &cfg.color_hex)
                .on_input(on_color)
                .width(Length::Fill),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
        presets.align_y(Alignment::Center),
        row![
            text(format!("Speed: {}", cfg.speed))
                .size(12)
                .width(Length::Fixed(80.0)),
            slider(1..=10, cfg.speed, on_speed).width(Length::Fill),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
        row![
            Space::with_width(Length::Fill),
            button(text("Apply Lighting").size(12))
                .on_press(on_apply)
                .padding([7, 16])
                .style(theme::accent_button_style),
        ],
    ]
    .spacing(10)
}

fn device_svg_handle(image_key: &str) -> svg::Handle {
    let bytes: &'static [u8] = match image_key {
        "g733" => SVG_G733,
        "g403" => SVG_G403,
        "generic-mouse" => SVG_GENERIC_MOUSE,
        "generic-headset" => SVG_GENERIC_HEADSET,
        "generic-keyboard" => SVG_GENERIC_KEYBOARD,
        _ => SVG_GENERIC_MOUSE,
    };
    svg::Handle::from_memory(bytes)
}

fn default_fallback_devices(status: &DeviceStatus) -> Vec<DetectedDevice> {
    vec![
        DetectedDevice {
            id: "g733".to_string(),
            name: "Logitech G733 LIGHTSPEED".to_string(),
            vid: "046d".to_string(),
            pid: "0ab5".to_string(),
            category: DeviceCategory::Headset,
            connection: ConnectionKind::Lightspeed,
            image_key: "g733".to_string(),
            online: status.g733.connected,
            capabilities: vec!["battery".into(), "rgb".into(), "sidetone".into()],
        },
        DetectedDevice {
            id: "g403".to_string(),
            name: "Logitech G403 HERO".to_string(),
            vid: "046d".to_string(),
            pid: "c08f".to_string(),
            category: DeviceCategory::Mouse,
            connection: ConnectionKind::Usb,
            image_key: "g403".to_string(),
            online: status.g403.connected,
            capabilities: vec!["dpi".into(), "rgb".into(), "buttons".into()],
        },
    ]
}

fn export_profile_to_disk(socket: &Path, name: &str) -> Result<String, String> {
    let resp = send_ipc_request(
        socket,
        &IpcRequest::new(IpcCommand::ExportProfile {
            name: name.to_string(),
        }),
    )
    .map_err(|e| e.to_string())?;
    let toml_data = match resp.result {
        Ok(IpcPayload::ProfileToml(t)) => t,
        Ok(_) => return Err("unexpected IPC payload".to_string()),
        Err(e) => return Err(format!("[{}] {}", e.code, e.message)),
    };
    let dir = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".local/share/logitech-hub-linux/exports");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{name}.toml"));
    std::fs::write(&path, &toml_data).map_err(|e| e.to_string())?;
    Ok(format!("Exported profile '{name}' to {}", path.display()))
}

fn ipc_push_stream() -> impl iced::futures::Stream<Item = Message> {
    let (mut tx, rx) = iced::futures::channel::mpsc::channel(32);
    std::thread::spawn(move || {
        let socket = default_socket_path();
        loop {
            let _ = subscribe_ipc_events(&socket, |status| {
                let _ = tx.try_send(Message::PushStatus(status));
                true
            });
            std::thread::sleep(Duration::from_secs(3));
        }
    });
    rx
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
    iced::application(
        "Logitech Hub Linux",
        LogitechHubApp::update,
        LogitechHubApp::view,
    )
    .subscription(LogitechHubApp::subscription)
    .theme(LogitechHubApp::theme)
    .window_size((1080.0, 720.0))
    .run_with(LogitechHubApp::boot)
}
