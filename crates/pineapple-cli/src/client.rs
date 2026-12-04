//! Blocking Unix socket IPC client for `pineapple-cli`.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use pineapple_core::ipc::{IpcRequest, IpcResponse};

const CLIENT_TIMEOUT: Duration = Duration::from_secs(5);

/// Sends a single JSON-line `IpcRequest` to `socket_path` and returns the decoded `IpcResponse`.
pub fn send_request(socket_path: &Path, request: &IpcRequest) -> Result<IpcResponse, String> {
    if !socket_path.exists() {
        return Err(format!(
            "daemon socket not found at {} (is pineapple-daemon running?)",
            socket_path.display()
        ));
    }

    let mut stream = UnixStream::connect(socket_path).map_err(|err| {
        format!(
            "failed to connect to daemon at {}: {err}",
            socket_path.display()
        )
    })?;

    stream
        .set_read_timeout(Some(CLIENT_TIMEOUT))
        .map_err(|err| format!("failed to set read timeout: {err}"))?;
    stream
        .set_write_timeout(Some(CLIENT_TIMEOUT))
        .map_err(|err| format!("failed to set write timeout: {err}"))?;

    let mut payload =
        serde_json::to_string(request).map_err(|err| format!("failed to encode request: {err}"))?;
    payload.push('\n');

    stream
        .write_all(payload.as_bytes())
        .map_err(|err| format!("failed to send request: {err}"))?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let read = reader
        .read_line(&mut line)
        .map_err(|err| format!("failed to read daemon response: {err}"))?;
    if read == 0 {
        return Err("daemon closed the connection without responding".to_string());
    }

    serde_json::from_str::<IpcResponse>(line.trim_end())
        .map_err(|err| format!("invalid response from daemon: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pineapple_core::ipc::{IpcCommand, IpcPayload};
    use std::fs;
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::thread;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_sock(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!("pineapple_cli_{name}_{nanos}.sock"))
    }

    #[test]
    fn missing_socket_returns_clear_error() {
        let path = temp_sock("missing");
        let err = send_request(&path, &IpcRequest::new(IpcCommand::Ping)).unwrap_err();
        assert!(err.contains("daemon socket not found"));
    }

    #[test]
    fn round_trip_against_unix_listener() {
        let path = temp_sock("ok");
        let listener = UnixListener::bind(&path).expect("bind test listener");

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept client");
            let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
            let mut line = String::new();
            reader.read_line(&mut line).expect("read request");
            let req: IpcRequest = serde_json::from_str(line.trim_end()).expect("decode request");
            assert_eq!(req.command, IpcCommand::Ping);

            let resp = serde_json::to_string(&IpcResponse::ok(IpcPayload::Pong)).unwrap();
            stream
                .write_all(format!("{resp}\n").as_bytes())
                .expect("write response");
        });

        let resp = send_request(&path, &IpcRequest::new(IpcCommand::Ping)).expect("send_request");
        assert_eq!(resp.result, Ok(IpcPayload::Pong));

        server.join().expect("join server thread");
        let _ = fs::remove_file(&path);
    }
}
