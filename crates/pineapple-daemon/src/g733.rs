//! Logitech G733 LIGHTSPEED HID++ 2.0 hardware communication and dynamic feature discovery.

use std::fs;
use std::path::Path;

use hidapi::{HidApi, HidDevice};
use pineapple_core::error::PineappleError;
use pineapple_core::models::{BatteryState, ChargingState, RgbConfig, RgbEffect};
use tracing::{debug, warn};

use crate::battery::percentage_to_voltage;
use crate::rgb::{
    battery_reactive_rgb, normalize_rgb_config, parse_hex_color, scale_rgb_brightness,
};

/// Logitech USB vendor ID.
pub const LOGITECH_VID: u16 = 0x046d;

/// Logitech G733 LIGHTSPEED wireless receiver product ID.
pub const G733_PID: u16 = 0x0ab5;

/// Logitech G733 wired USB-C charging interface product ID.
pub const G733_WIRED_PID: u16 = 0x0ab6;

/// HID++ 2.0 vendor-defined usage page preferred for G733 control/telemetry.
pub const HIDPP_USAGE_PAGE: u16 = 0xff43;

const HIDPP_LONG_REPORT_ID: u8 = 0x11;
const HIDPP_RECEIVER_INDEX: u8 = 0xff;
const HIDPP_ERROR_FEATURE: u8 = 0xff;

const FEATURE_ROOT: u8 = 0x00;
const ROOT_GET_FEATURE_FN: u8 = 0x0a;

const FEATURE_ID_RGB_EFFECTS: u16 = 0x8070;
const FEATURE_ID_SIDETONE: u16 = 0x8300;
const FEATURE_ID_BATTERY_ADC: u16 = 0x1f20;
const FEATURE_ID_UNIFIED_BATTERY: u16 = 0x1004;
const FEATURE_ID_BATTERY_LEVEL: u16 = 0x1000;

const RGB_GET_COUNT_FN: u8 = 0x0a;
const RGB_SET_EFFECT_FN: u8 = 0x3a;
const SIDETONE_GET_FN: u8 = 0x0a;
const SIDETONE_SET_FN: u8 = 0x1a;
const BATTERY_GET_VOLTAGE_FN: u8 = 0x0a;
const TIMEOUT_GET_FN: u8 = 0x1a;
const TIMEOUT_SET_FN: u8 = 0x2a;

const READ_TIMEOUT_MS: i32 = 350;
const MAX_READ_ATTEMPTS: usize = 2;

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

#[derive(Debug, Default, Clone, Copy)]
struct G733Features {
    rgb: Option<u8>,
    sidetone: Option<u8>,
    battery: Option<u8>,
}

/// Maps UI speed (`1..=10`) to HID++ `0x8070` effect period in milliseconds (`10000..=1000`).
pub fn speed_to_period_ms(speed: u8) -> u16 {
    11_000 - u16::from(speed.clamp(1, 10)) * 1_000
}

/// Builds the 16-byte parameter payload for HID++ `0x8070` `setZoneEffect` (`fn 0x3a`)
/// at full brightness (`100%`).
#[allow(dead_code)]
pub fn build_g733_led_params(
    zone: u8,
    effect: RgbEffect,
    rgb: (u8, u8, u8),
    speed: u8,
) -> [u8; 16] {
    build_g733_led_params_with_brightness(zone, effect, rgb, speed, 100)
}

/// Builds the 16-byte parameter payload for HID++ `0x8070` `setZoneEffect` (`fn 0x3a`)
/// with explicit `brightness` (`0..=100`).
pub fn build_g733_led_params_with_brightness(
    zone: u8,
    effect: RgbEffect,
    rgb: (u8, u8, u8),
    speed: u8,
    brightness: u8,
) -> [u8; 16] {
    let mut params = [0u8; 16];
    params[0] = zone;
    let clamped_bright = brightness.min(100);
    if clamped_bright == 0 {
        params[1] = 0x00;
        params[12] = 0x01;
        return params;
    }

    let [p_hi, p_lo] = speed_to_period_ms(speed).to_be_bytes();
    let scaled = scale_rgb_brightness(rgb, clamped_bright);

    match effect {
        RgbEffect::Off => {
            params[1] = 0x00;
        }
        RgbEffect::Fixed | RgbEffect::BatteryReactive => {
            params[1] = 0x01;
            params[2] = scaled.0;
            params[3] = scaled.1;
            params[4] = scaled.2;
        }
        RgbEffect::Breathing => {
            params[1] = 0x02;
            params[2] = scaled.0;
            params[3] = scaled.1;
            params[4] = scaled.2;
            params[5] = p_hi;
            params[6] = p_lo;
            params[8] = clamped_bright.clamp(1, 100);
        }
        RgbEffect::Cycle => {
            params[1] = 0x03;
            params[7] = p_hi;
            params[8] = p_lo;
            params[9] = clamped_bright.clamp(1, 100);
        }
    }

    // Request onboard/persistent storage for firmware versions that support it.
    params[12] = 0x01;
    params
}

