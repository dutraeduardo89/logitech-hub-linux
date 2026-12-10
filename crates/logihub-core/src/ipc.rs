//! Versioned JSON-over-Unix-Socket IPC protocol definitions and client helper.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::LogiHubError;
use crate::models::{
    AutoProfileSettings, BatteryState, DeviceStatus, NotificationSettings, RgbConfig,
};

/// Current IPC wire protocol version.
pub const IPC_PROTOCOL_VERSION: u32 = 1;

/// Returns the default Unix domain socket path (`/run/user/$UID/logitech-hub-linux.sock`).
pub fn default_socket_path() -> PathBuf {
    if let Ok(runtime_dir) = std::env::var("XDG_RUNTIME_DIR")
        && !runtime_dir.is_empty()
    {
        return PathBuf::from(runtime_dir).join("logitech-hub-linux.sock");
    }
    PathBuf::from("/tmp/logitech-hub-linux.sock")
}

/// Top-level IPC request envelope sent from clients to `logihub-daemon`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcRequest {
    /// Protocol version number.
    pub version: u32,
    /// Command to execute.
    pub command: IpcCommand,
}

impl IpcRequest {
    /// Creates a new versioned request for `command`.
    pub fn new(command: IpcCommand) -> Self {
        Self {
            version: IPC_PROTOCOL_VERSION,
            command,
        }
    }
}

/// Supported commands accepted by `logihub-daemon`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcCommand {
    /// Health check.
    Ping,
    /// Query full status of all devices and active profile.
    GetStatus,
    /// Query G733 battery telemetry.
    GetG733Battery,
    /// Set G733 sidetone level (0-100).
    SetG733Sidetone {
        /// Sidetone level.
        level: u8,
    },
    /// Set G733 inactivity auto-off timeout in minutes (0 disables).
    SetG733InactiveTimeout {
        /// Timeout in minutes.
        minutes: u8,
    },
    /// Set G403 active DPI.
    SetG403Dpi {
        /// Target DPI value.
        dpi: u16,
    },
    /// Configure G403 DPI stages.
    SetG403DpiStages {
        /// Ordered DPI stages.
        stages: Vec<u16>,
    },
    /// Set G403 USB polling rate in Hz.
    SetG403PollingRate {
        /// Target polling rate in Hz.
        rate_hz: u16,
    },
    /// Switch G403 onboard profile by index.
    SetG403Profile {
        /// Zero-based onboard profile index.
        index: u8,
    },
    /// Apply RGB configuration to a named device (`g733`, `g403`, or `all`/`sync` in parallel).
    SetRgb {
        /// Target device identifier (`g733`, `g403`, `all`, or `sync`).
        device: String,
        /// Desired RGB settings.
        config: RgbConfig,
    },
    /// Enable or disable cross-device LIGHTSYNC RGB synchronization on the active profile.
    SetSyncLightsyncDevices {
        /// Whether all RGB devices mirror effect, color, brightness, and speed.
        enabled: bool,
        /// Optional reference device (`g733` or `g403`) used as the synced theme when enabling.
        #[serde(default)]
        source_device: Option<String>,
    },
    /// List available profile names.
    ListProfiles,
    /// Load and apply a named profile.
    LoadProfile {
        /// Profile name.
        name: String,
    },
    /// Set default audio output sink volume (0-100).
    SetOutputVolume {
        /// Target volume percentage.
        volume: u8,
    },
    /// Mute or unmute default/G733 audio output sink.
    SetOutputMute {
        /// Whether to mute output.
        muted: bool,
    },
    /// Toggle mute on default/G733 audio output sink.
    ToggleOutputMute,
    /// Set default/G733 microphone input source volume (0-100).
    SetInputVolume {
        /// Target volume percentage.
        volume: u8,
    },
    /// Mute or unmute default/G733 microphone input source.
    SetInputMute {
        /// Whether to mute microphone.
        muted: bool,
    },
    /// Toggle mute on default/G733 microphone input source.
    ToggleInputMute,
    /// Select or clear the EasyEffects EQ preset for the active profile.
    SetEqPreset {
        /// Preset name (or `None` to clear).
        preset: Option<String>,
    },
    /// Switch default audio output sink by PipeWire node ID.
    SetDefaultOutput {
        /// PipeWire sink node ID.
        id: u32,
    },
    /// Switch default audio input source by PipeWire node ID.
    SetDefaultInput {
        /// PipeWire source node ID.
        id: u32,
    },
    /// Remap a G403 HERO button via native HID++ 2.0 (`0x8100`) with `ratbagd` fallback.
    SetG403Button {
        /// Zero-based button index.
        index: u8,
        /// Target action (`button 1`..`button 5`, `dpi_cycle_up`, `dpi_cycle_down`, `disabled`).
        action: String,
    },
    /// Update and persist desktop battery notification settings.
    UpdateNotificationSettings {
        /// New notification preferences.
        settings: NotificationSettings,
    },
    /// Update and persist Auto-Profile Switching settings and ordered app rules.
    UpdateAutoProfileSettings {
        /// New Auto-Profile Switching configuration.
        settings: AutoProfileSettings,
    },
    /// Subscribe to real-time `DeviceStatus` push events over the Unix socket.
    Subscribe,
    /// Subscribe to real-time `DeviceStatus` push events from the desktop GUI.
    SubscribeGui,
    /// Export a named profile as TOML.
    ExportProfile {
        /// Profile name to export.
        name: String,
    },
    /// Import and save a TOML profile definition.
    ImportProfile {
        /// TOML-serialized `Profile` text.
        toml_data: String,
    },
    /// Export the full `config.toml` configuration as TOML.
    ExportConfig,
    /// Validate, persist, and apply a full `config.toml` configuration from TOML.
    ImportConfig {
        /// TOML-serialized `AppConfig` text.
        toml_data: String,
    },
    /// Reset all profiles, device settings, and notifications to factory defaults and reapply.
    ResetDefaults,
}

