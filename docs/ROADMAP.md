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
- [ ] D-Bus desktop battery notifications (`feat/notifications`)
- [ ] Persistent profile switching & validation (`feat/profiles`)

## Phase 3 — System Tray & Desktop GUI
- [ ] `pineapple-tray` with `ksni` (`feat/tray`)
- [ ] `pineapple-gui` with `iced` (`feat/desktop-gui`)

## Testing Status
- `pineapple-core`: unit tests for config load/save/corruption fallback and IPC JSON round-trips.
- Hardware-dependent tests: pending Phase 1/2 backend implementation.