/// Direct HID++ 2.0 G733 backend powered by `hidapi` with dynamic Root (`0x0000`) discovery.
#[derive(Default)]
pub struct HidapiG733Backend {
    device: Option<HidDevice>,
    features: G733Features,
}

impl HidapiG733Backend {
    /// Creates a disconnected backend that opens the HID++ interface lazily on first use.
    pub fn new() -> Self {
        Self {
            device: None,
            features: G733Features::default(),
        }
    }

    /// Reads the current G733 sidetone level (`0..=100`).
    pub fn get_sidetone(&mut self) -> Result<u8, PineappleError> {
        let resp = self.request_with_rediscovery(
            |f| f.sidetone,
            "G733 sidetone feature (0x8300) not discovered",
            SIDETONE_GET_FN,
            &[],
        )?;
        Ok(resp[4])
    }

    /// Sets the G733 sidetone level (`0..=100`).
    pub fn set_sidetone(&mut self, level: u8) -> Result<(), PineappleError> {
        self.request_with_rediscovery(
            |f| f.sidetone,
            "G733 sidetone feature (0x8300) not discovered",
            SIDETONE_SET_FN,
            &[level.min(100)],
        )?;
        Ok(())
    }

    /// Reads the current G733 inactivity auto-power-off timeout in minutes.
    pub fn get_inactive_timeout(&mut self) -> Result<u8, PineappleError> {
        let resp = self.request_with_rediscovery(
            |f| f.battery,
            "G733 timeout feature (0x1f20) not discovered",
            TIMEOUT_GET_FN,
            &[],
        )?;
        Ok(resp[4])
    }

    /// Sets the G733 inactivity auto-power-off timeout in minutes (`0` disables).
    pub fn set_inactive_timeout(&mut self, minutes: u8) -> Result<(), PineappleError> {
        self.request_with_rediscovery(
            |f| f.battery,
            "G733 timeout feature (0x1f20) not discovered",
            TIMEOUT_SET_FN,
            &[minutes],
        )?;
        Ok(())
    }

    /// Applies RGB lighting across all G733 zones via HID++ `0x8070`.
    pub fn set_rgb(
        &mut self,
        config: &RgbConfig,
        battery: Option<&BatteryState>,
    ) -> Result<(), PineappleError> {
        let normalized = normalize_rgb_config(config.clone());
        let effective = if normalized.effect == RgbEffect::BatteryReactive {
            battery
                .map(|b| battery_reactive_rgb(b, &normalized))
                .unwrap_or(normalized)
        } else {
            normalized
        };

        let effect = if !effective.enabled || effective.brightness == 0 {
            RgbEffect::Off
        } else {
            effective.effect
        };
        let primary_rgb = if effect == RgbEffect::Off {
            (0, 0, 0)
        } else {
            parse_hex_color(&effective.color_hex)?
        };
        let secondary_rgb = if effect == RgbEffect::Off {
            (0, 0, 0)
        } else if !effective.sync_zones
            && let Some(ref sec_hex) = effective.secondary_color_hex
        {
            parse_hex_color(sec_hex).unwrap_or(primary_rgb)
        } else {
            primary_rgb
        };

        let count_resp = self.request_with_rediscovery(
            |f| f.rgb,
            "G733 RGB feature (0x8070) not discovered",
            RGB_GET_COUNT_FN,
            &[],
        )?;
        let zones = count_resp[4].clamp(1, 2);

        for zone in 0..zones {
            let zone_rgb = if zone == 1 {
                secondary_rgb
            } else {
                primary_rgb
            };
            let mut params = build_g733_led_params_with_brightness(
                zone,
                effect,
                zone_rgb,
                effective.speed,
                effective.brightness,
            );
            if self
                .request_with_rediscovery(
                    |f| f.rgb,
                    "G733 RGB feature (0x8070) not discovered",
                    RGB_SET_EFFECT_FN,
                    &params,
                )
                .is_err()
            {
                params[12] = 0x00;
                self.request_with_rediscovery(
                    |f| f.rgb,
                    "G733 RGB feature (0x8070) not discovered",
                    RGB_SET_EFFECT_FN,
                    &params,
                )?;
            }
        }
        Ok(())
    }

