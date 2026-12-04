# Pineapple Hub

Ultra-lightweight, open-source-powered alternative to Logitech G HUB for Ubuntu Linux, built in Rust.

## Supported Devices

- **Logitech G733 LIGHTSPEED Headset** (`046d:0ab5`) — HID++ 2.0 battery telemetry, charging state, sidetone, inactive timeout, RGB lighting.
- **Logitech G403 HERO Gaming Mouse** (`046d:c08f`) — `ratbagd` D-Bus integration for DPI stages, polling rate, button mappings, onboard profiles, and OpenRGB lighting.

## Architecture Overview

Pineapple Hub uses a Cargo workspace with a centralized background daemon (`pineapple-daemon`) that owns all hardware access and exposes a versioned JSON-over-Unix-Socket IPC API (`/run/user/$UID/pineapple-hub.sock`) to the CLI, system tray, and desktop GUI.

Crates:
- `pineapple-core`: shared domain models, TOML config (`~/.config/pineapple-hub/config.toml`), errors, and IPC protocol.
- `pineapple-daemon`: Tokio-based hardware service, battery engine, `ratbagd` D-Bus, OpenRGB client, notifications, and IPC server.
- `pineapple-cli`: terminal interface (`clap`).
- `pineapple-tray`: lightweight StatusNotifierItem system tray (`ksni`).
- `pineapple-gui`: accessible desktop dashboard (`iced`).

## Dependencies

Ubuntu system packages:
```bash
sudo apt install libhidapi-dev libudev-dev ratbagd openrgb
```

Optional fallback for G733 audio/battery: `headsetcontrol`.

## Build & Install

Build and test from source:
```bash
cargo check --workspace
cargo test --workspace
cargo build --release --workspace
```

Or run the install script to build release binaries into `~/.local/bin/` and install the user systemd unit:
```bash
./scripts/install.sh
```

## CLI Usage

```bash
pineapple status
pineapple g733 battery
pineapple g733 led --effect breathing --color "#FFAA00" --speed 6
pineapple g403 dpi 800
pineapple g403 stages 400 800 1600 3200
pineapple g403 rate 1000
pineapple profile load gaming
```

## Service Management

Install udev rules for rootless hardware access:
```bash
sudo cp assets/70-pineapple-hub.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules && sudo udevadm trigger
```

Install and enable the user systemd service:
```bash
mkdir -p ~/.config/systemd/user
cp systemd/pineapple-hub.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now pineapple-hub.service
```

## Troubleshooting

- **Permission denied on HID++ device**: verify `70-pineapple-hub.rules` is installed and replug the USB receiver.
- **G403 not detected**: check `systemctl status ratbagd`.
- **RGB unavailable**: verify `openrgb --server` is running on `127.0.0.1:6742`.
