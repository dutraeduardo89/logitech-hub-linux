//! Logitech G733 LIGHTSPEED HID++ 2.0 hardware communication and dynamic feature discovery.

use std::collections::VecDeque;
use std::fs;
use std::path::Path;

use hidapi::{HidApi, HidDevice};
use logihub_core::error::LogiHubError;
use logihub_core::models::{BatteryState, ChargingState, RgbConfig, RgbEffect};
use tracing::{debug, info};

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

const HIDPP_SHORT_REPORT_ID: u8 = 0x10;
const HIDPP_LONG_REPORT_ID: u8 = 0x11;
const HIDPP_RECEIVER_INDEX: u8 = 0xff;
const HIDPP_ERROR_FEATURE: u8 = 0xff;

const FEATURE_ROOT: u8 = 0x00;
const ROOT_GET_FEATURE_FN: u8 = 0x0a;

const FEATURE_ID_RGB_EFFECTS: u16 = 0x8070;
const FEATURE_ID_SIDETONE: u16 = 0x8300;
const FEATURE_ID_BATTERY_ADC: u16 = 0x1f20;
const FEATURE_ID_UNIFIED_BATTERY: u16 = 0x1004;
const FEATURE_ID_BATTERY_VOLTAGE: u16 = 0x1001;
const FEATURE_ID_BATTERY_LEVEL: u16 = 0x1000;

const RGB_GET_COUNT_FN: u8 = 0x0a;
const RGB_SET_EFFECT_FN: u8 = 0x3a;
const SIDETONE_GET_FN: u8 = 0x0a;
const SIDETONE_SET_FN: u8 = 0x1a;
const BATTERY_GET_VOLTAGE_FN: u8 = 0x0a;
const BATTERY_1001_GET_VOLTAGE_FN: u8 = 0x0a;
const BATTERY_1004_GET_STATUS_FN: u8 = 0x1a;
const BATTERY_1000_GET_LEVEL_FN: u8 = 0x0a;
const TIMEOUT_GET_FN: u8 = 0x1a;
const TIMEOUT_SET_FN: u8 = 0x2a;

const READ_TIMEOUT_MS: i32 = 250;
const MAX_READ_ATTEMPTS: usize = 4;

/// Raw battery telemetry frame decoded from a G733 HID++ 2.0 response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct G733RawBattery {
    /// Unfiltered battery voltage in millivolts.
    pub voltage_mv: u16,
    /// Charging status reported by the headset.
    pub charging: ChargingState,
    /// Direct battery percentage when reported natively by the hardware (`0x1004`, `0x1000`, sysfs `capacity`).
    pub reported_pct: Option<u8>,
}

/// Spontaneous asynchronous HID++ event emitted by the G733 LIGHTSPEED dongle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum G733AsyncEvent {
    /// Headset broadcast an immediate battery/charging telemetry update.
    Battery(G733RawBattery),
    /// Dongle reported wireless link state transition (`0x41` DeviceConnection).
    LinkChanged {
        /// `true` when the wireless headset link became active, `false` when disconnected/standby.
        connected: bool,
    },
}

