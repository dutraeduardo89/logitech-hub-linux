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

## Testing Status
- `pineapple-core`: 6 unit tests (config load/save/corruption fallback, IPC JSON round-trips).
- `pineapple-daemon`: 17 unit/integration tests (IPC server, battery smoothing/curve/drain, G403 validation, OpenRGB mock server, notification hysteresis, profile apply).
- `pineapple-cli`: 2 unit tests (IPC client round-trip, missing socket error).
- `pineapple-tray`: 2 unit tests (tray label, G733/G403 menu lines, icon state).
- `pineapple-gui`: 2 unit tests (DPI CSV parser, remaining time formatting).
- Live hardware verified: G733 HID++ battery (`83% / 4021 mV`), G403 HERO `ratbagd` DPI/stages/polling rate/profile switching.
