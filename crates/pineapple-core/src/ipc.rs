//! Versioned JSON-over-Unix-Socket IPC protocol definitions and client helper.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::PineappleError;
use crate::models::{BatteryState, DeviceStatus, RgbConfig};

/// Current IPC wire protocol version.
pub const IPC_PROTOCOL_VERSION: u32 = 1;

/// Returns the default Unix domain socket path (`/run/user/$UID/pineapple-hub.sock`).
pub fn default_socket_path() -> PathBuf {
    if let Ok(runtime_dir) = std::env::var("XDG_RUNTIME_DIR")
        && !runtime_dir.is_empty()
    {
        return PathBuf::from(runtime_dir).join("pineapple-hub.sock");
    }
    PathBuf::from("/tmp/pineapple-hub.sock")
}

/// Top-level IPC request envelope sent from clients to `pineapple-daemon`.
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

/// Supported commands accepted by `pineapple-daemon`.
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
    /// Apply RGB configuration to a named device (`g733` or `g403`).
    SetRgb {
        /// Target device identifier.
        device: String,
        /// Desired RGB settings.
        config: RgbConfig,
    },
    /// List available profile names.
    ListProfiles,
    /// Load and apply a named profile.
    LoadProfile {
        /// Profile name.
        name: String,
    },
}

/// Top-level IPC response envelope returned by `pineapple-daemon`.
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
    Status(DeviceStatus),
    /// G733 battery telemetry.
    Battery(BatteryState),
    /// Available profile names.
    Profiles(Vec<String>),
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
) -> Result<IpcResponse, PineappleError> {
    if !socket_path.exists() {
        return Err(PineappleError::Ipc(format!(
            "daemon socket not found at {} (is pineapple-daemon running?)",
            socket_path.display()
        )));
    }

    let mut stream = UnixStream::connect(socket_path).map_err(|err| {
        PineappleError::Ipc(format!(
            "failed to connect to daemon at {}: {err}",
            socket_path.display()
        ))
    })?;

    stream.set_read_timeout(Some(CLIENT_TIMEOUT))?;
    stream.set_write_timeout(Some(CLIENT_TIMEOUT))?;

    let mut payload = serde_json::to_string(request)
        .map_err(|err| PineappleError::Serialization(err.to_string()))?;
    payload.push('\n');
    stream.write_all(payload.as_bytes())?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let read = reader.read_line(&mut line)?;
    if read == 0 {
        return Err(PineappleError::Ipc(
            "daemon closed the connection without responding".to_string(),
        ));
    }

    serde_json::from_str::<IpcResponse>(line.trim_end())
        .map_err(|err| PineappleError::Serialization(format!("invalid daemon response: {err}")))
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
}
