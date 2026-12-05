# Architecture

## Cargo Workspace

```text
logitech-hub-linux/
├── crates/
│   ├── logihub-core    # Shared models, config, errors, IPC protocol
│   ├── logihub-daemon  # Central hardware manager & Unix socket IPC server
│   ├── logihub-cli     # Unified `logihub` binary (CLI + daemon + tray)
│   ├── logihub-tray    # System tray client (ksni)
│   └── logihub-gui     # Tauri v2 desktop host (`logihub-gui`)
├── ui/                 # React + TypeScript + Tailwind CSS desktop frontend
├── assets/             # udev rules, device catalog, icons, product assets
└── systemd/            # systemd user service unit
```

## Data Flow & IPC

All hardware communication is centralized in `logihub-daemon`. Clients (`logihub-cli`, `logihub-tray`, `logihub-gui`) never open `hidraw`, D-Bus `ratbagd`, or OpenRGB sockets directly.

```text
CLI / Tray / GUI  ──(JSON over $XDG_RUNTIME_DIR/logitech-hub-linux.sock)──>  logihub-daemon
                                                                               ├── hidapi (G733 HID++ 2.0: Battery, Sidetone, Timeout, RGB)
                                                                               ├── zbus   (ratbagd DPI/Polling/Buttons/LEDs + Notifications)
                                                                               └── wpctl  (PipeWire output/mic volume & routing)
```

## IPC Protocol

- Transport: Unix Domain Socket (`$XDG_RUNTIME_DIR/logitech-hub-linux.sock`).
- Encoding: Newline-delimited JSON (`IpcRequest` / `IpcResponse`, version `1`) plus `Subscribe` live push stream.
- Errors: Structured `IpcError { code, message }` so clients render clear diagnostics without crashing.

## Desktop GUI Architecture

`logihub-gui` uses Tauri v2 with a lightweight React + Tailwind CSS frontend (`ui/`) and software-compositing-safe rendering on Linux WebKitGTK. The GUI connects to `logihub daemon` over the local Unix socket and exits completely (0 MB RAM) when the window closes, while `logihub daemon` stays active at ~7–8 MB RSS.

## Error Handling Strategy

- No panics on device disconnect, missing `ratbagd`, offline OpenRGB, invalid HID++ readings, or corrupted TOML config.
- `AppConfig::load_from_path` falls back to safe defaults with a warning on malformed TOML.
- Hardware backends expose traits in `logihub-daemon` so logic can be unit-tested cleanly with mocks.
