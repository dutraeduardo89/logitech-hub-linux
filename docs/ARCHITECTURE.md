# Architecture

## Cargo Workspace

```text
pineapple-hub/
├── crates/
│   ├── pineapple-core    # Shared models, config, errors, IPC protocol
│   ├── pineapple-daemon  # Central hardware manager & Unix socket IPC server
│   ├── pineapple-cli     # CLI client (clap)
│   ├── pineapple-tray    # System tray client (ksni)
│   └── pineapple-gui     # Desktop GUI client (iced)
├── assets/               # udev rules
└── systemd/              # systemd user unit
```

## Data Flow & IPC

All hardware communication is centralized in `pineapple-daemon`. Clients (`pineapple-cli`, `pineapple-tray`, `pineapple-gui`) never open `hidraw`, D-Bus `ratbagd`, or OpenRGB sockets directly.

```text
CLI / Tray / GUI  ──(JSON over /run/user/$UID/pineapple-hub.sock)──>  pineapple-daemon
                                                                         ├── hidapi (G733 HID++ 2.0)
                                                                         ├── zbus   (ratbagd + Desktop Notifications)
                                                                         └── TCP    (OpenRGB 127.0.0.1:6742)
```

## IPC Protocol

- Transport: Unix Domain Socket (`$XDG_RUNTIME_DIR/pineapple-hub.sock`).
- Encoding: JSON (`IpcRequest` / `IpcResponse`, version `1`).
- Errors: structured `IpcError { code, message }` so clients render clear diagnostics without crashing.

## GUI Framework Decision

`iced` is selected for `pineapple-gui` because it is pure Rust, avoids embedded browser memory overhead, runs natively on Linux Wayland/X11, and terminates its process cleanly on window close while `pineapple-daemon` and `pineapple-tray` stay running.

## Error Handling Strategy

- No panics on device disconnect, missing `ratbagd`, offline OpenRGB, invalid HID++ readings, or corrupted TOML config.
- `AppConfig::load_from_path` falls back to safe defaults with a warning on malformed TOML.
- Hardware backends will expose traits in `pineapple-daemon` so logic can be unit-tested with mocks.
