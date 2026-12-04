# Logitech Hub Linux

An ultra-lightweight, open-source, offline-first alternative to Logitech G HUB for Ubuntu Linux, written in Rust.

> **Disclaimer:** Logitech Hub Linux is an independent, unofficial open-source community project. It is **not** affiliated with, endorsed by, or supported by Logitech International S.A. All product names and trademarks belong to their respective owners.

## Supported Devices

Logitech Hub Linux is architected to **auto-detect and support Logitech hardware (`046d:*`) universally** via a declarative `assets/devices.toml` registry, dynamic HID++ 2.0 feature discovery, and `ratbagd`:

- **Officially live-verified hardware:**
  - **Logitech G733 LIGHTSPEED Wireless Headset** (`046d:0ab5`) — Native HID++ 2.0 dynamic feature discovery for battery telemetry, charging state, calibrated runtime estimation, sidetone, inactive timeout, RGB lighting (`fixed`, `breathing`, `cycle`, `battery_reactive`, `off`), plus PipeWire audio/mic control (`wpctl`).
  - **Logitech G403 HERO Gaming Mouse** (`046d:c08f`) — Native `ratbagd` D-Bus integration for DPI stages, active DPI, polling rate, onboard profiles, button remapping, and RGB lighting.
- **Built-in catalog (`assets/devices.toml`) + generic fallback:** Includes entries for G502 HERO/LIGHTSPEED, G305, G PRO X SUPERLIGHT, G PRO X Wireless Headset, G535, G915, and G203, plus automatic detection for unrecognized `046d:*` devices. Community testing and PRs for additional models are welcome (see [docs/ADDING_DEVICES.md](docs/ADDING_DEVICES.md)).

## Architecture Overview

All hardware access is centralized in `logihub-daemon` (~1.5–5 MB RSS), exposing a versioned JSON-over-Unix-Socket IPC API (`$XDG_RUNTIME_DIR/logitech-hub-linux.sock`) to the CLI, tray, and desktop GUI.

Binaries:
- `logihub` (alias `logitech-hub`): unified CLI, background hardware service (`logihub daemon`), and StatusNotifierItem tray (`logihub tray`).
- `logihub-gui`: authentic Logitech G HUB-inspired desktop app (Tauri v2 + React + TypeScript + Tailwind CSS) with official transparent WebP product assets and real-time IPC push updates; exits completely to 0 MB RAM on window close.

Configuration is persisted in `~/.config/logitech-hub-linux/config.toml`.

## Dependencies

Ubuntu system packages:
```bash
sudo apt install libhidapi-dev libudev-dev ratbagd wireplumber
```

## Build & Install

```bash
./scripts/install.sh
```

Or build/test manually:
```bash
cargo check --workspace
cargo test --workspace
cargo build --release --workspace
```

## CLI Usage

```bash
logihub status
logihub battery
logihub audio volume 65
logihub audio mic-mute
logihub led g733 --effect breathing --color "#FFAA00" --speed 6
logihub dpi 800
logihub profile load gaming
logihub profile export gaming gaming.toml
logihub profile import gaming.toml
```

## Service Management

Install rootless udev rules:
```bash
sudo cp assets/70-logitech-hub-linux.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules && sudo udevadm trigger
```

Enable and start the user systemd service:
```bash
systemctl --user enable --now logitech-hub-linux.service
```

## License

MIT — see [LICENSE](LICENSE).
