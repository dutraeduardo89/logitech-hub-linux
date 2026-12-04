//! G HUB-inspired Desktop GUI for Logitech Hub Linux (`logihub-gui`).

mod helpers;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use iced::widget::{
    Column, Space, button, checkbox, column, container, horizontal_rule, pick_list, progress_bar,
    row, scrollable, slider, text, text_input, vertical_rule,
};
use iced::{Alignment, Background, Border, Color, Element, Length, Subscription, Task, Theme};
use pineapple_core::ipc::{
    IpcCommand, IpcPayload, IpcRequest, default_socket_path, send_ipc_request,
};
use pineapple_core::models::{
    ChargingState, DeviceStatus, NotificationSettings, RgbConfig, RgbEffect,
};

use crate::helpers::{
    AudioNodeOption, RgbEffectOption, all_rgb_effects, button_action_options,
    format_remaining_time, parse_dpi_stages_csv,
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
const MILESTONES: &[u8] = &[75, 50, 25, 10, 5];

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
    ButtonDraftChanged(u8, String),
    ApplyButtonMapping(u8),
    G403EffectChanged(RgbEffectOption),
    G403ColorChanged(String),
    G403SpeedChanged(u8),
    ApplyG403Led,
    // Profiles & Notifications
    LoadProfile(String),
    ToggleNotifEnabled(bool),
    ToggleNotifFull(bool),
    ToggleNotifPower(bool),
    ToggleMilestone(u8, bool),
    SaveNotificationSettings,
}

struct LogitechHubApp {
    socket_path: PathBuf,
    active_tab: Tab,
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
    button_drafts: BTreeMap<u8, String>,
    g403_rgb: RgbConfig,
    // Notifications form state
    notif_draft: NotificationSettings,
}