/// Hardware backend abstraction for querying G733 battery telemetry.
pub trait G733Backend: Send {
    /// Polls the headset for a raw battery reading.
    fn poll_battery(&mut self) -> Result<G733RawBattery, LogiHubError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BatteryFeature {
    Adc1f20(u8),
    Unified1004(u8),
    Voltage1001(u8),
    Level1000(u8),
}

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct G733Features {
    pub(crate) rgb: Option<u8>,
    pub(crate) sidetone: Option<u8>,
    pub(crate) timeout: Option<u8>,
    pub(crate) battery: Option<BatteryFeature>,
}

/// Decodes a spontaneous/asynchronous HID++ frame received from the G733 dongle.
pub(crate) fn parse_g733_async_frame(
    buf: &[u8],
    features: &G733Features,
) -> Option<G733AsyncEvent> {
    if buf.len() < 7 || (buf[0] != HIDPP_LONG_REPORT_ID && buf[0] != HIDPP_SHORT_REPORT_ID) {
        return None;
    }

    // HID++ 1.0 receiver wireless link notification (sub-ID 0x41: bit 6 set = link off/standby).
    if buf[2] == 0x41 {
        let link_off = (buf[4] & 0x40) != 0;
        return Some(G733AsyncEvent::LinkChanged {
            connected: !link_off,
        });
    }

    // Unsolicited HID++ 2.0 event broadcast uses software_id == 0x00 in low nibble of buf[3].
    let sw_id = buf[3] & 0x0f;
    if sw_id != 0x00 {
        return None;
    }

    let feat_idx = buf[2];
    match features.battery {
        Some(BatteryFeature::Adc1f20(idx)) if feat_idx == idx => {
            parse_battery_1f20(buf).map(G733AsyncEvent::Battery)
        }
        Some(BatteryFeature::Unified1004(idx)) if feat_idx == idx => {
            parse_battery_1004(buf).map(G733AsyncEvent::Battery)
        }
        Some(BatteryFeature::Voltage1001(idx)) if feat_idx == idx => {
            parse_battery_1001(buf).map(G733AsyncEvent::Battery)
        }
        Some(BatteryFeature::Level1000(idx)) if feat_idx == idx => {
            parse_battery_1000(buf).map(G733AsyncEvent::Battery)
        }
        _ => None,
    }
}

pub(crate) fn parse_battery_1f20(buf: &[u8]) -> Option<G733RawBattery> {
    if buf.len() < 7 {
        return None;
    }
    let voltage_mv = u16::from_be_bytes([buf[4], buf[5]]);
    if !(2800..=4500).contains(&voltage_mv) {
        return None;
    }
    let charging = match buf[6] {
        0x01 => ChargingState::Discharging,
        0x02 | 0x03 => ChargingState::Charging,
        0x04 | 0x05 => ChargingState::Full,
        _ => ChargingState::Unknown,
    };
    Some(G733RawBattery {
        voltage_mv,
        charging,
        reported_pct: None,
    })
}

pub(crate) fn parse_battery_1001(buf: &[u8]) -> Option<G733RawBattery> {
    if buf.len() < 7 {
        return None;
    }
    let voltage_mv = u16::from_be_bytes([buf[4], buf[5]]);
    if !(2800..=4500).contains(&voltage_mv) {
        return None;
    }
    let flags = buf[6];
    let charging = if (flags & 0x80) != 0 {
        if (flags & 0x07) == 0x03 || voltage_mv >= 4195 {
            ChargingState::Full
        } else {
            ChargingState::Charging
        }
    } else {
        ChargingState::Discharging
    };
    Some(G733RawBattery {
        voltage_mv,
        charging,
        reported_pct: None,
    })
}

pub(crate) fn parse_battery_1004(buf: &[u8]) -> Option<G733RawBattery> {
    if buf.len() < 7 {
        return None;
    }
    let pct = buf[4];
    if pct > 100 {
        return None;
    }
    if pct == 0 && (buf[5] & 0x0f) == 0 && !matches!(buf[6], 1..=4) {
        return None;
    }
    let charging = match buf[6] {
        0x00 => ChargingState::Discharging,
        0x01 | 0x02 | 0x04 => ChargingState::Charging,
        0x03 => ChargingState::Full,
        _ => ChargingState::Unknown,
    };
    Some(G733RawBattery {
        voltage_mv: percentage_to_voltage(pct),
        charging,
        reported_pct: Some(pct),
    })
}

pub(crate) fn parse_battery_1000(buf: &[u8]) -> Option<G733RawBattery> {
    if buf.len() < 7 {
        return None;
    }
    let pct = buf[4];
    if pct > 100 {
        return None;
    }
    if pct == 0 && !matches!(buf[6], 1..=4) {
        return None;
    }
    let charging = match buf[6] {
        0x00 => ChargingState::Discharging,
        0x01 | 0x02 | 0x04 => ChargingState::Charging,
        0x03 => ChargingState::Full,
        _ => ChargingState::Unknown,
    };
    Some(G733RawBattery {
        voltage_mv: percentage_to_voltage(pct),
        charging,
        reported_pct: Some(pct),
    })
}

/// Re-exported unified period mapping so G733 (`0x8070`) and G403 share identical animation cadence.
pub use crate::rgb::speed_to_period_ms;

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
            params[2] = rgb.0;
            params[3] = rgb.1;
            params[4] = rgb.2;
            params[5] = p_hi;
            params[6] = p_lo;
            params[7] = 0x00; // waveform = 0x00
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
    pending_events: VecDeque<G733AsyncEvent>,
    standby: bool,
}

impl HidapiG733Backend {
    /// Creates a disconnected backend that opens the HID++ interface lazily on first use.
    pub fn new() -> Self {
        Self {
            device: None,
            features: G733Features::default(),
            pending_events: VecDeque::new(),
            standby: false,
        }
    }

    /// Reads the current G733 sidetone level (`0..=100`).
    pub fn get_sidetone(&mut self) -> Result<u8, LogiHubError> {
        let resp = self.request_with_rediscovery(
            |f| f.sidetone,
            "G733 sidetone feature (0x8300) not discovered",
            SIDETONE_GET_FN,
            &[],
        )?;
        Ok(resp[4].min(100))
    }

