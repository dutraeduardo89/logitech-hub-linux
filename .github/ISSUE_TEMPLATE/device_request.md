---
name: Device Support Request
about: Request or contribute support for another Logitech peripheral
title: "[Device] "
labels: enhancement, hardware
---

## Device Information
- **Model Name:** (e.g., Logitech G PRO X SUPERLIGHT 2)
- **USB Vendor:Product ID (`lsusb | grep -i 046d`):** (e.g., `046d:c54d`)
- **Connection Type:** LIGHTSPEED / Wired USB / Unifying / Bolt
- **Category:** Mouse / Headset / Keyboard / Webcam

## Backend Support Check
- Does `ratbagctl list` detect this device? (Yes / No)
- Does `logihub status` already list this device via `assets/devices.toml` or generic fallback? (Yes / No)

## Desired Capabilities
- [ ] Battery telemetry
- [ ] DPI stages & polling rate
- [ ] Button remapping
- [ ] RGB lighting (`LIGHTSYNC`)
- [ ] Sidetone / auto-off timeout

## Additional Notes
Attach HID++ feature table or `ratbagctl <device> info` output if available.
