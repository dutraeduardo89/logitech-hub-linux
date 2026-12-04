//! Versioned JSON-over-Unix-Socket IPC protocol definitions.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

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