    /// Sets the G733 sidetone level (`0..=100`).
    pub fn set_sidetone(&mut self, level: u8) -> Result<(), LogiHubError> {
        self.request_with_rediscovery(
            |f| f.sidetone,
            "G733 sidetone feature (0x8300) not discovered",
            SIDETONE_SET_FN,
            &[level.min(100)],
        )?;
        Ok(())
    }

    /// Reads the current G733 inactivity auto-power-off timeout in minutes.
    pub fn get_inactive_timeout(&mut self) -> Result<u8, LogiHubError> {
        let resp = self.request_with_rediscovery(
            |f| f.timeout,
            "G733 timeout feature (0x1f20) not discovered",
            TIMEOUT_GET_FN,
            &[],
        )?;
        Ok(resp[4])
    }

    /// Sets the G733 inactivity auto-power-off timeout in minutes (`0` disables).
    pub fn set_inactive_timeout(&mut self, minutes: u8) -> Result<(), LogiHubError> {
        self.request_with_rediscovery(
            |f| f.timeout,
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
    ) -> Result<(), LogiHubError> {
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
    ) -> Result<[u8; 20], LogiHubError>
    where
        F: Fn(&G733Features) -> Option<u8>,
    {
        self.ensure_connected()?;
        let idx = match get_idx(&self.features) {
            Some(i) => i,
            None => {
                self.discover_all_features()?;
                get_idx(&self.features)
                    .ok_or_else(|| LogiHubError::Unsupported(missing_msg.to_string()))?
            }
        };

        match self.hidpp_request(idx, fn_sw, params) {
            Ok(resp) => {
                self.note_online();
                Ok(resp)
            }
            Err(err) if is_hidpp_error_05(&err) => {
                debug!(
                    "G733 returned HID++ 0x05; refreshing Root (0x0000) features on open handle"
                );
                self.features = G733Features::default();
                self.discover_all_features()?;
                let new_idx = get_idx(&self.features)
                    .ok_or_else(|| LogiHubError::Unsupported(missing_msg.to_string()))?;
                let resp = self.hidpp_request(new_idx, fn_sw, params)?;
                self.note_online();
                Ok(resp)
            }
            Err(err) => Err(err),
        }
    }

    fn note_online(&mut self) {
        if self.standby {
            self.standby = false;
            info!("Logitech G733 HID++ link active");
        }
    }

    fn note_standby(&mut self) {
        if !self.standby {
            self.standby = true;
            debug!("Logitech G733 headset offline or in standby; keeping dongle handle open");
        }
    }

    fn ensure_dongle_open(&mut self) -> Result<(), LogiHubError> {
        if self.device.is_some() {
            return Ok(());
        }

        let api = HidApi::new().map_err(|err| LogiHubError::Hardware(err.to_string()))?;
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
            LogiHubError::DeviceNotFound("Logitech G733 HID++ interface not found".into())
        })?;

