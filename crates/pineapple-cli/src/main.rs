//! Command-line client for Pineapple Hub.

mod client;

use std::path::PathBuf;
use std::process;

use clap::{Parser, Subcommand};
use pineapple_core::ipc::{IpcCommand, IpcPayload, IpcRequest, default_socket_path};
use pineapple_core::models::{BatteryState, ChargingState, RgbConfig, RgbEffect};

#[derive(Debug, Parser)]
#[command(name = "pineapple", version, about = "CLI for Pineapple Hub")]
struct Cli {
    /// Override the daemon Unix socket path.
    #[arg(long, global = true)]
    socket: Option<PathBuf>,

    /// Output raw JSON responses from the daemon.
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Show overall device and profile status.
    Status,
    /// Logitech G733 headset controls.
    G733 {
        #[command(subcommand)]
        action: G733Action,
    },
    /// Logitech G403 HERO mouse controls.
    G403 {
        #[command(subcommand)]
        action: G403Action,
    },
    /// Manage configuration profiles.
    Profile {
        #[command(subcommand)]
        action: ProfileAction,
    },
}

#[derive(Debug, Subcommand)]
enum G733Action {
    /// Read G733 battery telemetry.
    Battery,
    /// Configure G733 RGB lighting.
    Led {
        #[arg(long)]
        effect: String,
        #[arg(long)]
        color: Option<String>,
        #[arg(long, default_value_t = 5)]
        speed: u8,
    },
}

#[derive(Debug, Subcommand)]
enum G403Action {
    /// Set active DPI stage.
    Dpi { dpi: u16 },
    /// Configure DPI stages (e.g. `400 800 1600 3200`).
    Stages {
        #[arg(required = true, num_args = 1..=5)]
        stages: Vec<u16>,
    },
    /// Set USB polling rate in Hz (125, 250, 500, 1000).
    Rate { hz: u16 },
    /// Switch onboard profile by index.
    Profile { index: u8 },
    /// Configure G403 RGB lighting.
    Led {
        #[arg(long)]
        effect: String,
        #[arg(long)]
        color: Option<String>,
        #[arg(long, default_value_t = 5)]
        speed: u8,
    },
}

#[derive(Debug, Subcommand)]
enum ProfileAction {
    /// List available profiles.
    List,
    /// Load a named profile.
    Load { name: String },
}

fn parse_effect(raw: &str) -> Result<RgbEffect, String> {
    match raw.to_ascii_lowercase().as_str() {
        "fixed" => Ok(RgbEffect::Fixed),
        "breathing" => Ok(RgbEffect::Breathing),
        "cycle" => Ok(RgbEffect::Cycle),
        "battery_reactive" => Ok(RgbEffect::BatteryReactive),
        "off" => Ok(RgbEffect::Off),
        _ => Err(format!(
            "unknown RGB effect '{raw}' (expected: fixed, breathing, cycle, battery_reactive, off)"
        )),
    }
}

fn build_rgb_command(
    device: &str,
    effect: &str,
    color: Option<String>,
    speed: u8,
) -> Result<IpcCommand, String> {
    let parsed_effect = parse_effect(effect)?;
    let defaults = RgbConfig::default();
    Ok(IpcCommand::SetRgb {
        device: device.to_string(),
        config: RgbConfig {
            enabled: parsed_effect != RgbEffect::Off,
            effect: parsed_effect,
            color_hex: color.unwrap_or(defaults.color_hex),
            speed: speed.clamp(1, 10),
            battery_reactive: parsed_effect == RgbEffect::BatteryReactive,
        },
    })
}

