//! Logitech G733 LIGHTSPEED HID++ 2.0 hardware communication.

use hidapi::{HidApi, HidDevice};
use pineapple_core::error::PineappleError;
use pineapple_core::models::ChargingState;
use tracing::{debug, warn};

/// Logitech USB vendor ID.
pub const LOGITECH_VID: u16 = 0x046d;

/// Logitech G733 LIGHTSPEED wireless receiver product ID.
pub const G733_PID: u16 = 0x0ab5;

/// HID++ 2.0 vendor-defined usage page preferred for G733 control/telemetry.
pub const HIDPP_USAGE_PAGE: u16 = 0xff43;

const HIDPP_LONG_REPORT_ID: u8 = 0x11;
const HIDPP_RECEIVER_INDEX: u8 = 0xff;
const G733_SIDETONE_FEATURE_INDEX: u8 = 0x07;
const G733_SIDETONE_WRITE_FN: u8 = 0x1a;
const G733_BATTERY_FEATURE_INDEX: u8 = 0x08;
const G733_BATTERY_READ_FN: u8 = 0x0a;
const G733_INACTIVE_TIMEOUT_FN: u8 = 0x2a;
const READ_TIMEOUT_MS: i32 = 1000;
const MAX_READ_ATTEMPTS: usize = 5;

/// Raw battery telemetry frame decoded from a G733 HID++ 2.0 response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct G733RawBattery {
    /// Unfiltered battery voltage in millivolts.
    pub voltage_mv: u16,
    /// Charging status reported by the headset.
    pub charging: ChargingState,
}

/// Hardware backend abstraction for querying G733 battery telemetry.
pub trait G733Backend: Send {
    /// Polls the headset for a raw battery reading.
    fn poll_battery(&mut self) -> Result<G733RawBattery, PineappleError>;
}

/// Direct HID++ 2.0 G733 backend powered by `hidapi`.
#[derive(Default)]
pub struct HidapiG733Backend {
    device: Option<HidDevice>,
}

impl HidapiG733Backend {
    /// Creates a disconnected backend that opens the HID++ interface lazily on first poll.
    pub fn new() -> Self {
        Self { device: None }
    }

    /// Sets the G733 sidetone level (`0..=100`).
    pub fn set_sidetone(&mut self, level: u8) -> Result<(), PineappleError> {
        let mut req = [0u8; 20];
        req[0] = HIDPP_LONG_REPORT_ID;
        req[1] = HIDPP_RECEIVER_INDEX;
        req[2] = G733_SIDETONE_FEATURE_INDEX;
        req[3] = G733_SIDETONE_WRITE_FN;
        req[4] = level.min(100);
        self.write_report(&req)
    }

    /// Sets the G733 inactivity auto-power-off timeout in minutes (`0` disables).
    pub fn set_inactive_timeout(&mut self, minutes: u8) -> Result<(), PineappleError> {
        let mut req = [0u8; 20];
        req[0] = HIDPP_LONG_REPORT_ID;
        req[1] = HIDPP_RECEIVER_INDEX;
        req[2] = G733_BATTERY_FEATURE_INDEX;
        req[3] = G733_INACTIVE_TIMEOUT_FN;
        req[4] = minutes;
        self.write_report(&req)
    }

    fn write_report(&mut self, req: &[u8; 20]) -> Result<(), PineappleError> {
        let device = self.ensure_connected()?;
        if let Err(err) = device.write(req) {
            warn!(error = %err, "G733 HID++ write failed; resetting HID handle");
            self.device = None;
            return Err(PineappleError::Hardware(format!(
                "HID++ write failed: {err}"
            )));
        }
        Ok(())
    }

    fn ensure_connected(&mut self) -> Result<&HidDevice, PineappleError> {
        if self.device.is_none() {
            let api = HidApi::new().map_err(|err| PineappleError::Hardware(err.to_string()))?;
            let mut fallback_path = None;
            let mut preferred_path = None;

            for info in api.device_list() {
                if info.vendor_id() == LOGITECH_VID && info.product_id() == G733_PID {
                    if info.usage_page() == HIDPP_USAGE_PAGE {
                        preferred_path = Some(info.path().to_owned());
                        break;
                    }
                    if info.usage_page() >= 0xff00 && fallback_path.is_none() {
                        fallback_path = Some(info.path().to_owned());
                    }
                }
            }

            let path = preferred_path.or(fallback_path).ok_or_else(|| {
                PineappleError::DeviceNotFound("Logitech G733 HID++ interface not found".into())
            })?;

            let dev = api
                .open_path(&path)
                .map_err(|err| PineappleError::Hardware(format!("failed to open G733: {err}")))?;
            debug!("opened G733 HID++ interface");
            self.device = Some(dev);
        }

        Ok(self.device.as_ref().expect("device initialized above"))
    }

    fn query_battery(device: &HidDevice) -> Result<G733RawBattery, PineappleError> {
        // HID++ 2.0 20-byte long report querying G733 battery voltage & charging state.
        let mut req = [0u8; 20];
        req[0] = HIDPP_LONG_REPORT_ID;
        req[1] = HIDPP_RECEIVER_INDEX;
        req[2] = G733_BATTERY_FEATURE_INDEX;
        req[3] = G733_BATTERY_READ_FN;

        device
            .write(&req)
            .map_err(|err| PineappleError::Hardware(format!("HID++ write failed: {err}")))?;

        let mut buf = [0u8; 20];
        for _ in 0..MAX_READ_ATTEMPTS {
            let read = device
                .read_timeout(&mut buf, READ_TIMEOUT_MS)
                .map_err(|err| PineappleError::Hardware(format!("HID++ read failed: {err}")))?;
            if read == 0 {
                continue;
            }
            if read >= 7 && buf[0] == HIDPP_LONG_REPORT_ID && buf[2] == G733_BATTERY_FEATURE_INDEX {
                let voltage_mv = u16::from_be_bytes([buf[4], buf[5]]);
                let charging = match buf[6] {
                    0x01 => ChargingState::Discharging,
                    0x03 => ChargingState::Charging,
                    0x04 => ChargingState::Full,
                    _ => ChargingState::Unknown,
                };
                return Ok(G733RawBattery {
                    voltage_mv,
                    charging,
                });
            }
        }

        Err(PineappleError::Hardware(
            "timed out waiting for G733 HID++ battery response".into(),
        ))
    }
}

impl G733Backend for HidapiG733Backend {
    fn poll_battery(&mut self) -> Result<G733RawBattery, PineappleError> {
        let device = self.ensure_connected()?;
        match Self::query_battery(device) {
            Ok(reading) => Ok(reading),
            Err(err) => {
                // Drop handle so the next poll attempts clean reconnection.
                warn!(error = %err, "G733 poll failed; resetting HID handle");
                self.device = None;
                Err(err)
            }
        }
    }
}