        let dev = api
            .open_path(&path)
            .map_err(|err| LogiHubError::Hardware(format!("failed to open G733: {err}")))?;
        debug!("opened persistent G733 HID++ dongle interface");
        self.device = Some(dev);
        Ok(())
    }

    fn discover_all_features(&mut self) -> Result<(), LogiHubError> {
        let timeout = self.discover_feature(FEATURE_ID_BATTERY_ADC)?;
        let battery = if let Some(idx) = timeout {
            Some(BatteryFeature::Adc1f20(idx))
        } else if let Some(idx) = self.discover_feature(FEATURE_ID_UNIFIED_BATTERY)? {
            Some(BatteryFeature::Unified1004(idx))
        } else if let Some(idx) = self.discover_feature(FEATURE_ID_BATTERY_VOLTAGE)? {
            Some(BatteryFeature::Voltage1001(idx))
        } else {
            self.discover_feature(FEATURE_ID_BATTERY_LEVEL)?
                .map(BatteryFeature::Level1000)
        };

        self.features = G733Features {
            rgb: self.discover_feature(FEATURE_ID_RGB_EFFECTS)?,
            sidetone: self.discover_feature(FEATURE_ID_SIDETONE)?,
            timeout,
            battery,
        };
        debug!(?self.features, "discovered G733 HID++ 2.0 feature indices");
        Ok(())
    }

    fn ensure_connected(&mut self) -> Result<(), LogiHubError> {
        self.ensure_dongle_open()?;
        if self.features.battery.is_none()
            && self.features.rgb.is_none()
            && self.features.sidetone.is_none()
        {
            self.discover_all_features()?;
        }
        Ok(())
    }

    fn discover_feature(&mut self, feature_id: u16) -> Result<Option<u8>, LogiHubError> {
        let [hi, lo] = feature_id.to_be_bytes();
        match self.hidpp_request(FEATURE_ROOT, ROOT_GET_FEATURE_FN, &[hi, lo]) {
            Ok(resp) => {
                let idx = resp[4];
                Ok(if idx == 0 { None } else { Some(idx) })
            }
            // If headset is in standby, propagate DeviceNotFound without dropping the dongle handle;
            // real USB I/O errors already cleared the handle inside hidpp_request.
            Err(err @ (LogiHubError::DeviceNotFound(_) | LogiHubError::Hardware(_))) => Err(err),
            Err(_) => Ok(None),
        }
    }

    fn hidpp_request(
        &mut self,
        feature_idx: u8,
        fn_sw: u8,
        params: &[u8],
    ) -> Result<[u8; 20], LogiHubError> {
        let mut req = [0u8; 20];
        req[0] = HIDPP_LONG_REPORT_ID;
        req[1] = HIDPP_RECEIVER_INDEX;
        req[2] = feature_idx;
        req[3] = fn_sw;
        let copy_len = params.len().min(16);
        req[4..4 + copy_len].copy_from_slice(&params[..copy_len]);

        let Some(device) = self.device.as_ref() else {
            return Err(LogiHubError::DeviceNotFound(
                "Logitech G733 not connected".into(),
            ));
        };

        if let Err(err) = device.write(&req) {
            self.drop_handle_on_io_error();
            return Err(LogiHubError::Hardware(format!("HID++ write failed: {err}")));
        }

        for _ in 0..MAX_READ_ATTEMPTS {
            let mut buf = [0u8; 20];
            let read = match device.read_timeout(&mut buf, READ_TIMEOUT_MS) {
                Ok(n) => n,
                Err(err) => {
                    self.drop_handle_on_io_error();
                    return Err(LogiHubError::Hardware(format!("HID++ read failed: {err}")));
                }
            };
            if read == 0 {
                continue;
            }
            if read >= 6 && (buf[0] == HIDPP_LONG_REPORT_ID || buf[0] == HIDPP_SHORT_REPORT_ID) {
                if buf[2] == feature_idx && (buf[3] == fn_sw || (buf[3] & 0x0f) == (fn_sw & 0x0f)) {
                    return Ok(buf);
                }
                if buf[2] == HIDPP_ERROR_FEATURE && buf[3] == feature_idx {
                    let code = buf[5];
                    if code == 0x05 {
                        // Error 0x05 means wireless link/index stale while headset is asleep/waking;
                        // keep the dongle handle open instead of tearing down /dev/hidraw in a loop.
                        self.note_standby();
                        return Err(LogiHubError::DeviceNotFound(format!(
                            "G733 HID++ error code 0x{code:02x} for feature 0x{feature_idx:02x}"
                        )));
                    }
                    return Err(LogiHubError::Hardware(format!(
                        "G733 HID++ error code 0x{code:02x} for feature 0x{feature_idx:02x}"
                    )));
                }
                if let Some(ev) = parse_g733_async_frame(&buf[..read], &self.features) {
                    self.pending_events.push_back(ev);
                }
            }
        }

        // Timed out waiting for headset reply — headset is off or in standby; keep dongle handle open.
        self.note_standby();
        Err(LogiHubError::DeviceNotFound(
            "Logitech G733 headset offline or in standby".into(),
        ))
    }

    /// Drains any pending spontaneous HID++ reports from the open dongle `/dev/hidraw` handle
    /// without blocking or tearing down the handle on standby.
    pub fn drain_async_events(&mut self) -> Vec<G733AsyncEvent> {
        let mut out = Vec::new();
        while let Some(ev) = self.pending_events.pop_front() {
            out.push(ev);
        }

        if self.device.is_none() && self.ensure_dongle_open().is_err() {
            return out;
        }

        for _ in 0..16 {
            let Some(device) = self.device.as_ref() else {
                break;
            };
            let mut buf = [0u8; 20];
            match device.read_timeout(&mut buf, 0) {
                Ok(0) => break,
                Ok(n) => {
                    if let Some(ev) = parse_g733_async_frame(&buf[..n], &self.features) {
                        if matches!(
                            ev,
                            G733AsyncEvent::LinkChanged { connected: true }
                                | G733AsyncEvent::Battery(_)
                        ) {
                            self.note_online();
                        } else if matches!(ev, G733AsyncEvent::LinkChanged { connected: false }) {
                            self.note_standby();
                        }
                        out.push(ev);
                    }
                }
                Err(_) => {
                    self.drop_handle_on_io_error();
                    break;
                }
            }
        }
        out
    }

    /// Returns `true` if a persistent HID++ device handle is currently open.
    pub fn is_connected(&self) -> bool {
        self.device.is_some()
    }

    fn drop_handle_on_io_error(&mut self) {
        debug!("dropping G733 HID++ handle after USB/I/O disconnect");
        self.device = None;
        self.features = G733Features::default();
        self.pending_events.clear();
        self.standby = false;
    }

    /// Closes the current HID++ handle and clears cached feature indices.
    pub fn reset_connection(&mut self) {
        debug!("closing G733 HID++ handle");
        self.device = None;
        self.features = G733Features::default();
        self.pending_events.clear();
        self.standby = false;
    }
}

