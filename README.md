<p align="center">
  <img src="assets/logo-splash.webp" alt="Logitech Hub Linux" height="110" />
</p>

<h1 align="center">Logitech Hub Linux</h1>

<p align="center">
  <strong>An ultra-lightweight, open-source, offline-first alternative to Logitech G HUB for Linux — built in Rust &amp; Tauri v2.</strong>
</p>

> **Unofficial Community Project Disclaimer:** Logitech Hub Linux (`logitech-hub-linux`) is an independent open-source project built by the Linux community. It is **not** affiliated with, endorsed by, or supported by Logitech International S.A. All product names, photos, and trademarks belong to their respective owners.

---

## Why Logitech Hub Linux?

Official Logitech G HUB is unavailable on Linux and heavy on resources. **Logitech Hub Linux** brings an authentic G HUB experience natively to Linux with a fraction of the footprint:

- **Ultra-Lightweight Footprint:**
  - `logihub` unified binary (Daemon + CLI + System Tray): **~3.7 MB** on disk, **~7 MB RSS** in background.
  - `logihub-gui` (Tauri v2 + React + Tailwind CSS): **~3.8 MB** on disk, **0 MB RAM** when the window is closed (exits cleanly to zero background processes).
- **Event-Driven, Real-Time Hardware Sync:**
  - Instant `udev` USB hotplug & `ratbagd` D-Bus monitoring with real-time Unix socket push updates to the GUI and system tray.
  - Fast-verify G733 power-off burst (~1.5s offline detection) and 2.5s physical power-on detection without unplugging the wireless dongle.
- **Accurate Li-Po Battery & Charging Telemetry:**
  - Rate-limited EMA voltage filter with charging overpotential compensation, strict monotonic discharging, persistent battery seeding across brief reconnects, remaining runtime estimation, and **time-to-full** calculation while charging.
  - Configurable native Linux D-Bus desktop notifications (`75%`, `50%`, `25%`, `10%`, `5%`, `100% Full`, and charger plug/unplug events).
- **Power-User Features:**
  - Per-app/game automatic profile switching (`/proc/*/comm`), EasyEffects EQ preset loading, TOML profile import/export, and a **Reset to Defaults** safety net (`logihub reset` or Settings modal).
- **100% Offline & Rootless:** Zero cloud accounts, zero telemetry, zero root daemon required (rootless `uaccess` udev rules).

---

## Hardware Support Matrix

Logitech Hub Linux uses a declarative device catalog ([assets/devices.toml](assets/devices.toml)), sysfs `046d:*` USB auto-detection, dynamic HID++ 2.0 Root (`0x0000`) feature discovery, and `ratbagd` D-Bus integration so additional Logitech hardware is automatically discovered.

| Device | USB ID | Verification Status | Supported Features |
|---|---|---|---|
| **Logitech G733 LIGHTSPEED** | `046d:0ab5` + `046d:0ab6` | **Officially Live-Verified** | Native HID++ 2.0 battery %, voltage (mV), charging compensation, runtime & time-to-full, unified wired USB-C charging (`0ab6`), sidetone, auto-off timeout, dual-zone RGB (`fixed`, `breathing`, `cycle`, `battery_reactive`, `off`), PipeWire audio/mic control |
| **Logitech G403 HERO** | `046d:c08f` | **Officially Live-Verified** | Native `ratbagd` DPI stages (100–25,600), active DPI, polling rate (125–1000 Hz), onboard profiles, G1–G6 button remapping, dual-zone RGB lighting |
| G502 HERO / LIGHTSPEED, G305, G PRO X SUPERLIGHT, G PRO X Wireless, G535, G915, G203 | `046d:*` | Built-in Catalog + Generic Fallback | Auto-detected via `assets/devices.toml`; community testing & PRs welcome |

