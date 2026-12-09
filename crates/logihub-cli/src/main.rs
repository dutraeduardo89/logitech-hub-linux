//! Beginner-friendly command-line client for Logitech Hub Linux (`logihub`).

mod client;

use std::path::PathBuf;
use std::process;

use clap::{Parser, Subcommand};
use logihub_core::ipc::{IpcCommand, IpcPayload, IpcRequest, default_socket_path};
use logihub_core::models::{BatteryState, ChargingState, RgbConfig, RgbEffect};

#[derive(Debug, Parser)]
#[command(
    name = "logihub",
    version,
    about = "Logitech Hub Linux — manage G733 headset, G403 HERO mouse, audio, RGB, and profiles",
    long_about = "Logitech Hub Linux CLI communicates with logihub-daemon over a Unix socket to inspect battery telemetry, control PipeWire audio/mic, configure DPI/buttons, and manage RGB lighting.",
    after_help = "Examples:\n  logihub status\n  logihub battery\n  logihub audio volume 65\n  logihub led g733 --effect breathing --color \"#FFAA00\" --speed 6\n  logihub dpi 800\n  logihub profile load gaming"
)]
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
    /// Show overall device, audio, and profile status.
    Status,
    /// Quick shortcut to read G733 headset battery and remaining runtime.
    Battery,
    /// Control PipeWire audio output and microphone volume/mute/routing.
    Audio {
        #[command(subcommand)]
        action: AudioAction,
    },
    /// Quick shortcut to configure RGB lighting on `g733`, `g403`, or `all`/`sync`.
    Led {
        /// Target device (`g733`, `g403`, `all`, or `sync`).
        device: String,
        /// Lighting effect (`fixed`, `breathing`, `cycle`, `battery_reactive`, `off`).
        #[arg(long)]
        effect: String,
        /// Hexadecimal color (e.g. `#00B4D8`).
        #[arg(long)]
        color: Option<String>,
        /// Animation speed (1-10).
        #[arg(long, default_value_t = 5)]
        speed: u8,
    },
    /// Quick shortcut to set G403 HERO active DPI.
    Dpi {
        /// Target DPI (e.g. 800, 1600, 3600).
        dpi: u16,
    },
    /// Logitech G733 LIGHTSPEED headset controls.
    G733 {
        #[command(subcommand)]
        action: G733Action,
    },
    /// Logitech G403 HERO gaming mouse controls.
    G403 {
        #[command(subcommand)]
        action: G403Action,
    },
    /// Manage configuration profiles.
    Profile {
        #[command(subcommand)]
        action: ProfileAction,
    },
    /// Reset all profiles, DPI, RGB, headset, and notification settings to factory defaults.
    Reset,
    /// Run the background hardware daemon (`logihub daemon`).
    Daemon,
    /// Run the system tray indicator (`logihub tray`).
    Tray,
}

#[derive(Debug, Subcommand)]
enum AudioAction {
    /// Set default output speaker/headset volume (0-100).
    Volume {
        /// Volume percentage (0-100).
        percent: u8,
    },
    /// Mute default audio output.
    Mute,
    /// Unmute default audio output.
    Unmute,
    /// Set microphone input volume (0-100).
    MicVolume {
        /// Microphone percentage (0-100).
        percent: u8,
    },
    /// Mute microphone input.
    MicMute,
    /// Unmute microphone input.
    MicUnmute,
    /// List available PipeWire audio output sinks.
    Outputs,
    /// List available PipeWire microphone input sources.
    Inputs,
    /// Switch default audio output sink by PipeWire node ID.
    SetOutput {
        /// PipeWire sink node ID (see `logihub audio outputs`).
        id: u32,
    },
    /// Switch default microphone input source by PipeWire node ID.
    SetInput {
        /// PipeWire source node ID (see `logihub audio inputs`).
        id: u32,
    },
}