impl crate::hid_actor::G733ActorTransport for HidapiG733Backend {
    fn get_sidetone(&mut self) -> Result<u8, LogiHubError> {
        HidapiG733Backend::get_sidetone(self)
    }

    fn set_sidetone(&mut self, level: u8) -> Result<(), LogiHubError> {
        HidapiG733Backend::set_sidetone(self, level)
    }

    fn get_inactive_timeout(&mut self) -> Result<u8, LogiHubError> {
        HidapiG733Backend::get_inactive_timeout(self)
    }

    fn set_inactive_timeout(&mut self, minutes: u8) -> Result<(), LogiHubError> {
        HidapiG733Backend::set_inactive_timeout(self, minutes)
    }

    fn set_rgb(
        &mut self,
        config: &RgbConfig,
        battery: Option<&BatteryState>,
    ) -> Result<(), LogiHubError> {
        HidapiG733Backend::set_rgb(self, config, battery)
    }

    fn poll_wired_battery(&mut self) -> Option<G733RawBattery> {
        poll_wired_g733_battery()
    }

    fn drain_async_events(&mut self) -> Vec<G733AsyncEvent> {
        HidapiG733Backend::drain_async_events(self)
    }

    fn invalidate(&mut self) {
        if self.device.is_some() {
            self.reset_connection();
        } else {
            self.features = G733Features::default();
        }
    }

    fn is_connected(&self) -> bool {
        HidapiG733Backend::is_connected(self)
    }
}

impl G733Backend for HidapiG733Backend {
    fn poll_battery(&mut self) -> Result<G733RawBattery, LogiHubError> {
        self.ensure_connected()?;
        let feature = self.features.battery.ok_or_else(|| {
            LogiHubError::Unsupported("G733 battery feature not discovered".into())
        })?;
        // Single fast probe; on 0x05/timeout the daemon poll loop handles standby cleanly.
        let res = match feature {
            BatteryFeature::Adc1f20(idx) => {
                let buf = self.hidpp_request(idx, BATTERY_GET_VOLTAGE_FN, &[])?;
                parse_battery_1f20(&buf).ok_or_else(|| {
                    LogiHubError::Hardware("invalid G733 0x1f20 battery frame".into())
                })
            }
            BatteryFeature::Unified1004(idx) => {
                let buf = self.hidpp_request(idx, BATTERY_1004_GET_STATUS_FN, &[])?;
                parse_battery_1004(&buf).ok_or_else(|| {
                    LogiHubError::Hardware("invalid G733 0x1004 battery frame".into())
                })
            }
            BatteryFeature::Voltage1001(idx) => {
                let buf = self.hidpp_request(idx, BATTERY_1001_GET_VOLTAGE_FN, &[])?;
                parse_battery_1001(&buf).ok_or_else(|| {
                    LogiHubError::Hardware("invalid G733 0x1001 battery frame".into())
                })
            }
            BatteryFeature::Level1000(idx) => {
                let buf = self.hidpp_request(idx, BATTERY_1000_GET_LEVEL_FN, &[])?;
                parse_battery_1000(&buf).ok_or_else(|| {
                    LogiHubError::Hardware("invalid G733 0x1000 battery frame".into())
                })
            }
        };
        if res.is_ok() {
            self.note_online();
        }
        res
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
        if fs::read_to_string(path.join("online"))
            .ok()
            .is_some_and(|s| s.trim() == "0")
        {
            continue;
        }
        if fs::read_to_string(path.join("present"))
            .ok()
            .is_some_and(|s| s.trim() == "0")
        {
            continue;
        }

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

        let is_0ab6 = canonical.contains("0ab6") || uevent.contains("0ab6");
        let is_g733 =
            (canonical.contains("046d") || uevent.contains("046d") || model.contains("g733"))
                && (is_0ab6
                    || canonical.contains("0ab5")
                    || uevent.contains("0ab5")
                    || model.contains("g733"));
        if !is_g733 {
            continue;
        }

        let status_str = fs::read_to_string(path.join("status"))
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let capacity_level = fs::read_to_string(path.join("capacity_level"))
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        if !is_0ab6 && status_str != "charging" && status_str != "full" {
            continue;
        }

        let Some((voltage_mv, reported_pct)) = fs::read_to_string(path.join("voltage_now"))
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .map(|uv| (uv / 1000) as u16)
            .filter(|&mv| (2800..=4500).contains(&mv))
            .map(|mv| (mv, None))
            .or_else(|| {
                fs::read_to_string(path.join("capacity"))
                    .ok()
                    .and_then(|s| s.trim().parse::<u8>().ok())
                    .filter(|&pct| pct <= 100)
                    .map(|pct| (percentage_to_voltage(pct), Some(pct)))
            })
        else {
            continue;
        };

        let charging = if status_str == "full"
            || capacity_level == "full"
            || reported_pct == Some(100)
            || (reported_pct.is_none() && voltage_mv >= 4195)
        {
            ChargingState::Full
        } else {
            ChargingState::Charging
        };

        return Some(G733RawBattery {
            voltage_mv,
            charging,
            reported_pct,
        });
    }
    None
}

