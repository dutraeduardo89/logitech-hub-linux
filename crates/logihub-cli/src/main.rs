//! Beginner-friendly command-line client for Logitech Hub Linux (`logihub`).

mod client;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process;

use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use logihub_core::ipc::{IpcCommand, IpcPayload, IpcRequest, default_socket_path};
use logihub_core::models::{BatteryState, ChargingState, RgbConfig, RgbEffect};

#[derive(Debug, Parser)]
#[command(
    name = "logihub",
    version,
    about = "Logitech Hub Linux — manage G733 headset, G403 HERO mouse, audio, RGB, and profiles",
    long_about = "Logitech Hub Linux CLI communicates with logihub-daemon over a Unix socket to inspect battery telemetry, control PipeWire audio/mic, configure DPI/buttons, and manage RGB lighting.",
    after_help = "Examples:\n  logihub status\n  logihub battery\n  logihub audio volume 65\n  logihub led g733 --effect breathing --color \"#FFAA00\" --brightness 80 --speed 6\n  logihub led all --effect cycle --brightness 90 --speed 7 --json\n  logihub led --sync-devices true --json\n  logihub dpi 800\n  logihub profile load gaming"
)]
struct Cli {
    /// Override the daemon Unix socket path.
    #[arg(long, global = true)]
    socket: Option<PathBuf>,

    /// Output structured JSON responses on stdout (and JSON errors on stderr).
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
    /// Quick shortcut to configure RGB lighting (`led`/`rgb`) on `g733`, `g403`, or `all`/`sync`.
    #[command(alias = "rgb")]
    Led {
        /// Target device (`g733`, `g403`, `all`, or `sync`), or optional reference device with `--sync-devices`.
        device: Option<String>,
        /// Lighting effect (`fixed`, `breathing`, `cycle`, `battery_reactive`, `off`).
        #[arg(long)]
        effect: Option<String>,
        /// Hexadecimal color (e.g. `#00B4D8`).
        #[arg(long)]
        color: Option<String>,
        /// Lighting brightness percentage (0-100).
        #[arg(long, default_value_t = 100)]
        brightness: u8,
        /// Animation speed (1-10).
        #[arg(long, default_value_t = 5)]
        speed: u8,
        /// Enable (`true`) or disable (`false`) persistent cross-device LIGHTSYNC sync.
        #[arg(long)]
        sync_devices: Option<bool>,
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
        #[arg(long, default_value_t = 100)]
        brightness: u8,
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
        #[arg(long, default_value_t = 100)]
        brightness: u8,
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
    brightness: u8,
    speed: u8,
) -> Result<IpcCommand, String> {
    let parsed_effect = parse_effect(effect)?;
    let clamped_brightness = brightness.min(100);
    let defaults = RgbConfig::default();
    Ok(IpcCommand::SetRgb {
        device: device.to_string(),
        config: RgbConfig {
            enabled: parsed_effect != RgbEffect::Off && clamped_brightness > 0,
            effect: parsed_effect,
            color_hex: color.unwrap_or(defaults.color_hex),
            speed: speed.clamp(1, 10),
            battery_reactive: parsed_effect == RgbEffect::BatteryReactive,
            brightness: clamped_brightness,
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
            brightness,
            speed,
            sync_devices,
        } => {
            if let Some(enabled) = sync_devices {
                let source_device = device.and_then(|d| {
                    let norm = d.trim().to_ascii_lowercase();
                    if norm == "all" || norm == "sync" || norm.is_empty() {
                        None
                    } else {
                        Some(norm)
                    }
                });
                IpcCommand::SetSyncLightsyncDevices {
                    enabled,
                    source_device,
                }
            } else {
                let target = device.ok_or_else(|| {
                    "missing device (`g733`, `g403`, `all`, or `sync`) or `--sync-devices <true|false>`".to_string()
                })?;
                let ef = effect.ok_or_else(|| {
                    "missing `--effect` (`fixed`, `breathing`, `cycle`, `battery_reactive`, `off`)"
                        .to_string()
                })?;
                build_rgb_command(&target, &ef, color, brightness, speed)?
            }
        }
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
                    brightness,
                    speed,
                },
        } => build_rgb_command("g733", &effect, color, brightness, speed)?,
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
                    brightness,
                    speed,
                },
        } => build_rgb_command("g403", &effect, color, brightness, speed)?,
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
    if let Some(mins) = if battery.charging == ChargingState::Charging {
        battery
            .estimated_charge_minutes
            .or(battery.estimated_minutes)
    } else {
        battery.estimated_minutes
    } {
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
                "LIGHTSYNC Sync: {}",
                if status.sync_lightsync_devices {
                    "on"
                } else {
                    "off"
                }
            );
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

