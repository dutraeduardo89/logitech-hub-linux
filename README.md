<p align="center">
  <img src="assets/logo-splash.webp" alt="Logitech Hub Linux" height="110" />
</p>

<h1 align="center">Logitech Hub Linux</h1>

<p align="center">
  <strong>An ultra-lightweight, open-source, offline-first alternative to Logitech G HUB for Linux — built in Rust &amp; Tauri v2 (`v0.8.0`).</strong>
</p>

> **Unofficial Community Project Disclaimer:** Logitech Hub Linux (`logitech-hub-linux`) is an independent open-source project built by the Linux community. It is **not** affiliated with, endorsed by, or supported by Logitech International S.A. All product names, photos, and trademarks belong to their respective owners.

---

## Why Logitech Hub Linux?

Official Logitech G HUB is unavailable on Linux and heavy on resources. **Logitech Hub Linux** brings a native, event-driven Linux experience with minimal memory footprint:

- **Ultra-Lightweight Footprint:**
  - `logihub` unified binary (Daemon + CLI + System Tray): **`~6 MB RSS`** in background on a Tokio `current_thread` runtime.
  - `logihub-gui` (Tauri v2 + React 18 + Tailwind CSS v4): code-split UI (`React.lazy` + `Suspense`), `MALLOC_ARENA_MAX=2`, and **`0 MB RAM`** when closed (`app.exit(0)` terminates WebKitGTK cleanly).
- **Reactive Hardware Engine (`v0.8.0`):**
  - Persistent `/dev/hidraw` actor (`hid_actor.rs`) with `udev` netlink hotplug (`hotplug.rs`, `046d` filter, `200ms` debounce) and `systemd-logind` `PrepareForSleep` D-Bus integration (`sleep.rs`) for clean handle lifecycle and post-resume resync.
  - Native **HID++ 2.0** protocol (`hidpp20.rs`: `IRoot 0x0000`, `AdjustableDpi 0x2201`, `ReportRate 0x8060`, `ColorLedEffects 0x8070`/`RgbEffects 0x8071`, `OnboardProfiles 0x8100` with CRC-16/CCITT and atomic sector writes) with automatic fallback to `ratbagd` (`G403HybridBackend`).
- **Cross-Device LIGHTSYNC Sync (`v0.8.0`):**
  - Per-profile `sync_lightsync_devices` toggle (`SYNC ALL DEVICES` in UI & `logihub led --sync-devices`) synchronizing effect, primary/secondary color, brightness (`0–100%`), and speed (`1–10`) in parallel via `tokio::join!` with unified `speed_to_period_ms` (`10000–1000 ms`) cadence parity across G403 HERO and G733.
  - Automatically suppresses G733 `battery_reactive` overrides while a synced theme is active and re-aligns animation phase on profile switches, `PrepareForSleep(false)` resume, and `udev` hotplug reconnects without bypassing `EepromCommitGuard`.
- **Accurate Li-Po Battery & Charging Telemetry:**
  - Rate-limited EMA voltage filter with charging overpotential compensation, strict monotonic discharging, persistent battery seeding across brief reconnects, remaining runtime estimation, and **time-to-full** calculation while charging.
  - Configurable native Linux D-Bus desktop notifications (`75%`, `50%`, `25%`, `10%`, `5%`, `100% Full`, and charger plug/unplug events).
- **Multi-Backend Auto-Profile Switching:**
  - Automatic per-app profile switching (`auto_profile.rs`) across **Hyprland** (`hyprctl`), **Sway** (`swaymsg`), **X11** (`xdotool`/`xprop`), and a native UID-filtered `/proc/<pid>/{comm,cmdline}` fallback for **GNOME Wayland**, with `700ms` anti-flap debounce, manual override epoch (`manual_profile_epoch`), and automatic pause during system sleep.
- **Audio & Power-User Workflow:**
  - G733 hardware sidetone (`0–100`), PipeWire (`wpctl` with `pactl` fallback), EasyEffects EQ preset loading, TOML profile import/export, `logihub reset` safety net, and a live `ksni` System Tray.
- **100% Offline & Rootless:** Zero cloud accounts, zero telemetry, zero root daemon required.

---

## Hardware Support Matrix

Logitech Hub Linux uses a declarative device catalog ([assets/devices.toml](assets/devices.toml)), sysfs `046d:*` USB auto-detection, dynamic HID++ 2.0 Root (`0x0000`) feature discovery, and `ratbagd` D-Bus integration so additional Logitech hardware is automatically discovered.

| Device | USB ID | Verification Status | Supported Features |
|---|---|---|---|
| **Logitech G733 LIGHTSPEED** | `046d:0ab5` + `046d:0ab6` | **Officially Live-Verified** | Native HID++ 2.0 battery %, voltage (mV), charging compensation, runtime & time-to-full, unified wired USB-C charging (`0ab6`), sidetone, auto-off timeout, dual-zone RGB (`fixed`, `breathing`, `cycle`, `battery_reactive`, `off`), PipeWire audio/mic control, EasyEffects EQ |
| **Logitech G403 HERO** | `046d:c08f` | **Officially Live-Verified** | Native HID++ 2.0 + `ratbagd` fallback: DPI stages (100–25,600), active DPI, polling rate (125–1000 Hz), onboard profiles, G1–G6 button remapping (`0x8100` + CRC-16/CCITT), dual-zone RGB lighting |
| G502 HERO / LIGHTSPEED, G305, G PRO X SUPERLIGHT, G PRO X Wireless, G535, G915, G203 | `046d:*` | Built-in Catalog + Generic Fallback | Auto-detected via `assets/devices.toml`; community testing & PRs welcome |