enum WiredProbe {
    Reply([u8; 20]),
    HidppError,
    NoResponse,
}

fn poll_g733_wired_hidpp() -> Option<G733RawBattery> {
    let api = HidApi::new().ok()?;
    let mut preferred_paths = Vec::new();
    let mut vendor_paths = Vec::new();
    let mut other_paths = Vec::new();
    for info in api.device_list() {
        if info.vendor_id() == LOGITECH_VID && info.product_id() == G733_WIRED_PID {
            if info.usage_page() == HIDPP_USAGE_PAGE {
                preferred_paths.push(info.path().to_owned());
            } else if info.usage_page() >= 0xff00 {
                vendor_paths.push(info.path().to_owned());
            } else {
                other_paths.push(info.path().to_owned());
            }
        }
    }

    type WiredFeatureProbe = (u16, u8, fn(&[u8]) -> Option<G733RawBattery>);
    let features: [WiredFeatureProbe; 4] = [
        (
            FEATURE_ID_BATTERY_ADC,
            BATTERY_GET_VOLTAGE_FN,
            parse_battery_1f20,
        ),
        (
            FEATURE_ID_UNIFIED_BATTERY,
            BATTERY_1004_GET_STATUS_FN,
            parse_battery_1004,
        ),
        (
            FEATURE_ID_BATTERY_VOLTAGE,
            BATTERY_1001_GET_VOLTAGE_FN,
            parse_battery_1001,
        ),
        (
            FEATURE_ID_BATTERY_LEVEL,
            BATTERY_1000_GET_LEVEL_FN,
            parse_battery_1000,
        ),
    ];

    for path in preferred_paths
        .into_iter()
        .chain(vendor_paths)
        .chain(other_paths)
    {
        let Ok(dev) = api.open_path(&path) else {
            continue;
        };
        for dev_idx in [HIDPP_RECEIVER_INDEX, 0x01, 0x00] {
            for (i, (feature_id, get_fn, parser)) in features.iter().enumerate() {
                match wired_discover_feature(&dev, dev_idx, *feature_id) {
                    WiredProbe::Reply(resp) => {
                        let idx = resp[4];
                        if idx == 0 {
                            continue;
                        }
                        if let WiredProbe::Reply(buf) =
                            wired_hidpp_request(&dev, dev_idx, idx, *get_fn, &[])
                            && let Some(mut raw) = parser(&buf)
                        {
                            if matches!(
                                raw.charging,
                                ChargingState::Discharging | ChargingState::Unknown
                            ) {
                                raw.charging = if raw.reported_pct == Some(100)
                                    || (raw.reported_pct.is_none() && raw.voltage_mv >= 4195)
                                {
                                    ChargingState::Full
                                } else {
                                    ChargingState::Charging
                                };
                            }
                            return Some(raw);
                        }
                    }
                    WiredProbe::HidppError => continue,
                    WiredProbe::NoResponse => {
                        if i == 0 {
                            break;
                        }
                    }
                }
            }
        }
    }
    None
}

fn wired_discover_feature(device: &HidDevice, dev_idx: u8, feature_id: u16) -> WiredProbe {
    let [hi, lo] = feature_id.to_be_bytes();
    wired_hidpp_request(
        device,
        dev_idx,
        FEATURE_ROOT,
        ROOT_GET_FEATURE_FN,
        &[hi, lo],
    )
}