fn parse_cli_from<I, T>(args: I) -> Result<Cli, (clap::Error, bool)>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let args_vec: Vec<OsString> = args.into_iter().map(Into::into).collect();
    let has_json = args_vec.iter().any(|a| a == "--json");

    let mut cmd = Cli::command();
    if has_json {
        cmd = cmd.color(clap::ColorChoice::Never);
    }

    let matches = match cmd.try_get_matches_from(&args_vec) {
        Ok(m) => m,
        Err(e) => return Err((e, has_json)),
    };

    Cli::from_arg_matches(&matches).map_err(|e| (e, has_json))
}

fn format_json_error(code: Option<&str>, message: &str) -> String {
    let mut map = serde_json::Map::new();
    map.insert("ok".to_string(), serde_json::Value::Bool(false));
    if let Some(code) = code {
        map.insert(
            "code".to_string(),
            serde_json::Value::String(code.to_string()),
        );
    }
    map.insert(
        "error".to_string(),
        serde_json::Value::String(message.to_string()),
    );
    serde_json::Value::Object(map).to_string()
}

fn format_json_payload(
    payload: &IpcPayload,
    list_mode: Option<bool>,
    export_path: Option<&Path>,
) -> Result<String, String> {
    let value = match (list_mode, export_path, payload) {
        (Some(true), _, IpcPayload::Status(status)) => serde_json::json!({
            "ok": true,
            "type": "audio_outputs",
            "data": status.audio.outputs,
        }),
        (Some(false), _, IpcPayload::Status(status)) => serde_json::json!({
            "ok": true,
            "type": "audio_inputs",
            "data": status.audio.inputs,
        }),
        (_, Some(path), _) => serde_json::json!({
            "ok": true,
            "type": "profile_exported",
            "data": { "path": path.display().to_string() },
        }),
        _ => {
            let mut val = serde_json::to_value(payload).map_err(|err| err.to_string())?;
            if let Some(obj) = val.as_object_mut() {
                obj.insert("ok".to_string(), serde_json::Value::Bool(true));
            }
            val
        }
    };
    serde_json::to_string(&value).map_err(|err| err.to_string())
}

fn emit_error(
    json: bool,
    code: Option<&str>,
    message: &str,
    hint: Option<&str>,
    exit_code: i32,
) -> ! {
    if json {
        eprintln!("{}", format_json_error(code, message));
    } else {
        match code {
            Some(c) if c != "daemon_unavailable" => eprintln!("error [{c}]: {message}"),
            _ => eprintln!("error: {message}"),
        }
        if let Some(h) = hint {
            eprintln!("hint: {h}");
        }
    }
    process::exit(exit_code);
}