#[derive(Debug, Subcommand)]
enum G733Action {
    /// Read G733 battery telemetry.
    Battery,
    /// Set G733 sidetone level (0-100).
    Sidetone {
        /// Sidetone percentage (0-100).
        level: u8,
    },
    /// Set G733 auto-off inactivity timeout in minutes (0 disables).
    Timeout {
        /// Minutes before auto-off (0 = disabled).
        minutes: u8,
    },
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
    /// Remap a mouse button (`button 1`..`button 5`, `dpi_cycle_up`, `dpi_cycle_down`, `disabled`).
    Button {
        /// Zero-based button index (0..5).
        index: u8,
        /// Target action.
        action: String,
    },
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
    /// Load and apply a named profile across all devices.
    Load { name: String },
    /// Export a named profile to a TOML file.
    Export {
        /// Profile name.
        name: String,
        /// Output `.toml` file path.
        file: PathBuf,
    },
    /// Import a profile from a TOML file.
    Import {
        /// Input `.toml` file path.
        file: PathBuf,
    },
}

enum LocalOrIpc {
    Ipc(IpcCommand),
    ListOutputs,
    ListInputs,
    ExportTo(PathBuf, IpcCommand),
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
            ..defaults
        },
    })
}

fn resolve_command(command: Command) -> Result<LocalOrIpc, String> {
    let ipc = match command {
        Command::Status => IpcCommand::GetStatus,
        Command::Battery => IpcCommand::GetG733Battery,
        Command::Led {
            device,
            effect,
            color,
            speed,
        } => build_rgb_command(&device, &effect, color, speed)?,
        Command::Dpi { dpi } => IpcCommand::SetG403Dpi { dpi },
        Command::Audio { action } => match action {
            AudioAction::Volume { percent } => IpcCommand::SetOutputVolume { volume: percent },
            AudioAction::Mute => IpcCommand::SetOutputMute { muted: true },
            AudioAction::Unmute => IpcCommand::SetOutputMute { muted: false },
            AudioAction::MicVolume { percent } => IpcCommand::SetInputVolume { volume: percent },
            AudioAction::MicMute => IpcCommand::SetInputMute { muted: true },
            AudioAction::MicUnmute => IpcCommand::SetInputMute { muted: false },
            AudioAction::Outputs => return Ok(LocalOrIpc::ListOutputs),
            AudioAction::Inputs => return Ok(LocalOrIpc::ListInputs),
            AudioAction::SetOutput { id } => IpcCommand::SetDefaultOutput { id },
            AudioAction::SetInput { id } => IpcCommand::SetDefaultInput { id },
        },
        Command::G733 {
            action: G733Action::Battery,
        } => IpcCommand::GetG733Battery,
        Command::G733 {
            action: G733Action::Sidetone { level },
        } => IpcCommand::SetG733Sidetone { level },
        Command::G733 {
            action: G733Action::Timeout { minutes },
        } => IpcCommand::SetG733InactiveTimeout { minutes },
        Command::G733 {
            action:
                G733Action::Led {
                    effect,
                    color,
                    speed,
                },
        } => build_rgb_command("g733", &effect, color, speed)?,
        Command::G403 {
            action: G403Action::Dpi { dpi },
        } => IpcCommand::SetG403Dpi { dpi },
        Command::G403 {
            action: G403Action::Stages { stages },
        } => IpcCommand::SetG403DpiStages { stages },
        Command::G403 {
            action: G403Action::Rate { hz },
        } => IpcCommand::SetG403PollingRate { rate_hz: hz },
        Command::G403 {
            action: G403Action::Profile { index },
        } => IpcCommand::SetG403Profile { index },
        Command::G403 {
            action: G403Action::Button { index, action },
        } => IpcCommand::SetG403Button { index, action },
        Command::G403 {
            action:
                G403Action::Led {
                    effect,
                    color,
                    speed,
                },
        } => build_rgb_command("g403", &effect, color, speed)?,
        Command::Profile {
            action: ProfileAction::List,
        } => IpcCommand::ListProfiles,
        Command::Profile {
            action: ProfileAction::Load { name },
        } => IpcCommand::LoadProfile { name },
        Command::Profile {
            action: ProfileAction::Export { name, file },
        } => {
            return Ok(LocalOrIpc::ExportTo(
                file,
                IpcCommand::ExportProfile { name },
            ));
        }
        Command::Profile {
            action: ProfileAction::Import { file },
        } => {
            let toml_data = std::fs::read_to_string(&file)
                .map_err(|err| format!("failed to read {}: {err}", file.display()))?;
            IpcCommand::ImportProfile { toml_data }
        }
        Command::Reset => IpcCommand::ResetDefaults,
        Command::Daemon | Command::Tray => {
            unreachable!("handled before IPC resolution")
        }
    };
    Ok(LocalOrIpc::Ipc(ipc))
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
        let label = if battery.charging == ChargingState::Charging {
            "Estimated to full"
        } else {
            "Estimated remaining"
        };
        if mins >= 60 {
            println!("{label}: ~{}h {}m", mins / 60, mins % 60);
        } else {
            println!("{label}: ~{mins}m");
        }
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
        IpcPayload::ProfileToml(toml_text) | IpcPayload::ConfigToml(toml_text) => {
            println!("{toml_text}")
        }
        IpcPayload::Battery(battery) => print_battery(battery),
        IpcPayload::Status(status) => {
            println!("Active profile: {}", status.active_profile);
            println!(
                "G733: {}",
                if status.g733.connected {
                    "connected"
                } else {
                    "offline"
                }
            );
            if status.g733.connected || status.g733.battery.percentage.is_some() {
                print_battery(&status.g733.battery);
            }
            if let Some(st) = status.g733.sidetone {
                println!("G733 Sidetone: {st}%");
            }
            if let Some(tm) = status.g733.inactive_timeout_min {
                println!("G733 Auto-off: {tm} min");
            }

            let out_vol = status
                .audio
                .output_volume
                .map_or_else(|| "n/a".to_string(), |v| format!("{v}%"));
            let mic_vol = status
                .audio
                .input_volume
                .map_or_else(|| "n/a".to_string(), |v| format!("{v}%"));
            println!(
                "Audio: Out {out_vol}{} | Mic {mic_vol}{}",
                if status.audio.output_muted {
                    " [MUTED]"
                } else {
                    ""
                },
                if status.audio.input_muted {
                    " [MUTED]"
                } else {
                    ""
                }
            );

            println!(
                "G403 HERO: {}",
                if status.g403.connected {
                    "connected"
                } else {
                    "offline"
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
    match cli.command {
        Command::Daemon => {
            logihub_daemon::run_daemon();
            return;
        }
        Command::Tray => {
            logihub_tray::run_tray();
            return;
        }
        _ => {}
    }
    let socket_path = cli.socket.unwrap_or_else(default_socket_path);
    let resolved = match resolve_command(cli.command) {
        Ok(cmd) => cmd,
        Err(err) => {
            eprintln!("error: {err}");
            process::exit(2);
        }
    };

    let (ipc_command, list_mode, export_path) = match resolved {
        LocalOrIpc::Ipc(cmd) => (cmd, None, None),
        LocalOrIpc::ListOutputs => (IpcCommand::GetStatus, Some(true), None),
        LocalOrIpc::ListInputs => (IpcCommand::GetStatus, Some(false), None),
        LocalOrIpc::ExportTo(path, cmd) => (cmd, None, Some(path)),
    };

    let response = match client::send_request(&socket_path, &IpcRequest::new(ipc_command)) {
        Ok(resp) => resp,
        Err(err) => {
            eprintln!("error: {err}");
            eprintln!(
                "hint: start the daemon with `systemctl --user start logitech-hub-linux.service` or `logihub-daemon`"
            );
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

    match (response.result, list_mode, export_path) {
        (Ok(IpcPayload::ProfileToml(toml_text)), _, Some(path)) => {
            if let Err(err) = std::fs::write(&path, toml_text) {
                eprintln!("error: failed to write {}: {err}", path.display());
                process::exit(1);
            }
            println!("exported profile to {}", path.display());
        }
        (Ok(IpcPayload::Status(status)), Some(true), _) => {
            for node in status.audio.outputs {
                let mark = if node.is_default { "*" } else { " " };
                println!("{mark} {:>3}  {}", node.id, node.name);
            }
        }
        (Ok(IpcPayload::Status(status)), Some(false), _) => {
            for node in status.audio.inputs {
                let mark = if node.is_default { "*" } else { " " };
                println!("{mark} {:>3}  {}", node.id, node.name);
            }
        }
        (Ok(payload), _, _) => print_payload(&payload),
        (Err(err), _, _) => {
            eprintln!("error [{}]: {}", err.code, err.message);
            process::exit(1);
        }
    }
}