fn wired_hidpp_request(
    device: &HidDevice,
    dev_idx: u8,
    feature_idx: u8,
    fn_sw: u8,
    params: &[u8],
) -> WiredProbe {
    let mut long_req = [0u8; 20];
    long_req[0] = HIDPP_LONG_REPORT_ID;
    long_req[1] = dev_idx;
    long_req[2] = feature_idx;
    long_req[3] = fn_sw;
    let long_len = params.len().min(16);
    long_req[4..4 + long_len].copy_from_slice(&params[..long_len]);

    if device.write(&long_req).is_err() {
        let mut short_req = [0u8; 7];
        short_req[0] = HIDPP_SHORT_REPORT_ID;
        short_req[1] = dev_idx;
        short_req[2] = feature_idx;
        short_req[3] = fn_sw;
        let short_len = params.len().min(3);
        short_req[4..4 + short_len].copy_from_slice(&params[..short_len]);
        if device.write(&short_req).is_err() {
            return WiredProbe::NoResponse;
        }
    }

    for _ in 0..MAX_READ_ATTEMPTS {
        let mut buf = [0u8; 20];
        let Ok(read) = device.read_timeout(&mut buf, 150) else {
            return WiredProbe::NoResponse;
        };
        if read == 0 {
            continue;
        }
        if read >= 6 && (buf[0] == HIDPP_LONG_REPORT_ID || buf[0] == HIDPP_SHORT_REPORT_ID) {
            if buf[2] == feature_idx && (buf[3] == fn_sw || (buf[3] & 0x0f) == (fn_sw & 0x0f)) {
                return WiredProbe::Reply(buf);
            }
            if buf[2] == HIDPP_ERROR_FEATURE && buf[3] == feature_idx {
                return WiredProbe::HidppError;
            }
        }
    }
    WiredProbe::NoResponse
}