> **Hardware Note (G733 USB-C):** When plugged into USB-C, the G733 enumerates its wired charging interface (`046d:0ab6`), which Logitech Hub Linux automatically unifies with the LIGHTSPEED dongle (`046d:0ab5`) into a single device card with live charging status. See [docs/HARDWARE.md](docs/HARDWARE.md).

---

## Quick Start & Installation

### 1. System Dependencies (Ubuntu / Debian)

```bash
sudo apt install libhidapi-dev libudev-dev ratbagd wireplumber
```

*(Rust 1.85+ via `rustup` and Node.js 20+ are required to build from source.)*

### 2. Clone & Install

```bash
git clone https://github.com/dutraeduardo89/logitech-hub-linux.git
cd logitech-hub-linux
./scripts/install.sh
```

`./scripts/install.sh` builds and installs:
- `~/.local/bin/logihub` (symlinked as `logitech-hub`) — unified CLI, daemon, and tray
- `~/.local/bin/logihub-gui` — Tauri v2 desktop application
- Desktop launcher (`~/.local/share/applications/logitech-hub-linux.desktop`) & custom app icons
- Systemd user unit (`~/.config/systemd/user/logitech-hub-linux.service`)

### 3. Enable Rootless Hardware Access & Background Service

```bash
sudo cp assets/70-logitech-hub-linux.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules && sudo udevadm trigger

systemctl --user enable --now logitech-hub-linux.service
```

Launch the desktop app from your application launcher or run:
```bash
logihub-gui
logihub tray &
```

---

## CLI Usage

```bash
logihub status                                              # Show all devices, battery, DPI, and audio
logihub battery                                             # G733 battery %, voltage, and runtime / time-to-full
logihub dpi 1600                                            # Set G403 HERO active DPI
logihub g403 stages 400 800 1600 3200                       # Configure G403 DPI stages
logihub g403 rate 1000                                      # Set G403 polling rate (125/250/500/1000 Hz)
logihub g403 button 5 dpi_cycle_up                          # Remap mouse button
logihub led g733 --effect fixed --color "#00B8FC"           # Set G733 RGB lighting
logihub led g403 --effect breathing --color "#FF2A54" --speed 6
logihub g733 sidetone 35                                    # Set G733 hardware sidetone (0-100)
logihub g733 timeout 30                                     # Set G733 inactivity auto-off (minutes, 0 = never)
logihub audio volume 65                                     # PipeWire output volume
logihub audio mic-mute                                      # Toggle microphone mute
logihub profile load gaming                                 # Switch active profile
logihub profile export gaming gaming.toml                   # Export profile TOML
logihub profile import gaming.toml                          # Import profile TOML
logihub reset                                               # Reset config & connected devices to factory defaults
```

Configuration is persisted in `~/.config/logitech-hub-linux/config.toml`.

---

## Architecture

- **`crates/logihub-core`**: Shared models, TOML config, error types, and versioned JSON-over-Unix-Socket IPC (`$XDG_RUNTIME_DIR/logitech-hub-linux.sock`).
- **`crates/logihub-daemon`**: Tokio hardware service, HID++ 2.0 G733 backend, `ratbagd` D-Bus G403 backend, PipeWire (`wpctl`) audio controller, smart battery engine, D-Bus notifications, and `/proc/*/comm` auto-profile watcher.
- **`crates/logihub-cli`**: Unified `logihub` entrypoint (`cli` + `daemon` + `tray`).
- **`crates/logihub-tray`**: Lightweight StatusNotifierItem system tray (`ksni`).
- **`crates/logihub-gui` + `ui/`**: Authentic G HUB-inspired Tauri v2 + React + TypeScript + Tailwind CSS desktop app.

---

## Contributing

Contributions, bug reports, and new Logitech device profiles are very welcome!
- Read [CONTRIBUTING.md](CONTRIBUTING.md) and [docs/ADDING_DEVICES.md](docs/ADDING_DEVICES.md).
- Follow our [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).

## License

MIT — see [LICENSE](LICENSE).
