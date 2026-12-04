# Adding New Logitech Devices

Logitech Hub Linux separates hardware communication into modular backend traits inside `crates/pineapple-daemon/src/devices.rs`.

## Steps

1. **Add udev rules**
   Add the device's USB Vendor/Product ID (`046d:<PID>`) to `assets/70-logitech-hub-linux.rules` for both `hidraw` and `usb` subsystems.

2. **Register the device descriptor**
   Add a `DeviceDescriptor` entry in `DeviceRegistry::with_defaults()` inside `crates/pineapple-daemon/src/devices.rs`.

3. **Implement the appropriate backend trait**
   - **Mice** (`G502`, `G305`, etc.): reuse `ratbagd` over D-Bus (`org.freedesktop.ratbag1`) by matching the `usb:046d:<pid>` prefix and implementing `MouseDevice` / `RgbDevice`.
   - **Wireless Headsets** (`G Pro X`, `G535`, etc.): use `hidapi` with HID++ 2.0 Root Feature (`0x0000`) dynamic index discovery (never hardcode feature indices across firmware versions) and implement `HeadsetDevice`.

4. **Test without requiring physical hardware**
   Add unit tests for packet encoding, parsing, and error handling so CI validates every device module cleanly.