    fn request_with_rediscovery<F>(
        &mut self,
        get_idx: F,
        missing_msg: &str,
        fn_sw: u8,
        params: &[u8],
    ) -> Result<[u8; 20], PineappleError>
    where
        F: Fn(&G733Features) -> Option<u8>,
    {
        self.ensure_connected()?;
        let idx = match get_idx(&self.features) {
            Some(i) => i,
            None => {
                self.rediscover_features()?;
                get_idx(&self.features)
                    .ok_or_else(|| PineappleError::Unsupported(missing_msg.to_string()))?
            }
        };

        match self.hidpp_request(idx, fn_sw, params) {
            Ok(resp) => Ok(resp),
            Err(err) if is_hidpp_error_05(&err) => {
                warn!("G733 returned HID++ 0x05; triggering immediate Root (0x0000) rediscovery");
                self.rediscover_features()?;
                let new_idx = get_idx(&self.features)
                    .ok_or_else(|| PineappleError::Unsupported(missing_msg.to_string()))?;
                self.hidpp_request(new_idx, fn_sw, params)
            }
            Err(err) => Err(err),
        }
    }

    fn rediscover_features(&mut self) -> Result<(), PineappleError> {
        self.reset_connection();
        self.ensure_connected()
    }

    fn ensure_connected(&mut self) -> Result<(), PineappleError> {
        if self.device.is_some() {
            return Ok(());
        }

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

        self.features = G733Features {
            rgb: self.discover_feature(FEATURE_ID_RGB_EFFECTS),
            sidetone: self.discover_feature(FEATURE_ID_SIDETONE),
            battery: self.discover_feature(FEATURE_ID_BATTERY_ADC),
        };
        debug!(?self.features, "discovered G733 HID++ 2.0 feature indices");
        Ok(())
    }

    fn discover_feature(&mut self, feature_id: u16) -> Option<u8> {
        let [hi, lo] = feature_id.to_be_bytes();
        let resp = self
            .hidpp_request(FEATURE_ROOT, ROOT_GET_FEATURE_FN, &[hi, lo])
            .ok()?;
        let idx = resp[4];
        if idx == 0 { None } else { Some(idx) }
    }

    fn hidpp_request(
        &mut self,
        feature_idx: u8,
        fn_sw: u8,
        params: &[u8],
    ) -> Result<[u8; 20], PineappleError> {
        let mut req = [0u8; 20];
        req[0] = HIDPP_LONG_REPORT_ID;
        req[1] = HIDPP_RECEIVER_INDEX;
        req[2] = feature_idx;
        req[3] = fn_sw;
        let copy_len = params.len().min(16);
        req[4..4 + copy_len].copy_from_slice(&params[..copy_len]);

        let Some(device) = self.device.as_ref() else {
            return Err(PineappleError::DeviceNotFound(
                "Logitech G733 not connected".into(),
            ));
        };

        if let Err(err) = device.write(&req) {
            self.reset_connection();
            return Err(PineappleError::Hardware(format!(
                "HID++ write failed: {err}"
            )));
        }

        let mut buf = [0u8; 20];
        for _ in 0..MAX_READ_ATTEMPTS {
            let read = match device.read_timeout(&mut buf, READ_TIMEOUT_MS) {
                Ok(n) => n,
                Err(err) => {
                    self.reset_connection();
                    return Err(PineappleError::Hardware(format!(
                        "HID++ read failed: {err}"
                    )));
                }
            };
            if read == 0 {
                continue;
            }
            if read >= 6
                && buf[0] == HIDPP_LONG_REPORT_ID
                && (buf[2] == feature_idx || buf[2] == HIDPP_ERROR_FEATURE)
            {
                if buf[2] == HIDPP_ERROR_FEATURE {
                    let code = buf[5];
                    if code == 0x05 {
                        self.reset_connection();
                    }
                    return Err(PineappleError::Hardware(format!(
                        "G733 HID++ error code 0x{code:02x} for feature 0x{feature_idx:02x}"
                    )));
                }
                return Ok(buf);
            }
        }

        self.reset_connection();
        Err(PineappleError::Hardware(
            "timed out waiting for G733 HID++ response".into(),
        ))
    }

    fn reset_connection(&mut self) {
        warn!("resetting G733 HID++ handle");
        self.device = None;
        self.features = G733Features::default();
    }
}

