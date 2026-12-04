# Hardware Notes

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

## Logitech G733 Quirks

- Immediately after power-on, the headset may report `0 mV` battery voltage transiently.
- `BatteryEngine` rejects readings outside `2800..=4500 mV`, preserves the last valid state, applies a 5-sample moving average, maps voltage via a piecewise-linear Li-Po curve (`3500 mV` -> `0%`, `4180 mV` -> `100%`), and requires at least 5 minutes of discharge history before reporting remaining time.

## udev Rules

`assets/70-pineapple-hub.rules` grants `uaccess` and `0660` (`plugdev`) access to `046d:0ab5` and `046d:c08f` on both `hidraw` and `usb` subsystems so `pineapple-daemon` runs without root privileges.
