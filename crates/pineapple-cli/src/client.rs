//! Blocking Unix socket IPC client for `pineapple-cli`.

use std::path::Path;

use pineapple_core::ipc::{IpcRequest, IpcResponse, send_ipc_request};

/// Sends a single JSON-line `IpcRequest` to `socket_path` and returns the decoded `IpcResponse`.
pub fn send_request(socket_path: &Path, request: &IpcRequest) -> Result<IpcResponse, String> {
    send_ipc_request(socket_path, request).map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pineapple_core::ipc::{IpcCommand, IpcPayload};
    use std::fs;
    use std::io::{BufRead, BufReader, Write};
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