/// Top-level IPC response envelope returned by `logihub-daemon`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcResponse {
    /// Protocol version number.
    pub version: u32,
    /// Success payload or structured error.
    pub result: Result<IpcPayload, IpcError>,
}

impl IpcResponse {
    /// Creates a successful response wrapping `payload`.
    pub fn ok(payload: IpcPayload) -> Self {
        Self {
            version: IPC_PROTOCOL_VERSION,
            result: Ok(payload),
        }
    }

    /// Creates an error response with `code` and `message`.
    pub fn err(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            version: IPC_PROTOCOL_VERSION,
            result: Err(IpcError {
                code: code.into(),
                message: message.into(),
            }),
        }
    }
}

/// Data payloads returned by successful IPC requests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum IpcPayload {
    /// Response to `Ping`.
    Pong,
    /// Full device status snapshot.
    Status(Box<DeviceStatus>),
    /// G733 battery telemetry.
    Battery(BatteryState),
    /// Available profile names.
    Profiles(Vec<String>),
    /// Exported TOML profile payload.
    ProfileToml(String),
    /// Exported TOML full configuration payload (`config.toml`).
    ConfigToml(String),
    /// Generic command acknowledgement.
    Ack,
}

/// Structured IPC error returned to clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcError {
    /// Machine-readable error code.
    pub code: String,
    /// Human-readable error message.
    pub message: String,
}

const CLIENT_TIMEOUT: Duration = Duration::from_secs(5);

/// Sends a single JSON-line `IpcRequest` to `socket_path` and returns the decoded `IpcResponse`.
pub fn send_ipc_request(
    socket_path: &Path,
    request: &IpcRequest,
) -> Result<IpcResponse, LogiHubError> {
    if !socket_path.exists() {
        return Err(LogiHubError::Ipc(format!(
            "daemon socket not found at {} (is logihub-daemon running?)",
            socket_path.display()
        )));
    }

    let mut stream = UnixStream::connect(socket_path).map_err(|err| {
        LogiHubError::Ipc(format!(
            "failed to connect to daemon at {}: {err}",
            socket_path.display()
        ))
    })?;

    stream.set_read_timeout(Some(CLIENT_TIMEOUT))?;
    stream.set_write_timeout(Some(CLIENT_TIMEOUT))?;

    let mut payload = serde_json::to_string(request)
        .map_err(|err| LogiHubError::Serialization(err.to_string()))?;
    payload.push('\n');
    stream.write_all(payload.as_bytes())?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let read = reader.read_line(&mut line)?;
    if read == 0 {
        return Err(LogiHubError::Ipc(
            "daemon closed the connection without responding".to_string(),
        ));
    }

    serde_json::from_str::<IpcResponse>(line.trim_end())
        .map_err(|err| LogiHubError::Serialization(format!("invalid daemon response: {err}")))
}

/// Connects to `socket_path`, sends `IpcCommand::Subscribe`, and invokes `on_status` for every
/// pushed `DeviceStatus` snapshot until `on_status` returns `false` or the stream ends.
pub fn subscribe_ipc_events(
    socket_path: &Path,
    on_status: impl FnMut(DeviceStatus) -> bool,
) -> Result<(), LogiHubError> {
    subscribe_ipc_with_command(socket_path, IpcCommand::Subscribe, on_status)
}

