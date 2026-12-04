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

## Logitech G403 HERO (`ratbagd`)

- Discovered on `org.freedesktop.ratbag1` by `Model` prefix `usb:046d:c08f` (or `Name` containing `G403`).
- Exposes 1 onboard profile (`Index = 0`), 5 DPI resolution stages (`100..=25600` DPI), and `ReportRate` (`125`/`250`/`500`/`1000` Hz).
- `Resolution` D-Bus property may be encoded as `u32` or `(u32, u32)` depending on `ratbagd` driver/version; `pineapple-daemon` handles both.

## OpenRGB SDK (`127.0.0.1:6742`)

- Connects over TCP using OpenRGB SDK protocol v3 (`ORGB` binary framing) to discover controllers, zones, and modes.
- Supports `fixed`, `breathing`, `cycle`, `battery_reactive`, and `off`.
- If `openrgb --server` is offline, `pineapple-daemon` returns a structured `hardware_error` without panicking.

## udev Rules

`assets/70-pineapple-hub.rules` grants `uaccess` and `0660` (`plugdev`) access to `046d:0ab5` and `046d:c08f` on both `hidraw` and `usb` subsystems so `pineapple-daemon` runs without root privileges.