fn build_ipc_command(command: Command) -> Result<IpcCommand, String> {
    match command {
        Command::Status => Ok(IpcCommand::GetStatus),
        Command::G733 {
            action: G733Action::Battery,
        } => Ok(IpcCommand::GetG733Battery),
        Command::G733 {
            action:
                G733Action::Led {
                    effect,
                    color,
                    speed,
                },
        } => build_rgb_command("g733", &effect, color, speed),
        Command::G403 {
            action: G403Action::Dpi { dpi },
        } => Ok(IpcCommand::SetG403Dpi { dpi }),
        Command::G403 {
            action: G403Action::Stages { stages },
        } => Ok(IpcCommand::SetG403DpiStages { stages }),
        Command::G403 {
            action: G403Action::Rate { hz },
        } => Ok(IpcCommand::SetG403PollingRate { rate_hz: hz }),
        Command::G403 {
            action: G403Action::Profile { index },
        } => Ok(IpcCommand::SetG403Profile { index }),
        Command::G403 {
            action:
                G403Action::Led {
                    effect,
                    color,
                    speed,
                },
        } => build_rgb_command("g403", &effect, color, speed),
        Command::Profile {
            action: ProfileAction::List,
        } => Ok(IpcCommand::ListProfiles),
        Command::Profile {
            action: ProfileAction::Load { name },
        } => Ok(IpcCommand::LoadProfile { name }),
    }
}

fn format_charging(state: ChargingState) -> &'static str {
    match state {
        ChargingState::Discharging => "discharging",
        ChargingState::Charging => "charging",
        ChargingState::Full => "full",
        ChargingState::Unknown => "unknown",
    }
}

fn print_battery(battery: &BatteryState) {
    let pct = battery
        .percentage
        .map_or_else(|| "n/a".to_string(), |p| format!("{p}%"));
    let mv = battery
        .voltage_mv
        .map_or_else(|| "n/a".to_string(), |v| format!("{v} mV"));
    println!(
        "Battery: {pct} ({mv}, {})",
        format_charging(battery.charging)
    );
    if let Some(mins) = battery.estimated_minutes {
        println!("Estimated remaining: {}h {}m", mins / 60, mins % 60);
    }
}

fn print_payload(payload: &IpcPayload) {
    match payload {
        IpcPayload::Pong => println!("pong"),
        IpcPayload::Ack => println!("ok"),
        IpcPayload::Profiles(list) => {
            for name in list {
                println!("{name}");
            }
        }
        IpcPayload::Battery(battery) => print_battery(battery),
        IpcPayload::Status(status) => {
            println!("Active profile: {}", status.active_profile);
            println!(
                "G733: {}",
                if status.g733.connected {
                    "connected"
                } else {
                    "disconnected"
                }
            );
            if status.g733.connected || status.g733.battery.percentage.is_some() {
                print_battery(&status.g733.battery);
            }
            println!(
                "G403 HERO: {}",
                if status.g403.connected {
                    "connected"
                } else {
                    "disconnected"
                }
            );
            if let Some(dpi) = status.g403.active_dpi {
                println!("G403 DPI: {dpi}");
            }
            if !status.g403.dpi_stages.is_empty() {
                let stages: Vec<String> = status
                    .g403
                    .dpi_stages
                    .iter()
                    .map(ToString::to_string)
                    .collect();
                println!("G403 DPI stages: {}", stages.join(", "));
            }
            if let Some(rate) = status.g403.polling_rate_hz {
                println!("G403 Polling rate: {rate} Hz");
            }
            if let Some(profile) = status.g403.active_profile {
                println!("G403 Onboard profile: {profile}");
            }
        }
    }
}

fn main() {
    let cli = Cli::parse();
    let socket_path = cli.socket.unwrap_or_else(default_socket_path);
    let ipc_command = match build_ipc_command(cli.command) {
        Ok(cmd) => cmd,
        Err(err) => {
            eprintln!("error: {err}");
            process::exit(2);
        }
    };

    let response = match client::send_request(&socket_path, &IpcRequest::new(ipc_command)) {
        Ok(resp) => resp,
        Err(err) => {
            eprintln!("error: {err}");
            process::exit(1);
        }
    };

    if cli.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&response)
                .unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
        );
        if response.result.is_err() {
            process::exit(1);
        }
        return;
    }

    match response.result {
        Ok(payload) => print_payload(&payload),
        Err(err) => {
            eprintln!("error [{}]: {}", err.code, err.message);
            process::exit(1);
        }
    }
}
