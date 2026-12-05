//! Error types shared across all Logitech Hub Linux crates.

use thiserror::Error;

/// Top-level error type for Logitech Hub Linux operations.
#[derive(Debug, Error)]
pub enum LogiHubError {
    /// Configuration load, parse, or validation error.
    #[error("configuration error: {0}")]
    Config(String),

    /// Filesystem or socket I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// JSON or TOML serialization/deserialization error.
    #[error("serialization error: {0}")]
    Serialization(String),

    /// IPC transport or protocol error.
    #[error("IPC error: {0}")]
    Ipc(String),

    /// Requested hardware device is not connected or unavailable.
    #[error("device not found: {0}")]
    DeviceNotFound(String),

    /// Requested feature or parameter is not supported by the device or backend.
    #[error("unsupported operation: {0}")]
    Unsupported(String),

    /// Backend or hardware communication failure.
    #[error("hardware error: {0}")]
    Hardware(String),
}