fn is_hidpp_error_05(err: &LogiHubError) -> bool {
    matches!(err, LogiHubError::Hardware(msg) | LogiHubError::DeviceNotFound(msg) if msg.contains("error code 0x05"))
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

    #[test]
    fn parse_battery_1f20_decodes_voltage_and_states() {
        assert!(parse_battery_1f20(&[0u8; 6]).is_none());
        assert!(parse_battery_1f20(&[0x11, 0xff, 0x05, 0x0a, 0x00, 0x00, 0x01]).is_none());
        assert!(parse_battery_1f20(&[0x11, 0xff, 0x05, 0x0a, 0x13, 0x88, 0x01]).is_none());

        let mv_3920 = 3920u16.to_be_bytes();
        let dis =
            parse_battery_1f20(&[0x11, 0xff, 0x05, 0x0a, mv_3920[0], mv_3920[1], 0x01]).unwrap();
        assert_eq!(dis.voltage_mv, 3920);
        assert_eq!(dis.charging, ChargingState::Discharging);
        assert_eq!(dis.reported_pct, None);

        let chg =
            parse_battery_1f20(&[0x11, 0xff, 0x05, 0x0a, mv_3920[0], mv_3920[1], 0x02]).unwrap();
        assert_eq!(chg.charging, ChargingState::Charging);
        assert_eq!(chg.reported_pct, None);

        let full =
            parse_battery_1f20(&[0x11, 0xff, 0x05, 0x0a, mv_3920[0], mv_3920[1], 0x04]).unwrap();
        assert_eq!(full.charging, ChargingState::Full);
        assert_eq!(full.reported_pct, None);

        let unk =
            parse_battery_1f20(&[0x11, 0xff, 0x05, 0x0a, mv_3920[0], mv_3920[1], 0x09]).unwrap();
        assert_eq!(unk.charging, ChargingState::Unknown);
    }

    #[test]
    fn parse_battery_1001_decodes_voltage_and_flags() {
        assert!(parse_battery_1001(&[0u8; 6]).is_none());
        assert!(parse_battery_1001(&[0x11, 0xff, 0x03, 0x0a, 0x05, 0x00, 0x00]).is_none());

        let mv_3850 = 3850u16.to_be_bytes();
        let dis =
            parse_battery_1001(&[0x11, 0xff, 0x03, 0x0a, mv_3850[0], mv_3850[1], 0x00]).unwrap();
        assert_eq!(dis.voltage_mv, 3850);
        assert_eq!(dis.charging, ChargingState::Discharging);
        assert_eq!(dis.reported_pct, None);

        let chg =
            parse_battery_1001(&[0x11, 0xff, 0x03, 0x0a, mv_3850[0], mv_3850[1], 0x81]).unwrap();
        assert_eq!(chg.charging, ChargingState::Charging);
        assert_eq!(chg.reported_pct, None);

        let full_flag =
            parse_battery_1001(&[0x11, 0xff, 0x03, 0x0a, mv_3850[0], mv_3850[1], 0x83]).unwrap();
        assert_eq!(full_flag.charging, ChargingState::Full);

        let mv_4200 = 4200u16.to_be_bytes();
        let full_mv =
            parse_battery_1001(&[0x11, 0xff, 0x03, 0x0a, mv_4200[0], mv_4200[1], 0x80]).unwrap();
        assert_eq!(full_mv.charging, ChargingState::Full);
    }

    #[test]
    fn parse_battery_1004_decodes_percentage_and_rejects_invalid() {
        assert!(parse_battery_1004(&[0u8; 6]).is_none());
        assert!(parse_battery_1004(&[0x11, 0xff, 0x04, 0x1a, 101, 0x01, 0x00]).is_none());
        // Reject all-zero frame
        assert!(parse_battery_1004(&[0x11, 0xff, 0x04, 0x1a, 0, 0x00, 0x00]).is_none());
        // 0% while charging (status=1) is valid
        let zero_chg = parse_battery_1004(&[0x11, 0xff, 0x04, 0x1a, 0, 0x00, 0x01]).unwrap();
        assert_eq!(zero_chg.reported_pct, Some(0));
        assert_eq!(zero_chg.charging, ChargingState::Charging);

        let mid = parse_battery_1004(&[0x11, 0xff, 0x04, 0x1a, 50, 0x02, 0x00]).unwrap();
        assert_eq!(mid.reported_pct, Some(50));
        assert_eq!(mid.voltage_mv, percentage_to_voltage(50));
        assert_eq!(mid.charging, ChargingState::Discharging);

        let full = parse_battery_1004(&[0x11, 0xff, 0x04, 0x1a, 100, 0x08, 0x03]).unwrap();
        assert_eq!(full.reported_pct, Some(100));
        assert_eq!(full.charging, ChargingState::Full);
    }

    #[test]
    fn parse_battery_1000_decodes_percentage_and_rejects_invalid() {
        assert!(parse_battery_1000(&[0u8; 6]).is_none());
        assert!(parse_battery_1000(&[0x10, 0x01, 0x04, 0x0a, 105, 0x00, 0x00]).is_none());
        assert!(parse_battery_1000(&[0x10, 0x01, 0x04, 0x0a, 0, 0x00, 0x00]).is_none());

        let zero_chg = parse_battery_1000(&[0x10, 0x01, 0x04, 0x0a, 0, 0x00, 0x02]).unwrap();
        assert_eq!(zero_chg.reported_pct, Some(0));
        assert_eq!(zero_chg.charging, ChargingState::Charging);

        let dis = parse_battery_1000(&[0x10, 0x01, 0x04, 0x0a, 75, 0x00, 0x00]).unwrap();
        assert_eq!(dis.reported_pct, Some(75));
        assert_eq!(dis.voltage_mv, percentage_to_voltage(75));
        assert_eq!(dis.charging, ChargingState::Discharging);

        let full = parse_battery_1000(&[0x10, 0x01, 0x04, 0x0a, 100, 0x00, 0x03]).unwrap();
        assert_eq!(full.reported_pct, Some(100));
        assert_eq!(full.charging, ChargingState::Full);
    }

    #[test]
    fn parse_g733_async_frame_decodes_link_events_and_unsolicited_battery() {
        let feats = G733Features {
            rgb: Some(0x06),
            sidetone: Some(0x07),
            timeout: Some(0x05),
            battery: Some(BatteryFeature::Adc1f20(0x05)),
        };

        // HID++ 1.0 link connected (0x41, bit 6 clear) and link standby/off (0x41, bit 6 set)
        assert_eq!(
            parse_g733_async_frame(&[0x10, 0xff, 0x41, 0x04, 0x00, 0x00, 0x00], &feats),
            Some(G733AsyncEvent::LinkChanged { connected: true })
        );
        assert_eq!(
            parse_g733_async_frame(&[0x10, 0xff, 0x41, 0x04, 0x40, 0x00, 0x00], &feats),
            Some(G733AsyncEvent::LinkChanged { connected: false })
        );

        // Unsolicited 0x1f20 broadcast (sw_id == 0x00 -> buf[3] == 0x00)
        let mv = 3980u16.to_be_bytes();
        assert_eq!(
            parse_g733_async_frame(&[0x11, 0xff, 0x05, 0x00, mv[0], mv[1], 0x02], &feats),
            Some(G733AsyncEvent::Battery(G733RawBattery {
                voltage_mv: 3980,
                charging: ChargingState::Charging,
                reported_pct: None,
            }))
        );

        // Non-zero sw_id (0x0a) is a synchronous reply, NOT an async broadcast
        assert_eq!(
            parse_g733_async_frame(&[0x11, 0xff, 0x05, 0x0a, mv[0], mv[1], 0x02], &feats),
            None
        );

        // Unified 0x1004 unsolicited broadcast
        let feats_1004 = G733Features {
            battery: Some(BatteryFeature::Unified1004(0x04)),
            ..Default::default()
        };
        assert_eq!(
            parse_g733_async_frame(&[0x11, 0xff, 0x04, 0x00, 68, 0x02, 0x01], &feats_1004),
            Some(G733AsyncEvent::Battery(G733RawBattery {
                voltage_mv: percentage_to_voltage(68),
                charging: ChargingState::Charging,
                reported_pct: Some(68),
            }))
        );
    }
}