impl Default for LogitechHubApp {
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
            banner: "Connecting to logihub-daemon...".to_string(),
            output_vol_input: 50,
            input_vol_input: 100,
            sidetone_input: 20,
            g733_rgb: RgbConfig::default(),
            dpi_stages_input: "800, 1600, 3200".to_string(),
            button_drafts: BTreeMap::new(),
            g403_rgb: RgbConfig::default(),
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
                            self.button_drafts.insert(btn.index, btn.action.clone());
                        }
                        self.banner = "Connected to logihub-daemon".to_string();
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
                    Err(err) => self.banner = format!("Error: {err}"),
                }
                Task::none()
            }
            Message::OutputVolumeChanged(v) => {
                self.output_vol_input = v;
                Task::none()
            }
            Message::ApplyOutputVolume => self.run_ipc(
                IpcCommand::SetOutputVolume {
                    volume: self.output_vol_input,
                },
                format!("Output volume set to {}%", self.output_vol_input),
            ),
            Message::ToggleOutputMute => {
                let next = !self.status.audio.output_muted;
                self.run_ipc(
                    IpcCommand::SetOutputMute { muted: next },
                    if next {
                        "Output muted".to_string()
                    } else {
                        "Output unmuted".to_string()
                    },
                )
            }
            Message::InputVolumeChanged(v) => {
                self.input_vol_input = v;
                Task::none()
            }
            Message::ApplyInputVolume => self.run_ipc(
                IpcCommand::SetInputVolume {
                    volume: self.input_vol_input,
                },
                format!("Mic volume set to {}%", self.input_vol_input),
            ),
            Message::ToggleInputMute => {
                let next = !self.status.audio.input_muted;
                self.run_ipc(
                    IpcCommand::SetInputMute { muted: next },
                    if next {
                        "Microphone muted".to_string()
                    } else {
                        "Microphone unmuted".to_string()
                    },
                )
            }
            Message::SelectOutputDevice(opt) => self.run_ipc(
                IpcCommand::SetDefaultOutput { id: opt.0.id },
                format!("Default output: {}", opt.0.name),
            ),
            Message::SelectInputDevice(opt) => self.run_ipc(
                IpcCommand::SetDefaultInput { id: opt.0.id },
                format!("Default input: {}", opt.0.name),
            ),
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
                    "G733 auto-off disabled".to_string()
                } else {
                    format!("G733 auto-off set to {minutes} min")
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
                "Applied G733 RGB settings".to_string(),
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
            Message::ButtonDraftChanged(idx, action) => {
                self.button_drafts.insert(idx, action);
                Task::none()
            }
            Message::ApplyButtonMapping(idx) => {
                let action = self
                    .button_drafts
                    .get(&idx)
                    .cloned()
                    .unwrap_or_else(|| format!("button {}", idx + 1));
                self.run_ipc(
                    IpcCommand::SetG403Button {
                        index: idx,
                        action: action.clone(),
                    },
                    format!("Button {idx} mapped to {action}"),
                )
            }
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
                "Applied G403 RGB settings".to_string(),
            ),
            Message::LoadProfile(name) => self.run_ipc(
                IpcCommand::LoadProfile { name: name.clone() },
                format!("Loaded profile '{name}'"),
            ),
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
            Message::ToggleMilestone(pct, checked) => {
                if checked && !self.notif_draft.thresholds.contains(&pct) {
                    self.notif_draft.thresholds.push(pct);
                    self.notif_draft.thresholds.sort_by(|a, b| b.cmp(a));
                } else if !checked {
                    self.notif_draft.thresholds.retain(|&m| m != pct);
                }
                Task::none()
            }
            Message::SaveNotificationSettings => self.run_ipc(
                IpcCommand::UpdateNotificationSettings {
                    settings: self.notif_draft.clone(),
                },
                "Saved notification preferences".to_string(),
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
        let sidebar = self.view_sidebar();
        let main_content: Element<'_, Message> = match self.active_tab {
            Tab::G733 => self.view_g733(),
            Tab::G403 => self.view_g403(),
            Tab::Profiles => self.view_profiles(),
        };

        let right_pane = column![
            scrollable(main_content).height(Length::Fill),
            horizontal_rule(1),
            container(text(&self.banner).size(13)).padding([6, 12]),
        ]
        .width(Length::Fill)
        .height(Length::Fill);

        row![sidebar, vertical_rule(1), right_pane]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn view_sidebar(&self) -> Element<'_, Message> {
        let g733 = &self.status.g733;
        let g733_sub = if g733.connected {
            let pct = g733
                .battery
                .percentage
                .map_or_else(|| "--".to_string(), |p| format!("{p}%"));
            let tag = match g733.battery.charging {
                ChargingState::Charging => "Charging",
                ChargingState::Full => "Full",
                _ => "Online",
            };
            format!("{tag}  •  {pct}")
        } else {
            "Offline".to_string()
        };

        let g403 = &self.status.g403;
        let g403_sub = if g403.connected {
            let dpi = g403
                .active_dpi
                .map_or_else(|| "--".to_string(), |d| format!("{d} DPI"));
            let hz = g403
                .polling_rate_hz
                .map_or_else(|| "--".to_string(), |r| format!("{r} Hz"));
            format!("Online  •  {dpi} / {hz}")
        } else {
            "Offline".to_string()
        };

        let daemon_badge = if self.daemon_online {
            format!("Daemon: Online\nProfile: {}", self.status.active_profile)
        } else {
            "Daemon: Offline".to_string()
        };

        container(
            column![
                text("LOGITECH HUB").size(18),
                text("Linux Edition").size(12),
                horizontal_rule(1),
                sidebar_card("G733 Headset", &g733_sub, Tab::G733, self.active_tab),
                sidebar_card("G403 HERO", &g403_sub, Tab::G403, self.active_tab),
                sidebar_card(
                    "Profiles & Settings",
                    &self.status.active_profile,
                    Tab::Profiles,
                    self.active_tab
                ),
                Space::with_height(Length::Fill),
                horizontal_rule(1),
                text(daemon_badge).size(12),
                button("Refresh Now")
                    .width(Length::Fill)
                    .on_press(Message::RefreshNow),
            ]
            .spacing(10)
            .padding(14),
        )
        .width(Length::Fixed(225.0))
        .height(Length::Fill)
        .style(sidebar_style)
        .into()
    }

    fn view_g733(&self) -> Element<'_, Message> {
        let g733 = &self.status.g733;
        let pct_val = f32::from(g733.battery.percentage.unwrap_or(0));
        let pct_label = g733
            .battery
            .percentage
            .map_or_else(|| "Offline".to_string(), |p| format!("{p}%"));
        let mv_label = g733
            .battery
            .voltage_mv
            .map_or_else(|| "-- mV".to_string(), |v| format!("{v} mV"));
        let charge_label = match g733.battery.charging {
            ChargingState::Discharging => "Discharging",
            ChargingState::Charging => "Charging (USB-C)",
            ChargingState::Full => "Fully Charged",
            ChargingState::Unknown => "Unknown",
        };
        let remaining = format_remaining_time(g733.battery.estimated_minutes);

        let battery_card = card(
            "Battery & Power",
            column![
                row![
                    text(pct_label).size(28),
                    Space::with_width(Length::Fill),
                    text(format!("{charge_label}  •  {mv_label}  •  {remaining}")).size(14),
                ]
                .align_y(Alignment::Center),
                progress_bar(0.0..=100.0, pct_val),
            ]
            .spacing(8),
        );

        let audio = &self.status.audio;
        let output_opts: Vec<AudioNodeOption> =
            audio.outputs.iter().cloned().map(AudioNodeOption).collect();
        let selected_output = audio
            .outputs
            .iter()
            .find(|n| n.is_default)
            .cloned()
            .map(AudioNodeOption);
        let input_opts: Vec<AudioNodeOption> =
            audio.inputs.iter().cloned().map(AudioNodeOption).collect();
        let selected_input = audio
            .inputs
            .iter()
            .find(|n| n.is_default)
            .cloned()
            .map(AudioNodeOption);

        let mut timeout_row =
            row![text("Auto-off Timeout:").width(Length::Fixed(140.0))].spacing(6);
        for &mins in TIMEOUT_OPTIONS {
            let active = g733.inactive_timeout_min == Some(mins);
            let label = if mins == 0 {
                "Off".to_string()
            } else {
                format!("{mins}m")
            };
            let btn_label = if active { format!("[{label}]") } else { label };
            timeout_row = timeout_row
                .push(button(text(btn_label)).on_press(Message::SetInactiveTimeout(mins)));
        }

        let audio_card = card(
            "Audio, Mic & Sidetone (PipeWire + HID++)",
            column![
                row![
                    text(format!("Output Vol: {}%", self.output_vol_input))
                        .width(Length::Fixed(140.0)),
                    slider(0..=100, self.output_vol_input, Message::OutputVolumeChanged)
                        .width(Length::Fixed(200.0)),
                    button("Apply").on_press(Message::ApplyOutputVolume),
                    button(if audio.output_muted { "Unmute" } else { "Mute" })
                        .on_press(Message::ToggleOutputMute),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                row![
                    text(format!("Mic Gain: {}%", self.input_vol_input))
                        .width(Length::Fixed(140.0)),
                    slider(0..=100, self.input_vol_input, Message::InputVolumeChanged)
                        .width(Length::Fixed(200.0)),
                    button("Apply").on_press(Message::ApplyInputVolume),
                    button(if audio.input_muted {
                        "Unmute Mic"
                    } else {
                        "Mute Mic"
                    })
                    .on_press(Message::ToggleInputMute),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                row![
                    text(format!("Sidetone: {}%", self.sidetone_input)).width(Length::Fixed(140.0)),
                    slider(0..=100, self.sidetone_input, Message::SidetoneChanged)
                        .width(Length::Fixed(200.0)),
                    button("Apply").on_press(Message::ApplySidetone),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                row![
                    text("Output Device:").width(Length::Fixed(140.0)),
                    pick_list(output_opts, selected_output, Message::SelectOutputDevice)
                        .width(Length::Fixed(340.0)),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                row![
                    text("Input Mic:").width(Length::Fixed(140.0)),
                    pick_list(input_opts, selected_input, Message::SelectInputDevice)
                        .width(Length::Fixed(340.0)),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                timeout_row.align_y(Alignment::Center),
            ]
            .spacing(10),
        );

        let led_card = card(
            "Headset RGB Lighting (HID++ 0x8070)",
            rgb_editor(
                &self.g733_rgb,
                Message::G733EffectChanged,
                Message::G733ColorChanged,
                Message::G733SpeedChanged,
                Message::ApplyG733Led,
            ),
        );

        column![
            text("Logitech G733 LIGHTSPEED").size(22),
            battery_card,
            audio_card,
            led_card,
        ]
        .spacing(14)
        .padding(18)
        .into()
    }

    fn view_g403(&self) -> Element<'_, Message> {
        let g403 = &self.status.g403;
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
                .width(Length::Fixed(240.0)),
            button("Apply Stages").on_press(Message::ApplyDpiStages),
        ]
        .spacing(10)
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

        let sensor_card = card(
            "Sensor, Polling & Profiles (ratbagd)",
            column![
                dpi_buttons.align_y(Alignment::Center),
                stages_row,
                rate_row.align_y(Alignment::Center),
                profile_row.align_y(Alignment::Center),
            ]
            .spacing(10),
        );

        let action_opts = button_action_options();
        let mut btn_col = column![].spacing(8);
        if g403.buttons.is_empty() {
            btn_col = btn_col.push(text("No buttons discovered (G403 offline)").size(13));
        } else {
            for btn in &g403.buttons {
                let idx = btn.index;
                let selected = self
                    .button_drafts
                    .get(&idx)
                    .cloned()
                    .or_else(|| Some(btn.action.clone()));
                btn_col = btn_col.push(
                    row![
                        text(format!("Button {idx}:")).width(Length::Fixed(100.0)),
                        pick_list(action_opts.clone(), selected, move |val| {
                            Message::ButtonDraftChanged(idx, val)
                        })
                        .width(Length::Fixed(200.0)),
                        button("Apply").on_press(Message::ApplyButtonMapping(idx)),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                );
            }
        }
        let buttons_card = card("Button Remapping", btn_col);

        let led_card = card(
            "Mouse RGB Lighting (ratbagd)",
            rgb_editor(
                &self.g403_rgb,
                Message::G403EffectChanged,
                Message::G403ColorChanged,
                Message::G403SpeedChanged,
                Message::ApplyG403Led,
            ),
        );

        column![
            text("Logitech G403 HERO").size(22),
            sensor_card,
            buttons_card,
            led_card,
        ]
        .spacing(14)
        .padding(18)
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

        let profiles_card = card(
            "Configuration Profiles",
            column![
                text(format!("Active profile: {}", self.status.active_profile)),
                profile_buttons,
            ]
            .spacing(10),
        );

        let mut milestone_row = row![text("Milestones:").width(Length::Fixed(120.0))].spacing(12);
        for &m in MILESTONES {
            let checked = self.notif_draft.thresholds.contains(&m);
            milestone_row = milestone_row.push(
                checkbox(format!("{m}%"), checked)
                    .on_toggle(move |v| Message::ToggleMilestone(m, v)),
            );
        }

        let notif_card = card(
            "Desktop Battery Notifications (D-Bus)",
            column![
                checkbox("Enable battery notifications", self.notif_draft.enabled)
                    .on_toggle(Message::ToggleNotifEnabled),
                checkbox(
                    "Notify at 100% (Fully Charged)",
                    self.notif_draft.notify_full
                )
                .on_toggle(Message::ToggleNotifFull),
                checkbox(
                    "Notify when charger plugged/unplugged",
                    self.notif_draft.notify_power_events
                )
                .on_toggle(Message::ToggleNotifPower),
                milestone_row.align_y(Alignment::Center),
                button("Save Notification Settings").on_press(Message::SaveNotificationSettings),
            ]
            .spacing(10),
        );

        let health_card = card(
            "Backend Health",
            column![
                text(format!(
                    "Daemon IPC: {}",
                    if self.daemon_online {
                        "Online"
                    } else {
                        "Offline"
                    }
                )),
                text(format!(
                    "G733 HID++ 2.0: {}",
                    if self.status.g733.connected {
                        "Connected"
                    } else {
                        "Offline"
                    }
                )),
                text(format!(
                    "G403 ratbagd: {}",
                    if self.status.g403.connected {
                        "Connected"
                    } else {
                        "Offline"
                    }
                )),
                text(format!(
                    "PipeWire (wpctl): {} outputs / {} inputs",
                    self.status.audio.outputs.len(),
                    self.status.audio.inputs.len()
                )),
            ]
            .spacing(6),
        );

        column![
            text("Profiles & Settings").size(22),
            profiles_card,
            notif_card,
            health_card,
        ]
        .spacing(14)
        .padding(18)
        .into()
    }
}

fn sidebar_card<'a>(
    title: &'a str,
    subtitle: &str,
    tab: Tab,
    current: Tab,
) -> Element<'a, Message> {
    let active = tab == current;
    let body = column![text(title).size(15), text(subtitle.to_string()).size(12)].spacing(3);
    button(body)
        .width(Length::Fill)
        .padding(10)
        .style(move |_theme, _status| button::Style {
            background: Some(Background::Color(if active {
                Color::from_rgb8(0, 120, 180)
            } else {
                Color::from_rgb8(32, 36, 44)
            })),
            text_color: Color::from_rgb8(240, 244, 248),
            border: Border {
                radius: 6.0.into(),
                width: 1.0,
                color: if active {
                    Color::from_rgb8(0, 184, 252)
                } else {
                    Color::from_rgb8(50, 56, 68)
                },
            },
            ..button::Style::default()
        })
        .on_press(Message::SelectTab(tab))
        .into()
}

fn card<'a>(title: &'a str, content: Column<'a, Message>) -> Element<'a, Message> {
    container(column![text(title).size(16), horizontal_rule(1), content].spacing(10))
        .padding(14)
        .width(Length::Fill)
        .style(|_theme| container::Style {
            background: Some(Background::Color(Color::from_rgb8(24, 27, 34))),
            border: Border {
                radius: 8.0.into(),
                width: 1.0,
                color: Color::from_rgb8(46, 52, 64),
            },
            ..container::Style::default()
        })
        .into()
}

fn sidebar_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgb8(18, 20, 26))),
        ..container::Style::default()
    }
}

fn rgb_editor<'a>(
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
            button("Apply RGB").on_press(on_apply),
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
    iced::application(
        "Logitech Hub Linux",
        LogitechHubApp::update,
        LogitechHubApp::view,
    )
    .subscription(LogitechHubApp::subscription)
    .theme(LogitechHubApp::theme)
    .window_size((960.0, 680.0))
    .run_with(LogitechHubApp::boot)
}