impl G733Backend for HidapiG733Backend {
    fn poll_battery(&mut self) -> Result<G733RawBattery, PineappleError> {
        self.ensure_connected()?;
        let idx = self.features.battery.ok_or_else(|| {
            PineappleError::Unsupported("G733 battery feature (0x1f20) not discovered".into())
        })?;
        // Single fast probe; on 0x05/timeout the daemon poll loop runs a 600ms fast-verify burst.
        let buf = self.hidpp_request(idx, BATTERY_GET_VOLTAGE_FN, &[])?;
        let voltage_mv = u16::from_be_bytes([buf[4], buf[5]]);
        let charging = match buf[6] {
            0x01 => ChargingState::Discharging,
            0x02 | 0x03 => ChargingState::Charging,
            0x04 | 0x05 => ChargingState::Full,
            _ => ChargingState::Unknown,
        };
        Ok(G733RawBattery {
            voltage_mv,
            charging,
        })
    }
}

/// Probes battery telemetry for the wired G733 USB-C charging interface (`046d:0ab6`),
/// checking Linux `/sys/class/power_supply/*` first and then direct HID++ 2.0 over `046d:0ab6`.
pub fn poll_wired_g733_battery() -> Option<G733RawBattery> {
    if let Some(sysfs_bat) = poll_g733_sysfs_power_supply() {
        return Some(sysfs_bat);
    }
    poll_g733_wired_hidpp()
}

fn poll_g733_sysfs_power_supply() -> Option<G733RawBattery> {
    let entries = fs::read_dir(Path::new("/sys/class/power_supply")).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let canonical = fs::canonicalize(&path)
            .ok()
            .map(|p| p.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let uevent = fs::read_to_string(path.join("uevent"))
            .unwrap_or_default()
            .to_ascii_lowercase();
        let model = fs::read_to_string(path.join("model_name"))
            .unwrap_or_default()
            .to_ascii_lowercase();

        let is_g733 =
            (canonical.contains("046d") || uevent.contains("046d") || model.contains("g733"))
                && (canonical.contains("0ab6")
                    || canonical.contains("0ab5")
                    || uevent.contains("0ab6")
                    || uevent.contains("0ab5")
                    || model.contains("g733"));
        if !is_g733 {
            continue;
        }

        let voltage_mv = fs::read_to_string(path.join("voltage_now"))
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .map(|uv| (uv / 1000) as u16)
            .filter(|&mv| (2800..=4500).contains(&mv))
            .or_else(|| {
                fs::read_to_string(path.join("capacity"))
                    .ok()
                    .and_then(|s| s.trim().parse::<u8>().ok())
                    .map(percentage_to_voltage)
            })?;

        let status_str = fs::read_to_string(path.join("status"))
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let charging = if status_str == "full" || voltage_mv >= 4195 {
            ChargingState::Full
        } else {
            ChargingState::Charging
        };

        return Some(G733RawBattery {
            voltage_mv,
            charging,
        });
    }
    None
}

fn poll_g733_wired_hidpp() -> Option<G733RawBattery> {
    let api = HidApi::new().ok()?;
    let mut candidate_paths = Vec::new();
    for info in api.device_list() {
        if info.vendor_id() == LOGITECH_VID && info.product_id() == G733_WIRED_PID {
            if info.usage_page() == HIDPP_USAGE_PAGE {
                candidate_paths.insert(0, info.path().to_owned());
            } else {
                candidate_paths.push(info.path().to_owned());
            }
        }
    }

    for path in candidate_paths {
        let Ok(dev) = api.open_path(&path) else {
            continue;
        };
        for dev_idx in [HIDPP_RECEIVER_INDEX, 0x01, 0x00] {
            if let Some(idx) = wired_discover_feature(&dev, dev_idx, FEATURE_ID_BATTERY_ADC)
                && let Some(buf) =
                    wired_hidpp_request(&dev, dev_idx, idx, BATTERY_GET_VOLTAGE_FN, &[])
            {
                let voltage_mv = u16::from_be_bytes([buf[4], buf[5]]);
                if (2800..=4500).contains(&voltage_mv) {
                    let charging = match buf[6] {
                        0x04 | 0x05 => ChargingState::Full,
                        _ if voltage_mv >= 4195 => ChargingState::Full,
                        _ => ChargingState::Charging,
                    };
                    return Some(G733RawBattery {
                        voltage_mv,
                        charging,
                    });
                }
            }

            if let Some(idx) = wired_discover_feature(&dev, dev_idx, FEATURE_ID_UNIFIED_BATTERY)
                && let Some(buf) = wired_hidpp_request(&dev, dev_idx, idx, 0x1a, &[])
            {
                let pct = buf[4].min(100);
                let charging = match buf[6] {
                    0x03 => ChargingState::Full,
                    _ if pct >= 100 => ChargingState::Full,
                    _ => ChargingState::Charging,
                };
                return Some(G733RawBattery {
                    voltage_mv: percentage_to_voltage(pct),
                    charging,
                });
            }

            if let Some(idx) = wired_discover_feature(&dev, dev_idx, FEATURE_ID_BATTERY_LEVEL)
                && let Some(buf) = wired_hidpp_request(&dev, dev_idx, idx, 0x0a, &[])
            {
                let pct = buf[4].min(100);
                let charging = match buf[6] {
                    0x03 | 0x04 => ChargingState::Full,
                    _ if pct >= 100 => ChargingState::Full,
                    _ => ChargingState::Charging,
                };
                return Some(G733RawBattery {
                    voltage_mv: percentage_to_voltage(pct),
                    charging,
                });
            }
        }
    }
    None
}

