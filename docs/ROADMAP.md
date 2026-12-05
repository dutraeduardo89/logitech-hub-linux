# Roadmap

## Phase 1 — Foundation, G733 Battery & CLI
- [x] Environment inspection & private GitHub repository (`main` / `develop`)
- [x] Cargo workspace structure & crate stubs (`feat/workspace-setup`)
- [x] `pineapple-core` models, TOML config, error types, IPC protocol
- [x] udev rules (`assets/70-pineapple-hub.rules`) & systemd user unit (`systemd/pineapple-hub.service`)
- [x] `pineapple-daemon` Unix socket IPC server (`feat/ipc-protocol`)
- [x] G733 HID++ 2.0 battery engine, smoothing, discharge estimation (`feat/g733-battery-engine`)
- [x] `pineapple-cli` IPC client & battery/status commands (`feat/cli`)

## Phase 2 — G403, OpenRGB, Notifications & Profiles
- [x] `ratbagd` D-Bus integration via `zbus` (`feat/g403-ratbag-dbus`)
- [x] OpenRGB SDK TCP client & battery-reactive effects (`feat/openrgb-leds`)
- [x] D-Bus desktop battery notifications (`feat/notifications`)
- [x] Persistent profile switching & validation (`feat/profiles`)

## Phase 3 — System Tray & Desktop GUI
- [x] `pineapple-tray` with `ksni` (`feat/tray`)
- [x] `pineapple-gui` with `iced` (`feat/desktop-gui`)

## Phase 4 (v0.2.0) — Logitech Hub Linux, Audio Parity & G HUB UI
- [x] G733 power-transition flush, offline debounce, and baseline runtime estimation (`fix/g733-state-and-battery`)
- [x] PipeWire audio/mic control (`wpctl`), G403 button remapping, and milestone notifications (`feat/audio-and-full-parity`)
- [x] Rebrand to Logitech Hub Linux, modular device traits, MIT `LICENSE`, `CONTRIBUTING.md` (`feat/rebrand-and-opensource`)
- [x] Redesigned `logihub` CLI UX and rich help (`feat/cli-ux-and-help`)
- [x] G HUB-inspired `iced` GUI, SVG icon, `.desktop` launcher, and v0.2.0 installer (`feat/ghub-inspired-gui-and-desktop-build`)

## Phase 5 (v0.3.0) — Event-Driven Sync, Universal Detection, Compact Binary & Authentic G HUB UI
- [x] Event-driven udev hotplug, HID++ state machine, and real-time IPC push (`fix/event-driven-sync-and-hotplug`)
- [x] Universal Logitech (`046d:*`) `assets/devices.toml` registry and sysfs scanner (`feat/universal-logitech-registry`)
- [x] Unified `logihub` binary (`daemon` + `tray` + CLI), `opt-level="z"` LTO release profile, optional `openrgb` feature (`refactor/compact-binary-and-release-opt`)
- [x] App-based auto-profile switching (`/proc/*/comm`), EasyEffects presets, TOML profile import/export, and persistent battery calibration (`feat/power-user-features`)
- [x] Authentic G HUB dark UI with embedded SVG device renders, button callouts, and live IPC push subscription (`feat/ghub-authentic-ui-and-assets`)

## Phase 6 (v0.4.0) — Authentic Logitech G HUB Desktop App (Tauri v2 + Real Product Photos)
- [x] Persistent `SetRgb` to `DaemonState` + `config.toml` and anti-revert battery-reactive guard (`fix/led-persistence-and-state`)
- [x] Replaced `iced` GUI with Tauri v2 + React + TypeScript + Tailwind CSS desktop app (`feat/tauri-ghub-ui`)
- [x] Official transparent WebP product photos (`assets/devices/g403.webp`, `assets/devices/g733.webp`), interactive HSV color picker, horizontal DPI stage track, G1–G6 mouse button callouts, and zero-RAM exit on close

## Phase 7 (v0.4.1 & v0.5.0) — Stabilization, Accurate Charging Telemetry & Public Open-Source Launch
- [x] Instant G733 power-off fast-verify burst (~1.5s), rate-limited EMA battery filter, AMD WebKitGTK rendering fix, custom Tux + G logo, and Factory Reset (`v0.4.1`)
- [x] G HUB startup splash screen, lightweight software-safe animations, clutter-free workspace, charging voltage compensation + time-to-full estimation, and public open-source launch as `logitech-hub-linux` (`v0.5.0`)

## Testing Status
- `pineapple-core`: 6 unit tests (config load/save/corruption fallback, IPC JSON round-trips).
- `pineapple-daemon`: 26 unit/integration tests (IPC server, battery smoothing/curve/drain/calibration, G403 validation, app auto-switcher, registry, notification hysteresis, profile apply).
- `pineapple-cli`: 2 unit tests (IPC client round-trip, missing socket error).
- `pineapple-tray`: 2 unit tests (tray label, G733/G403 menu lines, icon state).
- `pineapple-gui`: 2 unit tests (DPI CSV parser, remaining time formatting).
- Live hardware verified: G733 HID++ battery (`83% / 4021 mV`), G403 HERO `ratbagd` DPI/stages/polling rate/profile switching.