> **Hardware Note (G733 USB-C):** When plugged into USB-C, the G733 enumerates its wired charging interface (`046d:0ab6`), which Logitech Hub Linux automatically unifies with the LIGHTSPEED dongle (`046d:0ab5`) into a single device card with live charging status. See [docs/HARDWARE.md](docs/HARDWARE.md).

---

## Security Model & Hardware Protection

- **Strict Socket & Config Permissions:**
  - IPC socket (`$XDG_RUNTIME_DIR/logitech-hub-linux.sock`) and GUI single-instance lock (`$XDG_RUNTIME_DIR/logitech-hub-linux-gui.sock`) are created with **`0600`** permissions.
  - `~/.config/logitech-hub-linux/config.toml` is persisted via atomic write with **`0600`** permissions.
- **Rootless `udev` Rules:**
  - [assets/70-logitech-hub-linux.rules](assets/70-logitech-hub-linux.rules) grants access with `MODE="0660"`, `GROUP="plugdev"`, and `TAG+="uaccess"` (never `0666`).
- **Systemd User Hardening:**
  - [systemd/logitech-hub-linux.service](systemd/logitech-hub-linux.service) enforces `NoNewPrivileges=true`, `PrivateTmp=true`, `ProtectSystem=strict`, `ProtectControlGroups=true`, `ProtectKernelTunables=true`, `ProtectKernelModules=true`, `ProtectKernelLogs=true`, `LockPersonality=true`, `RestrictRealtime=true`, `RestrictSUIDSGID=true`, `RestrictAddressFamilies=AF_UNIX AF_NETLINK AF_INET AF_INET6`, and `UMask=0077`.
- **EEPROM Wear Protection (`EepromCommitGuard`):**
  - Hardware diff checks abort no-op writes before touching onboard memory.
  - `EepromCommitGuard` enforces commit pacing (`350ms`) and burst limits (`6/10s`), while HID++ 2.0 `OnboardProfiles` (`0x8100`) batches profile updates into atomic sector writes.
- **Zero Shell Invocation:** Zero `sh -c` / `bash -c` calls anywhere in `crates/`; all external tools (`wpctl`, `pactl`, `hyprctl`, `swaymsg`, `xdotool`, `xprop`) run with explicit argument vectors.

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

All primary subcommands accept the global `--json` flag, emitting structured JSON (`{"ok":true,...}` on `stdout`, `{"ok":false,"error":"..."}` on `stderr` without ANSI escapes).

```bash
logihub status                                              # Show all devices, battery, DPI, and audio
logihub status --json                                       # Machine-readable JSON status
logihub battery                                             # G733 battery %, voltage, and runtime / time-to-full
logihub dpi 1600                                            # Set G403 HERO active DPI
logihub g403 stages 400 800 1600 3200                       # Configure G403 DPI stages
logihub g403 rate 1000                                      # Set G403 polling rate (125/250/500/1000 Hz)
logihub g403 button 5 dpi_cycle_up                          # Remap mouse button
logihub led g733 --effect fixed --color "#00B8FC"           # Set G733 RGB lighting
logihub led g403 --effect breathing --color "#FF2A54" --brightness 85 --speed 6
logihub rgb all --effect cycle --brightness 90 --speed 7 --json  # Sync mouse + headset lighting
logihub led --sync-devices true --json                           # Persist cross-device LIGHTSYNC sync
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

- **`crates/logihub-core`**: Shared models, atomic `0600` TOML config, validation (`AutoProfileSettings`, `validate_button_action`, `validate_eq_preset_name`), and versioned JSON-over-Unix-Socket IPC (`$XDG_RUNTIME_DIR/logitech-hub-linux.sock`).
- **`crates/logihub-daemon`**: Tokio `current_thread` hardware service, persistent `/dev/hidraw` actor (`hid_actor.rs`), native HID++ 2.0 (`hidpp20.rs`), `G403HybridBackend` (`ratbagd` fallback), `udev` netlink hotplug (`hotplug.rs`), `logind` `PrepareForSleep` monitor (`sleep.rs`), PipeWire (`wpctl`/`pactl`) audio controller, smart battery engine, D-Bus notifications, and multi-backend `AutoProfileEngine` (`auto_profile.rs`).
- **`crates/logihub-cli`**: Unified `logihub` entrypoint (`cli` + `daemon` + `tray`) with global `--json` support.
- **`crates/logihub-tray`**: Lightweight StatusNotifierItem system tray (`ksni`) synced via push IPC.
- **`crates/logihub-gui` + `ui/`**: Authentic G HUB-inspired Tauri v2 + React 18 + TypeScript + Tailwind CSS v4 desktop app with lazy-loaded panels and clean process exit on close.

---

## Contributing

Contributions, bug reports, and new Logitech device profiles are very welcome!
- Read [CONTRIBUTING.md](CONTRIBUTING.md) and [docs/ADDING_DEVICES.md](docs/ADDING_DEVICES.md).
- Follow our [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).

## License

MIT — see [LICENSE](LICENSE).
