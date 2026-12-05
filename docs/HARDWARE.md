# Hardware Notes

Logitech Hub Linux auto-detects connected `046d:*` peripherals via `assets/devices.toml` and sysfs USB enumeration, probing HID++ 2.0 features dynamically and integrating with `ratbagd`. Live hardware verification has been officially performed on the **Logitech G733 LIGHTSPEED** (`046d:0ab5`) and **Logitech G403 HERO** (`046d:c08f`); community testing and PRs for additional `assets/devices.toml` models are welcome.

## Verified Local Hardware

| Device | USB ID | Primary Backend | Notes |
|---|---|---|---|
| Logitech G733 LIGHTSPEED Headset | `046d:0ab5` | Direct HID++ 2.0 (`hidapi`) | Dynamic Root (`0x0000`) discovery over LIGHTSPEED receiver |
| Logitech G403 HERO Gaming Mouse | `046d:c08f` | `ratbagd` over D-Bus (`zbus`) | Native DPI, polling rate, onboard profile, buttons, and RGB LEDs |

## Logitech G733 HID++ 2.0 Features (`046d:0ab5`)

- Feature indices are resolved dynamically via Root (`0x0000` `fn 0x0a`):
  - `0x8070` (ColorLedEffects): `fn 0x0a` reads zone count (`2`), `fn 0x3a` sets zone RGB (`Off`, `Fixed`, `Breathing`, `Cycle`) with onboard persistence flag (`params[12] = 0x01`, falling back to `0x00` if rejected).
  - `0x8300` (Sidetone): `fn 0x0a` reads level (`0..=100`), `fn 0x1a` writes level.
  - `0x1f20` (Battery ADC & Inactive Timeout): `fn 0x0a` reads raw millivolts + power state (`0x01` discharging, `0x03` charging, `0x04` full), `fn 0x1a` reads timeout (min), `fn 0x2a` writes timeout.
- **Battery Filtering & Charging Compensation (`BatteryEngine`):**
  - Rejects out-of-range readings outside `2800..=4500 mV` and requires **3 consecutive failed probes** (verified via a 600ms fast-verify burst so power-off transitions to `Disconnected` within ~1.5s without false flickers).
  - Uses an EMA voltage filter (`alpha = 0.15`), threshold deadband, **1%-per-step rate limiter**, strict monotonic discharging, and recent persisted battery seeding (`~/.local/share/logitech-hub-linux/calibration.toml`) across brief reconnects.
  - Applies Li-Po CC/CV charging voltage overpotential compensation (`-110 mV` below `4050 mV`, tapering linearly to `0 mV` at `4200 mV`) so plugging in USB-C does not cause artificial `%` jumps, and computes estimated **time-to-full** while charging.
- **Charging While Powered Off — Hardware Limitation (Probed & Confirmed):**
  - Sysfs inspection of `046d:0ab5` shows only the 2.4 GHz LIGHTSPEED wireless receiver (`class 01` USB Audio + `class 03` HID++). `/sys/class/power_supply/` exposes no wired USB battery device for the G733.
  - The USB-C port on the G733 headset itself has **no USB data lines** — it is wired strictly to the internal charging circuit. When the headset's physical power switch is OFF, the 2.4 GHz radio shuts down completely and neither USB nor the dongle receives any telemetry (HID++ `0x1f20` times out / returns `0x05`).
  - **Workaround:** Keep the G733 powered ON while plugged into USB-C to monitor live charging `%`, estimated time-to-full, and receive the `100% Fully Charged` desktop notification.

## Logitech G403 HERO (`ratbagd`)

- Discovered on `org.freedesktop.ratbag1` by `Model` prefix `usb:046d:c08f` (or `Name` containing `G403`).
- Exposes onboard profile slots, up to 5 DPI resolution stages (`100..=25600` DPI), `ReportRate` (`125`/`250`/`500`/`1000` Hz), programmable buttons (`G1`–`G6`), and 2 native RGB LEDs (`org.freedesktop.ratbag1.Led`).
- Every write commits via `Device.Commit()` and immediately persists into `~/.config/logitech-hub-linux/config.toml`.
- `Resolution` D-Bus property may be encoded as `u32` or `(u32, u32)` wrapped in `v` depending on `ratbagd` version; `pineapple-daemon` handles both.

## udev Rules

`assets/70-logitech-hub-linux.rules` grants `uaccess` and `0660` (`plugdev`) access to Logitech `046d:*` HID/USB devices so `logihub daemon` runs completely rootless.