fn wired_discover_feature(device: &HidDevice, dev_idx: u8, feature_id: u16) -> Option<u8> {
    let [hi, lo] = feature_id.to_be_bytes();
    let resp = wired_hidpp_request(
        device,
        dev_idx,
        FEATURE_ROOT,
        ROOT_GET_FEATURE_FN,
        &[hi, lo],
    )?;
    let idx = resp[4];
    if idx == 0 { None } else { Some(idx) }
}

fn wired_hidpp_request(
    device: &HidDevice,
    dev_idx: u8,
    feature_idx: u8,
    fn_sw: u8,
    params: &[u8],
) -> Option<[u8; 20]> {
    let mut req = [0u8; 20];
    req[0] = HIDPP_LONG_REPORT_ID;
    req[1] = dev_idx;
    req[2] = feature_idx;
    req[3] = fn_sw;
    let copy_len = params.len().min(16);
    req[4..4 + copy_len].copy_from_slice(&params[..copy_len]);
    device.write(&req).ok()?;

    let mut buf = [0u8; 20];
    for _ in 0..MAX_READ_ATTEMPTS {
        let read = device.read_timeout(&mut buf, 200).ok()?;
        if read == 0 {
            continue;
        }
        if read >= 6 && buf[0] == HIDPP_LONG_REPORT_ID && buf[2] == feature_idx {
            return Some(buf);
        }
        if read >= 6 && buf[0] == HIDPP_LONG_REPORT_ID && buf[2] == HIDPP_ERROR_FEATURE {
            return None;
        }
    }
    None
}

fn is_hidpp_error_05(err: &PineappleError) -> bool {
    matches!(err, PineappleError::Hardware(msg) if msg.contains("error code 0x05"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_maps_to_hidpp_period_ms() {
        assert_eq!(speed_to_period_ms(1), 10000);
        assert_eq!(speed_to_period_ms(10), 1000);
    }

    #[test]
    fn led_params_encode_modes_and_colors() {
        let off = build_g733_led_params(0, RgbEffect::Off, (255, 0, 0), 5);
        assert_eq!(off[0..2], [0, 0x00]);

        let fixed = build_g733_led_params(1, RgbEffect::Fixed, (0x11, 0x22, 0x33), 5);
        assert_eq!(fixed[0..5], [1, 0x01, 0x11, 0x22, 0x33]);

        let breathing = build_g733_led_params(0, RgbEffect::Breathing, (0xff, 0xaa, 0x00), 6);
        assert_eq!(breathing[0..5], [0, 0x02, 0xff, 0xaa, 0x00]);
        assert_eq!(u16::from_be_bytes([breathing[5], breathing[6]]), 5000);
        assert_eq!(breathing[8], 0x64);

        let cycle = build_g733_led_params(1, RgbEffect::Cycle, (0, 0, 0), 10);
        assert_eq!(cycle[0..2], [1, 0x03]);
        assert_eq!(u16::from_be_bytes([cycle[7], cycle[8]]), 1000);
        assert_eq!(cycle[9], 0x64);
        assert_eq!(cycle[12], 0x01);
        assert_eq!(fixed[12], 0x01);

        let dimmed =
            build_g733_led_params_with_brightness(0, RgbEffect::Fixed, (200, 100, 50), 5, 50);
        assert_eq!(dimmed[0..5], [0, 0x01, 100, 50, 25]);

        let zero_bright =
            build_g733_led_params_with_brightness(1, RgbEffect::Cycle, (255, 255, 255), 5, 0);
        assert_eq!(zero_bright[0..2], [1, 0x00]);
    }
}
