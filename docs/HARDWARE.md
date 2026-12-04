# Hardware Notes

Logitech Hub Linux auto-detects connected `046d:*` peripherals via `assets/devices.toml` and sysfs USB enumeration, probing HID++ 2.0 features dynamically and integrating with `ratbagd`. Live hardware verification has been officially performed on the **Logitech G733 LIGHTSPEED** (`046d:0ab5`) and **Logitech G403 HERO** (`046d:c08f`); community testing and PRs for additional `assets/devices.toml` models are welcome.

## Detected Local Hardware

| Device | USB ID | Primary Backend | Fallback |
|---|---|---|---|
| Logitech G733 LIGHTSPEED Headset | `046d:0ab5` | Direct HID++ 2.0 (`hidapi`) | `headsetcontrol` |
| Logitech G403 HERO Gaming Mouse | `046d:c08f` | `ratbagd` over D-Bus (`zbus`) | — |

## System Dependencies Observed

- `ratbagd` (`0.18-1build1`) installed at `/usr/sbin/ratbagd`.
- `openrgb` installed at `/usr/bin/openrgb` (SDK server default `127.0.0.1:6742`).
- `hidapi-hidraw` (`0.15.0`) and `libudev` (`261`) pkg-config development libraries installed.
- `headsetcontrol` not installed (optional fallback).

## Logitech G733 HID++ 2.0 Features (`046d:0ab5`)

- Feature indices are resolved dynamically via Root (`0x0000` `fn 0x0a`):
  - `0x8070` (ColorLedEffects): `fn 0x0a` reads zone count (`2`), `fn 0x3a` sets zone RGB (`Off`, `Fixed`, `Breathing`, `Cycle`).
  - `0x8300` (Sidetone): `fn 0x0a` reads level (`0..=100`), `fn 0x1a` writes level.
  - `0x1f20` (Battery ADC & Inactive Timeout): `fn 0x0a` reads voltage/charging, `fn 0x1a` reads timeout (min), `fn 0x2a` writes timeout.
- Immediately after power-on, the headset may report `0 mV` battery voltage transiently.
- `BatteryEngine` rejects readings outside `2800..=4500 mV`, preserves the last valid state, applies a 5-sample moving average, maps voltage via a piecewise-linear Li-Po curve (`3500 mV` -> `0%`, `4180 mV` -> `100%`), and requires at least 5 minutes of discharge history before reporting remaining time.

## Logitech G403 HERO (`ratbagd`)

- Discovered on `org.freedesktop.ratbag1` by `Model` prefix `usb:046d:c08f` (or `Name` containing `G403`).
- Exposes 1 onboard profile (`Index = 0`), 5 DPI resolution stages (`100..=25600` DPI), `ReportRate` (`125`/`250`/`500`/`1000` Hz), and 2 native RGB LEDs (`org.freedesktop.ratbag1.Led`).
- `Resolution` D-Bus property may be encoded as `u32` or `(u32, u32)` wrapped in `v` depending on `ratbagd` driver/version; `pineapple-daemon` handles both.

## OpenRGB SDK (Optional Fallback)

- `OpenRgbClient` (`127.0.0.1:6742`, protocol v3) is retained as an optional module; G733 and G403 RGB lighting now work natively without `openrgb --server`.

## udev Rules

`assets/70-pineapple-hub.rules` grants `uaccess` and `0660` (`plugdev`) access to `046d:0ab5` and `046d:c08f` on both `hidraw` and `usb` subsystems so `pineapple-daemon` runs without root privileges.