fn main() {
    let cli = match parse_cli_from(std::env::args_os()) {
        Ok(cli) => cli,
        Err((err, has_json)) => {
            if has_json && err.use_stderr() {
                emit_error(true, Some("invalid_args"), err.to_string().trim(), None, 2);
            }
            err.exit();
        }
    };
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
        Err(err) => emit_error(cli.json, None, &err, None, 2),
    };

    let (ipc_command, list_mode, export_path) = match resolved {
        LocalOrIpc::Ipc(cmd) => (cmd, None, None),
        LocalOrIpc::ListOutputs => (IpcCommand::GetStatus, Some(true), None),
        LocalOrIpc::ListInputs => (IpcCommand::GetStatus, Some(false), None),
        LocalOrIpc::ExportTo(path, cmd) => (cmd, None, Some(path)),
    };

    let response = match client::send_request(&socket_path, &IpcRequest::new(ipc_command)) {
        Ok(resp) => resp,
        Err(err) => emit_error(
            cli.json,
            Some("daemon_unavailable"),
            &err,
            Some(
                "start the daemon with `systemctl --user start logitech-hub-linux.service` or `logihub-daemon`",
            ),
            1,
        ),
    };

    let payload = match response.result {
        Ok(payload) => payload,
        Err(err) => emit_error(cli.json, Some(&err.code), &err.message, None, 1),
    };

    if let (IpcPayload::ProfileToml(toml_text), Some(path)) = (&payload, export_path.as_ref())
        && let Err(err) = std::fs::write(path, toml_text)
    {
        emit_error(
            cli.json,
            None,
            &format!("failed to write {}: {err}", path.display()),
            None,
            1,
        );
    }

    if cli.json {
        match format_json_payload(&payload, list_mode, export_path.as_deref()) {
            Ok(json_out) => println!("{json_out}"),
            Err(err) => emit_error(true, None, &err, None, 1),
        }
        return;
    }

    match (payload, list_mode, export_path) {
        (IpcPayload::ProfileToml(_), _, Some(path)) => {
            println!("exported profile to {}", path.display());
        }
        (IpcPayload::Status(status), Some(true), _) => {
            for node in status.audio.outputs {
                let mark = if node.is_default { "*" } else { " " };
                println!("{mark} {:>3}  {}", node.id, node.name);
            }
        }
        (IpcPayload::Status(status), Some(false), _) => {
            for node in status.audio.inputs {
                let mark = if node.is_default { "*" } else { " " };
                println!("{mark} {:>3}  {}", node.id, node.name);
            }
        }
        (payload, _, _) => print_payload(&payload),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use logihub_core::models::{AudioNode, DeviceStatus};
    use serde_json::Value;

    fn assert_no_ansi(s: &str) {
        assert!(
            !s.contains('\x1b'),
            "string contains ANSI escape codes: {s}"
        );
    }

    fn parse_json(s: &str) -> Value {
        serde_json::from_str(s).expect("valid JSON")
    }

    #[test]
    fn parse_json_flag_before_and_after_subcommands() {
        let before = parse_cli_from(["logihub", "--json", "status"]).unwrap();
        assert!(before.json);
        assert!(matches!(before.command, Command::Status));

        let after = parse_cli_from(["logihub", "status", "--json"]).unwrap();
        assert!(after.json);
        assert!(matches!(after.command, Command::Status));

        let outputs = parse_cli_from(["logihub", "audio", "outputs", "--json"]).unwrap();
        assert!(outputs.json);
        assert!(matches!(
            outputs.command,
            Command::Audio {
                action: AudioAction::Outputs
            }
        ));

        let g733 = parse_cli_from(["logihub", "--json", "g733", "battery"]).unwrap();
        assert!(g733.json);
        assert!(matches!(
            g733.command,
            Command::G733 {
                action: G733Action::Battery
            }
        ));

        let g403 = parse_cli_from(["logihub", "g403", "dpi", "1600", "--json"]).unwrap();
        assert!(g403.json);
        assert!(matches!(
            g403.command,
            Command::G403 {
                action: G403Action::Dpi { dpi: 1600 }
            }
        ));

        let export = parse_cli_from([
            "logihub",
            "profile",
            "export",
            "gaming",
            "/tmp/p.toml",
            "--json",
        ])
        .unwrap();
        assert!(export.json);
        assert!(matches!(
            export.command,
            Command::Profile {
                action: ProfileAction::Export { name, file }
            } if name == "gaming" && file == Path::new("/tmp/p.toml")
        ));
    }

    #[test]
    fn parse_invalid_arg_with_json_has_no_ansi() {
        let (err, has_json) = parse_cli_from(["logihub", "--json", "dpi", "abc"]).unwrap_err();
        assert!(has_json);
        assert!(err.use_stderr());
        assert_no_ansi(&err.to_string());
    }

    #[test]
    fn format_json_payload_covers_success_variants() {
        let pong = format_json_payload(&IpcPayload::Pong, None, None).unwrap();
        assert_no_ansi(&pong);
        let v = parse_json(&pong);
        assert_eq!(v["ok"], true);
        assert_eq!(v["type"], "pong");

        let ack = format_json_payload(&IpcPayload::Ack, None, None).unwrap();
        assert_no_ansi(&ack);
        let v = parse_json(&ack);
        assert_eq!(v["ok"], true);
        assert_eq!(v["type"], "ack");

        let battery = format_json_payload(
            &IpcPayload::Battery(BatteryState {
                percentage: Some(85),
                voltage_mv: Some(4100),
                charging: ChargingState::Discharging,
                estimated_minutes: Some(420),
                estimated_charge_minutes: None,
            }),
            None,
            None,
        )
        .unwrap();
        assert_no_ansi(&battery);
        let v = parse_json(&battery);
        assert_eq!(v["ok"], true);
        assert_eq!(v["type"], "battery");
        assert_eq!(v["data"]["percentage"], 85);

        let profiles = format_json_payload(
            &IpcPayload::Profiles(vec!["gaming".into(), "default".into()]),
            None,
            None,
        )
        .unwrap();
        assert_no_ansi(&profiles);
        let v = parse_json(&profiles);
        assert_eq!(v["ok"], true);
        assert_eq!(v["type"], "profiles");
        assert_eq!(v["data"][0], "gaming");

        let mut status = DeviceStatus {
            active_profile: "gaming".into(),
            ..Default::default()
        };
        status.audio.outputs = vec![AudioNode {
            id: 42,
            name: "G733".into(),
            is_default: true,
        }];
        status.audio.inputs = vec![AudioNode {
            id: 43,
            name: "G733 Mic".into(),
            is_default: true,
        }];
        let status_payload = IpcPayload::Status(Box::new(status));

        let full_status = format_json_payload(&status_payload, None, None).unwrap();
        assert_no_ansi(&full_status);
        let v = parse_json(&full_status);
        assert_eq!(v["ok"], true);
        assert_eq!(v["type"], "status");
        assert_eq!(v["data"]["active_profile"], "gaming");

        let outputs = format_json_payload(&status_payload, Some(true), None).unwrap();
        assert_no_ansi(&outputs);
        let v = parse_json(&outputs);
        assert_eq!(v["ok"], true);
        assert_eq!(v["type"], "audio_outputs");
        assert_eq!(v["data"][0]["id"], 42);

        let inputs = format_json_payload(&status_payload, Some(false), None).unwrap();
        assert_no_ansi(&inputs);
        let v = parse_json(&inputs);
        assert_eq!(v["ok"], true);
        assert_eq!(v["type"], "audio_inputs");
        assert_eq!(v["data"][0]["id"], 43);

        let exported = format_json_payload(
            &IpcPayload::ProfileToml("name = \"gaming\"".into()),
            None,
            Some(Path::new("/tmp/gaming.toml")),
        )
        .unwrap();
        assert_no_ansi(&exported);
        let v = parse_json(&exported);
        assert_eq!(v["ok"], true);
        assert_eq!(v["type"], "profile_exported");
        assert_eq!(v["data"]["path"], "/tmp/gaming.toml");
    }

    #[test]
    fn format_json_error_is_valid_json_without_ansi() {
        let plain = format_json_error(None, "invalid RGB effect");
        assert_no_ansi(&plain);
        let v = parse_json(&plain);
        assert_eq!(v["ok"], false);
        assert_eq!(v["error"], "invalid RGB effect");
        assert!(v.get("code").is_none());

        let coded = format_json_error(Some("daemon_unavailable"), "socket not found");
        assert_no_ansi(&coded);
        let v = parse_json(&coded);
        assert_eq!(v["ok"], false);
        assert_eq!(v["code"], "daemon_unavailable");
        assert_eq!(v["error"], "socket not found");
    }

    #[test]
    fn rgb_and_sync_cli_commands_parse_and_serialize_json_cleanly() {
        let cli = parse_cli_from([
            "logihub",
            "rgb",
            "all",
            "--effect",
            "breathing",
            "--color",
            "#FF2A54",
            "--brightness",
            "80",
            "--speed",
            "7",
            "--json",
        ])
        .unwrap();
        assert!(cli.json);
        let LocalOrIpc::Ipc(cmd) = resolve_command(cli.command).unwrap() else {
            panic!("expected IPC command");
        };
        assert_eq!(
            cmd,
            IpcCommand::SetRgb {
                device: "all".into(),
                config: RgbConfig {
                    enabled: true,
                    effect: RgbEffect::Breathing,
                    color_hex: "#FF2A54".into(),
                    speed: 7,
                    battery_reactive: false,
                    brightness: 80,
                    sync_zones: true,
                    secondary_color_hex: None,
                },
            }
        );

        let sync_cli =
            parse_cli_from(["logihub", "led", "g403", "--sync-devices", "true", "--json"]).unwrap();
        assert!(sync_cli.json);
        let LocalOrIpc::Ipc(sync_cmd) = resolve_command(sync_cli.command).unwrap() else {
            panic!("expected IPC command");
        };
        assert_eq!(
            sync_cmd,
            IpcCommand::SetSyncLightsyncDevices {
                enabled: true,
                source_device: Some("g403".into()),
            }
        );

        let status = DeviceStatus {
            active_profile: "gaming".into(),
            sync_lightsync_devices: true,
            ..Default::default()
        };
        let json_out =
            format_json_payload(&IpcPayload::Status(Box::new(status)), None, None).unwrap();
        assert_no_ansi(&json_out);
        let parsed = parse_json(&json_out);
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["data"]["sync_lightsync_devices"], true);
    }
}