/// Connects to `socket_path`, sends `IpcCommand::SubscribeGui`, and invokes `on_status` for
/// every pushed `DeviceStatus` snapshot until `on_status` returns `false` or the stream ends.
pub fn subscribe_ipc_gui_events(
    socket_path: &Path,
    on_status: impl FnMut(DeviceStatus) -> bool,
) -> Result<(), LogiHubError> {
    subscribe_ipc_with_command(socket_path, IpcCommand::SubscribeGui, on_status)
}

fn subscribe_ipc_with_command(
    socket_path: &Path,
    command: IpcCommand,
    mut on_status: impl FnMut(DeviceStatus) -> bool,
) -> Result<(), LogiHubError> {
    if !socket_path.exists() {
        return Err(LogiHubError::Ipc(format!(
            "daemon socket not found at {}",
            socket_path.display()
        )));
    }

    let mut stream = UnixStream::connect(socket_path).map_err(|err| {
        LogiHubError::Ipc(format!(
            "failed to connect to daemon at {}: {err}",
            socket_path.display()
        ))
    })?;

    stream.set_write_timeout(Some(CLIENT_TIMEOUT))?;
    let mut req = serde_json::to_string(&IpcRequest::new(command))
        .map_err(|err| LogiHubError::Serialization(err.to_string()))?;
    req.push('\n');
    stream.write_all(req.as_bytes())?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    loop {
        line.clear();
        let read = reader.read_line(&mut line)?;
        if read == 0 {
            return Ok(());
        }
        let resp = serde_json::from_str::<IpcResponse>(line.trim_end())
            .map_err(|err| LogiHubError::Serialization(format!("invalid push event: {err}")))?;
        match resp.result {
            Ok(IpcPayload::Status(status)) => {
                if !on_status(*status) {
                    return Ok(());
                }
            }
            Ok(_) => {}
            Err(err) => {
                return Err(LogiHubError::Ipc(format!("{}: {}", err.code, err.message)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ChargingState;

    #[test]
    fn request_round_trip() {
        let req = IpcRequest::new(IpcCommand::SetG403Dpi { dpi: 800 });
        let json = serde_json::to_string(&req).expect("serialize request");
        let decoded: IpcRequest = serde_json::from_str(&json).expect("deserialize request");
        assert_eq!(decoded, req);
    }

    #[test]
    fn ok_response_round_trip() {
        let resp = IpcResponse::ok(IpcPayload::Battery(BatteryState {
            voltage_mv: Some(3920),
            percentage: Some(74),
            charging: ChargingState::Discharging,
            estimated_minutes: Some(610),
            estimated_charge_minutes: None,
        }));
        let json = serde_json::to_string(&resp).expect("serialize ok response");
        let decoded: IpcResponse = serde_json::from_str(&json).expect("deserialize ok response");
        assert_eq!(decoded, resp);
    }

    #[test]
    fn err_response_round_trip() {
        let resp = IpcResponse::err("device_offline", "G733 headset not connected");
        let json = serde_json::to_string(&resp).expect("serialize err response");
        let decoded: IpcResponse = serde_json::from_str(&json).expect("deserialize err response");
        assert_eq!(decoded, resp);
    }

    #[test]
    fn sync_lightsync_devices_command_and_status_round_trip() {
        let req = IpcRequest::new(IpcCommand::SetSyncLightsyncDevices {
            enabled: true,
            source_device: Some("g403".into()),
        });
        let json = serde_json::to_string(&req).expect("serialize sync request");
        let decoded: IpcRequest = serde_json::from_str(&json).expect("deserialize sync request");
        assert_eq!(decoded, req);

        // Missing optional source_device deserializes cleanly.
        let minimal =
            r#"{"version":1,"command":{"type":"set_sync_lightsync_devices","enabled":false}}"#;
        let decoded_min: IpcRequest = serde_json::from_str(minimal).expect("minimal sync request");
        assert_eq!(
            decoded_min.command,
            IpcCommand::SetSyncLightsyncDevices {
                enabled: false,
                source_device: None
            }
        );

        let status = DeviceStatus {
            active_profile: "gaming".into(),
            sync_lightsync_devices: true,
            ..DeviceStatus::default()
        };
        let status_resp = IpcResponse::ok(IpcPayload::Status(Box::new(status)));
        let status_json = serde_json::to_string(&status_resp).expect("serialize status");
        let decoded_status: IpcResponse =
            serde_json::from_str(&status_json).expect("deserialize status");
        assert_eq!(decoded_status, status_resp);
    }
}
