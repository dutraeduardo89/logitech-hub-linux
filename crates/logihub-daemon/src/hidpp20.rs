//! Pure, mockable Logitech HID++ 2.0 protocol layer and mouse feature codecs.
//!
//! Supports short (`0x10`, 7-byte) and long (`0x11`, 20-byte) frames, explicit
//! HID++ `0xFF` / `0x8F` error frame decoding, `IRoot` (`0x0000`) dynamic feature
//! discovery with caching and `0x05` invalidation retry, plus mouse features:
//! - `AdjustableDpi` (`0x2201`)
//! - `ReportRate` (`0x8060`)
//! - `ColorLedEffects` (`0x8070`) & `RgbEffects` (`0x8071`)
//! - `OnboardProfiles` (`0x8100`)

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use hidapi::{HidApi, HidDevice};
use logihub_core::error::LogiHubError;
use logihub_core::models::{ButtonMapping, RgbConfig, RgbEffect, validate_button_action};
use tracing::{debug, trace, warn};

use crate::hid_actor::{G403AsyncEvent, HidActorHandle, HidppRawTransport, HidppTarget};
use crate::rgb::{normalize_rgb_config, parse_hex_color, scale_rgb_brightness, speed_to_period_ms};

/// Logitech USB vendor ID.
pub const LOGITECH_VID: u16 = 0x046d;

/// Logitech G403 HERO USB product ID.
pub const G403_PID: u16 = 0xc08f;

/// Default HID++ 2.0 target descriptor for a directly attached G403 HERO mouse.
pub const G403_HIDPP_TARGET: HidppTarget = HidppTarget {
    vendor_id: LOGITECH_VID,
    product_id: G403_PID,
    usage_page: Some(0xff00),
    device_index: 0xff,
};

/// HID++ 2.0 short report ID (7 bytes total).
pub const HIDPP_SHORT_REPORT_ID: u8 = 0x10;
/// HID++ 2.0 long report ID (20 bytes total).
pub const HIDPP_LONG_REPORT_ID: u8 = 0x11;
/// Length in bytes of a short HID++ frame.
pub const HIDPP_SHORT_LEN: usize = 7;
/// Length in bytes of a long HID++ frame.
pub const HIDPP_LONG_LEN: usize = 20;

/// Dedicated software ID (`0x01..=0x0F`) placed in the low nibble of `fn_sw`.
pub const DEFAULT_SOFTWARE_ID: u8 = 0x0A;

/// HID++ 2.0 error frame marker at byte 2.
pub const HIDPP_ERROR_V2: u8 = 0xFF;
/// HID++ 1.0 error frame marker at byte 2.
pub const HIDPP_ERROR_V1: u8 = 0x8F;

/// HID++ 2.0 `IRoot` feature ID (always mounted at index `0x00`).
pub const FEATURE_ROOT: u16 = 0x0000;
const FEATURE_ROOT_INDEX: u8 = FEATURE_ROOT as u8;
/// HID++ 2.0 `AdjustableDpi` feature ID.
pub const FEATURE_ADJUSTABLE_DPI: u16 = 0x2201;
/// HID++ 2.0 `ReportRate` feature ID.
pub const FEATURE_REPORT_RATE: u16 = 0x8060;
/// HID++ 2.0 `ColorLedEffects` feature ID.
pub const FEATURE_COLOR_LED_EFFECTS: u16 = 0x8070;
/// HID++ 2.0 `RgbEffects` feature ID.
pub const FEATURE_RGB_EFFECTS: u16 = 0x8071;
/// HID++ 2.0 `OnboardProfiles` feature ID.
pub const FEATURE_ONBOARD_PROFILES: u16 = 0x8100;

const READ_TIMEOUT_MS: i32 = 250;
const MAX_READ_ATTEMPTS: usize = 6;

/// Combines a 4-bit function ID and 4-bit software ID into byte 3 (`fn_sw`).
#[inline]
pub const fn make_fn_sw(function_id: u8, software_id: u8) -> u8 {
    ((function_id & 0x0F) << 4) | (software_id & 0x0F)
}

/// Encoded HID++ 2.0 short (`0x10`) or long (`0x11`) request frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HidppFrame {
    /// 7-byte short HID++ frame (`0x10`, up to 3 parameter bytes).
    Short([u8; HIDPP_SHORT_LEN]),
    /// 20-byte long HID++ frame (`0x11`, up to 16 parameter bytes).
    Long([u8; HIDPP_LONG_LEN]),
}

impl HidppFrame {
    /// Returns the raw byte slice of the encoded HID++ frame.
    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Short(arr) => arr,
            Self::Long(arr) => arr,
        }
    }

    /// Promotes any short frame into an equivalent 20-byte long (`0x11`) frame.
    pub fn to_long(self) -> [u8; HIDPP_LONG_LEN] {
        match self {
            Self::Short(short) => {
                let mut long = [0u8; HIDPP_LONG_LEN];
                long[0] = HIDPP_LONG_REPORT_ID;
                long[1..HIDPP_SHORT_LEN].copy_from_slice(&short[1..HIDPP_SHORT_LEN]);
                long
            }
            Self::Long(long) => long,
        }
    }
}

/// Encodes a HID++ 2.0 request frame, selecting short (`0x10`) for `<= 3` parameter bytes
/// and long (`0x11`) for `4..=16` parameter bytes.
pub fn encode_frame(
    device_index: u8,
    feature_idx: u8,
    fn_sw: u8,
    params: &[u8],
) -> Result<HidppFrame, LogiHubError> {
    if params.len() <= 3 {
        let mut frame = [0u8; HIDPP_SHORT_LEN];
        frame[0] = HIDPP_SHORT_REPORT_ID;
        frame[1] = device_index;
        frame[2] = feature_idx;
        frame[3] = fn_sw;
        frame[4..4 + params.len()].copy_from_slice(params);
        Ok(HidppFrame::Short(frame))
    } else if params.len() <= 16 {
        let mut frame = [0u8; HIDPP_LONG_LEN];
        frame[0] = HIDPP_LONG_REPORT_ID;
        frame[1] = device_index;
        frame[2] = feature_idx;
        frame[3] = fn_sw;
        frame[4..4 + params.len()].copy_from_slice(params);
        Ok(HidppFrame::Long(frame))
    } else {
        Err(LogiHubError::Config(format!(
            "HID++ parameter payload too large ({} bytes, max 16)",
            params.len()
        )))
    }
}

/// Encodes a HID++ 2.0 long (`0x11`, 20-byte) request frame explicitly.
#[allow(dead_code)]
pub fn encode_long_frame(
    device_index: u8,
    feature_idx: u8,
    fn_sw: u8,
    params: &[u8],
) -> Result<[u8; HIDPP_LONG_LEN], LogiHubError> {
    if params.len() > 16 {
        return Err(LogiHubError::Config(format!(
            "HID++ parameter payload too large ({} bytes, max 16)",
            params.len()
        )));
    }
    let mut frame = [0u8; HIDPP_LONG_LEN];
    frame[0] = HIDPP_LONG_REPORT_ID;
    frame[1] = device_index;
    frame[2] = feature_idx;
    frame[3] = fn_sw;
    frame[4..4 + params.len()].copy_from_slice(params);
    Ok(frame)
}

/// Decoded HID++ 1.0 (`0x8F`) or HID++ 2.0 (`0xFF`) error payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HidppProtocolError {
    /// Feature index (or HID++ 1.0 sub-ID) echoed by the device.
    pub feature_idx: u8,
    /// Function/software ID byte echoed by the device.
    pub fn_sw: u8,
    /// Protocol error code (`buf[5]`).
    pub error_code: u8,
    /// `true` when reported as HID++ 1.0 `0x8F`, `false` for HID++ 2.0 `0xFF`.
    pub is_v1: bool,
}

impl HidppProtocolError {
    /// Human-readable description of standard HID++ 2.0 error codes.
    pub fn reason(&self) -> &'static str {
        match self.error_code {
            0x01 => "unknown error",
            0x02 => "invalid argument",
            0x03 => "out of range",
            0x04 => "hardware error",
            0x05 => "logitech internal / invalid feature index",
            0x06 => "invalid function ID",
            0x07 => "busy",
            0x08 => "unsupported",
            _ => "protocol error",
        }
    }
}

impl std::fmt::Display for HidppProtocolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "HID++{} error 0x{:02x} ({}) for feature 0x{:02x} fn_sw 0x{:02x}",
            if self.is_v1 {
                " 1.0 (0x8f)"
            } else {
                " 2.0 (0xff)"
            },
            self.error_code,
            self.reason(),
            self.feature_idx,
            self.fn_sw
        )
    }
}

impl std::error::Error for HidppProtocolError {}

/// Returns `true` when `err` represents a HID++ invalid-feature-index (`0x05`) error.
pub fn is_hidpp_invalid_feature_error(err: &LogiHubError) -> bool {
    matches!(err, LogiHubError::Hardware(msg) if msg.contains("error 0x05"))
}

/// Decodes and validates a raw HID++ response frame against the expected request metadata.
///
/// Returns:
/// - `Ok(Some([u8; 20]))` when the frame matches `device_index`, `feature_idx`, and `fn_sw`
///   (7-byte short responses are zero-padded into a 20-byte frame).
/// - `Ok(None)` when the packet is an unrelated notification or belongs to another device/function.
/// - `Err(LogiHubError::Hardware(_))` when a matching HID++ error frame (`0xFF` or `0x8F`) arrives.
pub fn decode_response_frame(
    raw: &[u8],
    expected_dev_idx: u8,
    expected_feat_idx: u8,
    expected_fn_sw: u8,
) -> Result<Option<[u8; HIDPP_LONG_LEN]>, LogiHubError> {
    if raw.is_empty() {
        return Ok(None);
    }

    let expected_len = match raw[0] {
        HIDPP_SHORT_REPORT_ID => HIDPP_SHORT_LEN,
        HIDPP_LONG_REPORT_ID => HIDPP_LONG_LEN,
        _ => return Ok(None),
    };
    if raw.len() < expected_len {
        return Err(LogiHubError::Hardware(format!(
            "truncated HID++ frame: got {} bytes, expected at least {}",
            raw.len(),
            expected_len
        )));
    }

    if raw[1] != expected_dev_idx {
        return Ok(None);
    }

    if raw[2] == HIDPP_ERROR_V2 || raw[2] == HIDPP_ERROR_V1 {
        let is_v1 = raw[2] == HIDPP_ERROR_V1;
        let echoed_feat = raw[3];
        let echoed_fn_sw = raw[4];
        if echoed_feat != expected_feat_idx {
            return Ok(None);
        }
        if echoed_fn_sw != 0 && (echoed_fn_sw & 0x0F) != (expected_fn_sw & 0x0F) {
            return Ok(None);
        }
        let err = HidppProtocolError {
            feature_idx: echoed_feat,
            fn_sw: echoed_fn_sw,
            error_code: raw[5],
            is_v1,
        };
        if err.error_code == 0x08 {
            return Err(LogiHubError::Unsupported(err.to_string()));
        }
        return Err(LogiHubError::Hardware(err.to_string()));
    }

    if raw[2] != expected_feat_idx {
        return Ok(None);
    }
    if raw[3] != expected_fn_sw && (raw[3] & 0x0F) != (expected_fn_sw & 0x0F) {
        return Ok(None);
    }

    let mut frame = [0u8; HIDPP_LONG_LEN];
    frame[..expected_len].copy_from_slice(&raw[..expected_len]);
    Ok(Some(frame))
}

/// Parses a spontaneous G403 HERO HID++ 2.0 notification frame.
///
/// Physical DPI button presses emit `OnboardProfiles` (`0x8100`) `currentDPIIndexChanged`
/// (`fn = 1`, `sw_id = 0` -> `0x10`) carrying the new 0-based DPI stage index in byte 4.
pub fn parse_g403_async_frame(buf: &[u8], onboard_feat_idx: u8) -> Option<G403AsyncEvent> {
    if buf.len() >= 5
        && buf[0] == HIDPP_LONG_REPORT_ID
        && buf[2] == onboard_feat_idx
        && buf[3] == 0x10
        && buf[4] < 5
    {
        return Some(G403AsyncEvent::DpiStageChanged(buf[4]));
    }
    None
}

/// Persistent `/dev/hidraw` (`hidapi`) raw HID++ 2.0 transport owned by the actor thread.
pub struct HidapiRawTransport {
    devices: HashMap<HidppTarget, HidDevice>,
    onboard_feature_idx: HashMap<HidppTarget, u8>,
    pending_events: Vec<G403AsyncEvent>,
}

impl HidapiRawTransport {
    /// Creates an empty transport that opens `/dev/hidraw` handles lazily per target.
    pub fn new() -> Self {
        Self {
            devices: HashMap::new(),
            onboard_feature_idx: HashMap::new(),
            pending_events: Vec::new(),
        }
    }

    fn open_device(target: &HidppTarget) -> Result<HidDevice, LogiHubError> {
        let api = HidApi::new().map_err(|err| LogiHubError::Hardware(err.to_string()))?;
        let mut preferred = None;
        let mut vendor_page = None;
        let mut any_match = None;

        for info in api.device_list() {
            if info.vendor_id() == target.vendor_id && info.product_id() == target.product_id {
                if target.usage_page.is_some_and(|up| info.usage_page() == up) {
                    preferred = Some(info.path().to_owned());
                    break;
                }
                if info.usage_page() >= 0xff00 && vendor_page.is_none() {
                    vendor_page = Some(info.path().to_owned());
                }
                if any_match.is_none() {
                    any_match = Some(info.path().to_owned());
                }
            }
        }

        let path = preferred.or(vendor_page).or(any_match).ok_or_else(|| {
            LogiHubError::DeviceNotFound(format!(
                "HID++ device {:04x}:{:04x} not found on /dev/hidraw",
                target.vendor_id, target.product_id
            ))
        })?;

        let dev = api.open_path(&path).map_err(|err| {
            LogiHubError::Hardware(format!(
                "failed to open HID++ {:04x}:{:04x}: {err}",
                target.vendor_id, target.product_id
            ))
        })?;
        debug!(
            vid = format_args!("{:04x}", target.vendor_id),
            pid = format_args!("{:04x}", target.product_id),
            device_index = format_args!("0x{:02x}", target.device_index),
            "opened persistent HID++ /dev/hidraw handle"
        );
        Ok(dev)
    }

    fn get_or_open(&mut self, target: &HidppTarget) -> Result<&HidDevice, LogiHubError> {
        if !self.devices.contains_key(target) {
            let dev = Self::open_device(target)?;
            self.devices.insert(*target, dev);
        }
        self.devices.get(target).ok_or_else(|| {
            LogiHubError::DeviceNotFound("HID++ handle disappeared unexpectedly".into())
        })
    }
}

impl Default for HidapiRawTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl HidppRawTransport for HidapiRawTransport {
    fn exchange(
        &mut self,
        target: HidppTarget,
        feature_idx: u8,
        fn_sw: u8,
        params: &[u8],
    ) -> Result<[u8; HIDPP_LONG_LEN], LogiHubError> {
        let frame = encode_frame(target.device_index, feature_idx, fn_sw, params)?;
        let g403_onboard_idx = self
            .onboard_feature_idx
            .get(&target)
            .copied()
            .unwrap_or(0x0f);
        let mut buffered_events = Vec::new();
        let dev = self.get_or_open(&target)?;

        if let Err(short_err) = dev.write(frame.as_bytes()) {
            if matches!(frame, HidppFrame::Short(_)) {
                let long_frame = frame.to_long();
                if let Err(long_err) = dev.write(&long_frame) {
                    self.devices.remove(&target);
                    return Err(LogiHubError::Hardware(format!(
                        "HID++ write failed (short: {short_err}; long: {long_err})"
                    )));
                }
            } else {
                self.devices.remove(&target);
                return Err(LogiHubError::Hardware(format!(
                    "HID++ write failed: {short_err}"
                )));
            }
        }

        for attempt in 0..MAX_READ_ATTEMPTS {
            let mut buf = [0u8; HIDPP_LONG_LEN];
            let n = match dev.read_timeout(&mut buf, READ_TIMEOUT_MS) {
                Ok(n) => n,
                Err(err) => {
                    self.pending_events.extend(buffered_events);
                    self.devices.remove(&target);
                    return Err(LogiHubError::Hardware(format!("HID++ read failed: {err}")));
                }
            };
            if n == 0 {
                trace!(attempt = attempt + 1, "HID++ read timeout slice");
                continue;
            }
            match decode_response_frame(&buf[..n], target.device_index, feature_idx, fn_sw) {
                Ok(Some(resp)) => {
                    self.pending_events.extend(buffered_events);
                    if feature_idx == FEATURE_ROOT_INDEX
                        && (fn_sw >> 4) == 0
                        && params.len() >= 2
                        && u16::from_be_bytes([params[0], params[1]]) == FEATURE_ONBOARD_PROFILES
                        && resp[4] != 0
                    {
                        self.onboard_feature_idx.insert(target, resp[4]);
                    }
                    return Ok(resp);
                }
                Ok(None) => {
                    if target.vendor_id == 0x046d
                        && target.product_id == 0xc08f
                        && let Some(ev) = parse_g403_async_frame(&buf[..n], g403_onboard_idx)
                    {
                        buffered_events.push(ev);
                    }
                    continue;
                }
                Err(err) => {
                    self.pending_events.extend(buffered_events);
                    if is_hidpp_invalid_feature_error(&err) {
                        warn!("HID++ 0x05 error received; invalidating raw handle");
                        self.devices.remove(&target);
                        self.onboard_feature_idx.remove(&target);
                    }
                    return Err(err);
                }
            }
        }

        self.pending_events.extend(buffered_events);
        self.devices.remove(&target);
        self.onboard_feature_idx.remove(&target);
        Err(LogiHubError::Hardware(
            "timed out waiting for HID++ 2.0 response".into(),
        ))
    }

    fn drain_async_events(&mut self) -> Vec<G403AsyncEvent> {
        let mut events = std::mem::take(&mut self.pending_events);
        for (target, dev) in &self.devices {
            if target.vendor_id != 0x046d || target.product_id != 0xc08f {
                continue;
            }
            let idx = self
                .onboard_feature_idx
                .get(target)
                .copied()
                .unwrap_or(0x0f);
            for _ in 0..16 {
                let mut buf = [0u8; HIDPP_LONG_LEN];
                match dev.read_timeout(&mut buf, 0) {
                    Ok(n) if n > 0 => {
                        if let Some(ev) = parse_g403_async_frame(&buf[..n], idx) {
                            events.push(ev);
                        }
                    }
                    _ => break,
                }
            }
        }
        events
    }

    fn invalidate(&mut self, target: Option<HidppTarget>) {
        match target {
            Some(t) => {
                self.devices.remove(&t);
                self.onboard_feature_idx.remove(&t);
            }
            None => {
                self.devices.clear();
                self.onboard_feature_idx.clear();
            }
        }
    }
}

/// Boxed `Send` future alias for object-safe async HID++ transports.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Async HID++ 2.0 frame exchange abstraction (backed by [`HidActorHandle`] or mocks).
pub trait HidppAsyncTransport: Send + Sync {
    /// Sends one HID++ 2.0 request and awaits the matching 20-byte response frame.
    fn exchange<'a>(
        &'a self,
        target: HidppTarget,
        feature_idx: u8,
        fn_sw: u8,
        params: &'a [u8],
    ) -> BoxFuture<'a, Result<[u8; HIDPP_LONG_LEN], LogiHubError>>;
}

impl<T: HidppAsyncTransport + ?Sized> HidppAsyncTransport for &T {
    fn exchange<'a>(
        &'a self,
        target: HidppTarget,
        feature_idx: u8,
        fn_sw: u8,
        params: &'a [u8],
    ) -> BoxFuture<'a, Result<[u8; HIDPP_LONG_LEN], LogiHubError>> {
        (**self).exchange(target, feature_idx, fn_sw, params)
    }
}

impl<T: HidppAsyncTransport + ?Sized> HidppAsyncTransport for Arc<T> {
    fn exchange<'a>(
        &'a self,
        target: HidppTarget,
        feature_idx: u8,
        fn_sw: u8,
        params: &'a [u8],
    ) -> BoxFuture<'a, Result<[u8; HIDPP_LONG_LEN], LogiHubError>> {
        (**self).exchange(target, feature_idx, fn_sw, params)
    }
}

impl HidppAsyncTransport for HidActorHandle {
    fn exchange<'a>(
        &'a self,
        target: HidppTarget,
        feature_idx: u8,
        fn_sw: u8,
        params: &'a [u8],
    ) -> BoxFuture<'a, Result<[u8; HIDPP_LONG_LEN], LogiHubError>> {
        Box::pin(async move {
            self.exchange_hidpp(target, feature_idx, fn_sw, params)
                .await
        })
    }
}

/// Metadata returned by `IRoot::getFeature` (`0x0000` fn `0`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeatureDescriptor {
    /// Dynamic feature index assigned by the device firmware (`1..=254`).
    pub index: u8,
    /// Feature type flags (bit 7 obsolete, bit 6 hidden, bit 5 internal).
    pub feature_type: u8,
    /// Feature version reported by the device.
    pub version: u8,
}

/// Sensor DPI capability descriptor decoded from `AdjustableDpi` (`0x2201`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DpiCapabilities {
    /// Continuous DPI range with uniform step size (e.g. `100..=25600` step `50`).
    Range { min: u16, max: u16, step: u16 },
    /// Fixed list of discrete DPI steps supported by older sensors.
    Discrete(Vec<u16>),
}

impl DpiCapabilities {
    /// Returns `true` if `dpi` is valid according to the sensor's hardware capabilities.
    pub fn contains(&self, dpi: u16) -> bool {
        match self {
            Self::Range { min, max, step } => {
                let s = (*step).max(1);
                dpi >= *min && dpi <= *max && (dpi - *min).is_multiple_of(s)
            }
            Self::Discrete(list) => list.contains(&dpi),
        }
    }
}

/// Parses `AdjustableDpi::getSensorDpiList` (`0x2201` fn `1`) response frame.
pub fn parse_dpi_list(frame: &[u8; HIDPP_LONG_LEN]) -> Result<DpiCapabilities, LogiHubError> {
    let mut values = Vec::new();
    let mut step = None;

    for &[hi, lo] in frame[5..HIDPP_LONG_LEN].as_chunks::<2>().0 {
        let raw = u16::from_be_bytes([hi, lo]);
        if raw == 0 {
            break;
        }
        if (raw & 0xE000) == 0xE000 {
            let decoded_step = raw & 0x1FFF;
            step = Some(decoded_step.max(1));
        } else {
            values.push(raw);
        }
    }

    if let Some(step) = step
        && values.len() >= 2
    {
        let min = values[0];
        let max = *values.last().unwrap_or(&min);
        if min <= max {
            return Ok(DpiCapabilities::Range { min, max, step });
        }
    }

    if values.is_empty() {
        return Err(LogiHubError::Unsupported(
            "HID++ AdjustableDpi returned empty DPI capability list".into(),
        ));
    }

    Ok(DpiCapabilities::Discrete(values))
}

/// Parses `ReportRate::getReportRateList` (`0x8060` fn `0`) bitmask into Hz sorted ascending.
pub fn parse_report_rate_mask(mask: u8) -> Vec<u16> {
    let mut rates = Vec::new();
    for bit in 0..8u8 {
        if (mask & (1 << bit)) != 0 {
            let ms = u16::from(bit) + 1;
            if let Some(hz) = ms_to_rate_hz(ms as u8) {
                rates.push(hz);
            }
        }
    }
    rates.sort_unstable();
    rates.dedup();
    rates
}

/// Converts a polling interval in milliseconds (`1`, `2`, `4`, `8`) to Hz.
pub const fn ms_to_rate_hz(ms: u8) -> Option<u16> {
    match ms {
        1 => Some(1000),
        2 => Some(500),
        4 => Some(250),
        8 => Some(125),
        _ => None,
    }
}

/// Converts a polling rate in Hz (`1000`, `500`, `250`, `125`) to HID++ interval in ms.
pub fn rate_hz_to_ms(rate_hz: u16) -> Result<u8, LogiHubError> {
    match rate_hz {
        1000 => Ok(1),
        500 => Ok(2),
        250 => Ok(4),
        125 => Ok(8),
        _ => Err(LogiHubError::Unsupported(format!(
            "unsupported HID++ polling rate {rate_hz} Hz (expected 125, 250, 500, or 1000)"
        ))),
    }
}

/// Descriptor returned by `OnboardProfiles::getOnboardProfilesDesc` (`0x8100` fn `0`).
///
/// Field offsets match the Logitech HID++ 2.0 `hidpp20_onboard_profiles_info` layout
/// (`memory_model`, `profile_format`, `macro_format`, `profile_count`, `profile_count_oob`,
/// `button_count`, `sector_count`, `sector_size` BE, `mechanical_layout`, `various_info`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub struct OnboardProfilesDesc {
    /// Device memory model ID (`resp[4]`).
    pub memory_model_id: u8,
    /// Onboard profile binary format version/ID (`resp[5]`).
    pub profile_format_id: u8,
    /// Onboard macro format ID (`resp[6]`).
    pub macro_format_id: u8,
    /// Maximum number of onboard profile slots (`resp[7]`).
    pub profile_count: u8,
    /// Number of out-of-box ROM profile slots (`resp[8]`).
    pub profile_count_oob: u8,
    /// Number of physical mouse buttons (`resp[9]`).
    pub button_count: u8,
    /// Total number of onboard flash sectors (`resp[10]`).
    pub sector_count: u8,
    /// Size of each onboard memory sector in bytes (`resp[11..13]` BE).
    pub sector_size: u16,
    /// Mechanical layout flags (`resp[13]`).
    pub mechanical_layout: u8,
    /// Various onboard profile flags (`resp[14]`).
    pub various_info: u8,
}

/// Execution mode for `OnboardProfiles` (`0x8100`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
#[allow(dead_code)]
pub enum OnboardMode {
    /// Hardware autonomously runs the active onboard flash profile.
    Onboard = 0x01,
    /// Host software dynamically controls DPI/RGB/buttons.
    Host = 0x02,
}

/// Metadata for a single discovered onboard profile slot from `0x8100`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnboardProfileSlot {
    /// Zero-based slot index.
    pub index: u8,
    /// Sector identifier in onboard flash memory.
    pub sector_id: u16,
    /// Whether this slot is enabled in the profile directory.
    pub enabled: bool,
    /// Whether this slot is currently active on the mouse.
    pub active: bool,
}

/// Byte offset of the primary button binding table inside a `0x8100` profile sector.
pub const ONBOARD_BUTTON_TABLE_OFFSET: usize = 0x20;
/// Size in bytes of each encoded button binding entry in `0x8100` flash sectors.
pub const ONBOARD_BUTTON_ENTRY_SIZE: usize = 4;
/// Maximum physical button slots accepted by the onboard table parser/writer.
pub const MAX_ONBOARD_BUTTONS: u8 = 16;

/// HID++ 2.0 `0x8100` standard HID button binding category (`HIDPP20_BUTTON_HID_TYPE`).
pub const HIDPP20_BUTTON_HID_TYPE: u8 = 0x80;
/// HID++ 2.0 `0x8100` subtype for disabled/no-op button bindings (`HIDPP20_BUTTON_HID_TYPE_NOOP`).
pub const HIDPP20_BUTTON_HID_TYPE_NOOP: u8 = 0x00;
/// HID++ 2.0 `0x8100` subtype for mouse button bitmasks (`HIDPP20_BUTTON_HID_TYPE_MOUSE`).
pub const HIDPP20_BUTTON_HID_TYPE_MOUSE: u8 = 0x01;
/// HID++ 2.0 `0x8100` device-special action category (`HIDPP20_BUTTON_SPECIAL`).
pub const HIDPP20_BUTTON_SPECIAL: u8 = 0x90;
/// HID++ 2.0 `0x8100` special subtype for DPI up (`HIDPP20_BUTTON_SPECIAL_DPI_UP`).
pub const HIDPP20_BUTTON_SPECIAL_DPI_UP: u8 = 0x03;
/// HID++ 2.0 `0x8100` special subtype for DPI cycle down (`HIDPP20_BUTTON_SPECIAL_PREV_DPI`).
pub const HIDPP20_BUTTON_SPECIAL_PREV_DPI: u8 = 0x04;
/// HID++ 2.0 `0x8100` special subtype for DPI cycle up (`HIDPP20_BUTTON_SPECIAL_NEXT_DPI` on G403 HERO).
pub const HIDPP20_BUTTON_SPECIAL_NEXT_DPI: u8 = 0x05;
/// HID++ 2.0 `0x8100` alternate special subtype for DPI cycle down.
pub const HIDPP20_BUTTON_SPECIAL_CYCLE_DOWN: u8 = 0x06;
/// Legacy `0x8100` disabled button marker (`HIDPP20_BUTTON_DISABLED`).
pub const HIDPP20_BUTTON_DISABLED: u8 = 0xFF;

/// Computes CRC-16/CCITT-FALSE (`init = 0xFFFF`, `poly = 0x1021`, MSB-first, no final XOR).
///
/// Logitech `0x8100` profile sectors store this checksum big-endian in their final two bytes;
/// firmware rejects any sector commit whose trailer CRC does not match the preceding payload.
pub fn crc16_ccitt(data: &[u8]) -> u16 {
    let mut crc = 0xFFFFu16;
    for &byte in data {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            if (crc & 0x8000) != 0 {
                crc = (crc << 1) ^ 0x1021;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

/// Validates and encodes a canonical button action into its 4-byte `0x8100` onboard binding.
///
/// Mouse button masks (`button 1`..`button 5`) are encoded as a big-endian `u16` bitmask
/// `1 << (btn - 1)` at bytes `2..4` under `[0x80, 0x01, ..]`. Disabled bindings emit
/// `[0x80, 0x00, 0x00, 0x00]` rather than `[0x00, ..]` so firmware never misreads them as macros.
pub fn encode_onboard_button_binding(action: &str) -> Result<[u8; 4], LogiHubError> {
    let canonical = validate_button_action(action)?;
    match canonical.as_str() {
        "disabled" => Ok([
            HIDPP20_BUTTON_HID_TYPE,
            HIDPP20_BUTTON_HID_TYPE_NOOP,
            0x00,
            0x00,
        ]),
        "dpi_cycle_up" => Ok([
            HIDPP20_BUTTON_SPECIAL,
            HIDPP20_BUTTON_SPECIAL_NEXT_DPI,
            0x00,
            0x00,
        ]),
        "dpi_cycle_down" => Ok([
            HIDPP20_BUTTON_SPECIAL,
            HIDPP20_BUTTON_SPECIAL_PREV_DPI,
            0x00,
            0x00,
        ]),
        _ => {
            let num: u8 = canonical
                .strip_prefix("button ")
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| {
                    LogiHubError::Unsupported(format!("unsupported button action '{action}'"))
                })?;
            let mask = 1u16 << (num - 1);
            let [hi, lo] = mask.to_be_bytes();
            Ok([
                HIDPP20_BUTTON_HID_TYPE,
                HIDPP20_BUTTON_HID_TYPE_MOUSE,
                hi,
                lo,
            ])
        }
    }
}

/// Decodes a 4-byte `0x8100` onboard button binding into the canonical UI/IPC action string.
pub fn decode_onboard_button_binding(raw: [u8; 4]) -> String {
    match raw {
        [HIDPP20_BUTTON_DISABLED, _, _, _]
        | [HIDPP20_BUTTON_HID_TYPE, HIDPP20_BUTTON_HID_TYPE_NOOP, _, _] => "disabled".to_string(),
        [
            HIDPP20_BUTTON_HID_TYPE,
            HIDPP20_BUTTON_HID_TYPE_MOUSE,
            hi,
            lo,
        ] => {
            let mask = u16::from_be_bytes([hi, lo]);
            if mask != 0 && mask.is_power_of_two() {
                format!("button {}", mask.trailing_zeros() + 1)
            } else {
                "unknown".to_string()
            }
        }
        [
            HIDPP20_BUTTON_SPECIAL,
            HIDPP20_BUTTON_SPECIAL_NEXT_DPI | HIDPP20_BUTTON_SPECIAL_DPI_UP,
            _,
            _,
        ] => "dpi_cycle_up".to_string(),
        [
            HIDPP20_BUTTON_SPECIAL,
            HIDPP20_BUTTON_SPECIAL_PREV_DPI | HIDPP20_BUTTON_SPECIAL_CYCLE_DOWN,
            _,
            _,
        ] => "dpi_cycle_down".to_string(),
        [HIDPP20_BUTTON_SPECIAL, code, _, _] => format!("special:{code}"),
        [0x00, _, _, _] => "macro".to_string(),
        _ => "unknown".to_string(),
    }
}

/// Verifies sector CRC-16/CCITT, applies anti-no-op diffs on button entries, and updates the CRC.
///
/// Returns `Ok(true)` if at least one binding changed, `Ok(false)` if the flash sector already
/// matches `updates` (no-op), or `Err(LogiHubError::Unsupported(_))` when bounds or the existing
/// sector checksum fail (preventing blind writes to unfamiliar flash layouts).
pub fn patch_onboard_buttons_in_sector(
    sector: &mut [u8],
    button_count: u8,
    updates: &[(u8, [u8; 4])],
) -> Result<bool, LogiHubError> {
    if button_count == 0 || button_count > MAX_ONBOARD_BUTTONS {
        return Err(LogiHubError::Unsupported(format!(
            "unsupported onboard button count {button_count} (expected 1..={MAX_ONBOARD_BUTTONS})"
        )));
    }
    let min_len =
        ONBOARD_BUTTON_TABLE_OFFSET + usize::from(button_count) * ONBOARD_BUTTON_ENTRY_SIZE + 2;
    if sector.len() < min_len {
        return Err(LogiHubError::Unsupported(format!(
            "onboard profile sector too small ({} bytes, need at least {min_len})",
            sector.len()
        )));
    }

    let crc_offset = sector.len() - 2;
    let stored_crc = u16::from_be_bytes([sector[crc_offset], sector[crc_offset + 1]]);
    let computed_crc = crc16_ccitt(&sector[..crc_offset]);
    if stored_crc != computed_crc {
        return Err(LogiHubError::Unsupported(format!(
            "onboard sector CRC mismatch (stored 0x{stored_crc:04x}, computed 0x{computed_crc:04x})"
        )));
    }

    let mut changed = false;
    for &(index, binding) in updates {
        if index >= button_count {
            return Err(LogiHubError::Unsupported(format!(
                "button index {index} out of range (device exposes {button_count} buttons)"
            )));
        }
        let offset = ONBOARD_BUTTON_TABLE_OFFSET + usize::from(index) * ONBOARD_BUTTON_ENTRY_SIZE;
        if sector[offset..offset + ONBOARD_BUTTON_ENTRY_SIZE] != binding {
            sector[offset..offset + ONBOARD_BUTTON_ENTRY_SIZE].copy_from_slice(&binding);
            changed = true;
        }
    }

    if !changed {
        return Ok(false);
    }

    let new_crc = crc16_ccitt(&sector[..crc_offset]);
    let [hi, lo] = new_crc.to_be_bytes();
    sector[crc_offset] = hi;
    sector[crc_offset + 1] = lo;
    Ok(true)
}

/// Async HID++ 2.0 client with dynamic `IRoot` (`0x0000`) discovery and feature caching.
pub struct HidppClient<T: HidppAsyncTransport> {
    target: HidppTarget,
    transport: T,
    software_id: u8,
    feature_cache: HashMap<u16, Option<FeatureDescriptor>>,
    color_led_effects_cache: HashMap<u8, Vec<(u8, u16)>>,
}

impl<T: HidppAsyncTransport> HidppClient<T> {
    /// Creates a new HID++ 2.0 client bound to `target` over `transport`.
    pub fn new(transport: T, target: HidppTarget) -> Self {
        Self {
            target,
            transport,
            software_id: DEFAULT_SOFTWARE_ID,
            feature_cache: HashMap::new(),
            color_led_effects_cache: HashMap::new(),
        }
    }

    /// Clears all cached `IRoot` feature indices.
    pub fn invalidate_cache(&mut self) {
        self.feature_cache.clear();
        self.color_led_effects_cache.clear();
    }

    /// Resolves and caches a HID++ 2.0 feature index via `IRoot` (`0x0000`, fn `0`).
    pub async fn resolve_feature(
        &mut self,
        feature_id: u16,
    ) -> Result<FeatureDescriptor, LogiHubError> {
        if let Some(cached) = self.feature_cache.get(&feature_id) {
            return cached.ok_or_else(|| {
                LogiHubError::Unsupported(format!(
                    "HID++ feature 0x{feature_id:04x} not supported by device"
                ))
            });
        }

        let fn_sw = make_fn_sw(0, self.software_id);
        let params = feature_id.to_be_bytes();
        let resp = self
            .transport
            .exchange(self.target, FEATURE_ROOT_INDEX, fn_sw, &params)
            .await?;

        let idx = resp[4];
        if idx == 0 {
            self.feature_cache.insert(feature_id, None);
            return Err(LogiHubError::Unsupported(format!(
                "HID++ feature 0x{feature_id:04x} not supported by device"
            )));
        }

        let desc = FeatureDescriptor {
            index: idx,
            feature_type: resp[5],
            version: resp[6],
        };
        self.feature_cache.insert(feature_id, Some(desc));
        debug!(
            feature = format_args!("0x{feature_id:04x}"),
            index = desc.index,
            version = desc.version,
            "resolved HID++ 2.0 feature"
        );
        Ok(desc)
    }

    /// Calls `fn_id` on `feature_id`, transparently invalidating and re-resolving on `0x05`.
    pub async fn call_feature(
        &mut self,
        feature_id: u16,
        fn_id: u8,
        params: &[u8],
    ) -> Result<[u8; HIDPP_LONG_LEN], LogiHubError> {
        let desc = self.resolve_feature(feature_id).await?;
        let fn_sw = make_fn_sw(fn_id, self.software_id);
        let result = self
            .transport
            .exchange(self.target, desc.index, fn_sw, params)
            .await;

        if let Err(ref err) = result
            && is_hidpp_invalid_feature_error(err)
        {
            warn!(
                feature = format_args!("0x{feature_id:04x}"),
                "HID++ 0x05 invalid feature index; clearing cache and re-resolving"
            );
            self.invalidate_cache();
            let refreshed = self.resolve_feature(feature_id).await?;
            return self
                .transport
                .exchange(self.target, refreshed.index, fn_sw, params)
                .await;
        }

        result
    }

    /// Queries the number of optical sensors (`AdjustableDpi` `0x2201` fn `0`).
    #[allow(dead_code)]
    pub async fn get_sensor_count(&mut self) -> Result<u8, LogiHubError> {
        let resp = self.call_feature(FEATURE_ADJUSTABLE_DPI, 0, &[]).await?;
        Ok(resp[4].max(1))
    }

    /// Queries supported DPI range or discrete list (`AdjustableDpi` `0x2201` fn `1`).
    pub async fn get_dpi_capabilities(
        &mut self,
        sensor_idx: u8,
    ) -> Result<DpiCapabilities, LogiHubError> {
        let resp = self
            .call_feature(FEATURE_ADJUSTABLE_DPI, 1, &[sensor_idx])
            .await?;
        parse_dpi_list(&resp)
    }

    /// Reads `(current_dpi, default_dpi)` for `sensor_idx` (`AdjustableDpi` `0x2201` fn `2`).
    pub async fn get_dpi(&mut self, sensor_idx: u8) -> Result<(u16, Option<u16>), LogiHubError> {
        let resp = self
            .call_feature(FEATURE_ADJUSTABLE_DPI, 2, &[sensor_idx])
            .await?;
        let current = u16::from_be_bytes([resp[5], resp[6]]);
        let default_raw = u16::from_be_bytes([resp[7], resp[8]]);
        let default = if default_raw > 0 {
            Some(default_raw)
        } else {
            None
        };
        Ok((current, default))
    }

    /// Validates `dpi` against sensor capabilities and writes it (`AdjustableDpi` `0x2201` fn `3`).
    pub async fn set_dpi(&mut self, sensor_idx: u8, dpi: u16) -> Result<(), LogiHubError> {
        let caps = self.get_dpi_capabilities(sensor_idx).await?;
        if !caps.contains(dpi) {
            return Err(LogiHubError::Unsupported(format!(
                "DPI {dpi} not supported by HID++ sensor {sensor_idx} ({caps:?})"
            )));
        }
        let [hi, lo] = dpi.to_be_bytes();
        self.call_feature(FEATURE_ADJUSTABLE_DPI, 3, &[sensor_idx, hi, lo])
            .await?;
        Ok(())
    }

    /// Lists supported USB polling rates in Hz (`ReportRate` `0x8060` fn `0`).
    pub async fn get_supported_report_rates(&mut self) -> Result<Vec<u16>, LogiHubError> {
        let resp = self.call_feature(FEATURE_REPORT_RATE, 0, &[]).await?;
        Ok(parse_report_rate_mask(resp[4]))
    }

    /// Reads the current USB polling rate in Hz (`ReportRate` `0x8060` fn `1`).
    pub async fn get_report_rate(&mut self) -> Result<u16, LogiHubError> {
        let resp = self.call_feature(FEATURE_REPORT_RATE, 1, &[]).await?;
        ms_to_rate_hz(resp[4]).ok_or_else(|| {
            LogiHubError::Hardware(format!(
                "unexpected HID++ report rate interval {} ms",
                resp[4]
            ))
        })
    }

    /// Validates `rate_hz` against supported rates and applies it (`ReportRate` `0x8060` fn `2`).
    pub async fn set_report_rate(&mut self, rate_hz: u16) -> Result<(), LogiHubError> {
        let ms = rate_hz_to_ms(rate_hz)?;
        let supported = self.get_supported_report_rates().await?;
        if !supported.is_empty() && !supported.contains(&rate_hz) {
            return Err(LogiHubError::Unsupported(format!(
                "polling rate {rate_hz} Hz not supported by device (supported: {supported:?})"
            )));
        }
        self.call_feature(FEATURE_REPORT_RATE, 2, &[ms]).await?;
        Ok(())
    }

    /// Applies RGB lighting via `RgbEffects` (`0x8071`) or falls back to `ColorLedEffects` (`0x8070`).
    pub async fn set_rgb(&mut self, config: &RgbConfig) -> Result<(), LogiHubError> {
        let caller_disabled = !config.enabled;
        let normalized = normalize_rgb_config(config.clone());
        let effective_off = caller_disabled || !normalized.enabled || normalized.brightness == 0;
        let effect = if effective_off {
            RgbEffect::Off
        } else {
            normalized.effect
        };

        let primary_rgb = if effect == RgbEffect::Off {
            (0, 0, 0)
        } else {
            parse_hex_color(&normalized.color_hex)?
        };
        let secondary_rgb = if effect == RgbEffect::Off {
            (0, 0, 0)
        } else if !normalized.sync_zones
            && let Some(ref sec) = normalized.secondary_color_hex
        {
            parse_hex_color(sec).unwrap_or(primary_rgb)
        } else {
            primary_rgb
        };

        if self.resolve_feature(FEATURE_RGB_EFFECTS).await.is_ok() {
            match self
                .set_rgb_8071(&normalized, effect, primary_rgb, secondary_rgb)
                .await
            {
                Ok(()) => Ok(()),
                Err(err) if is_hidpp_unsupported_fn_error(&err) => {
                    if self
                        .resolve_feature(FEATURE_COLOR_LED_EFFECTS)
                        .await
                        .is_ok()
                    {
                        self.set_rgb_8070(&normalized, effect, primary_rgb, secondary_rgb)
                            .await
                    } else {
                        Err(err)
                    }
                }
                Err(err) => Err(err),
            }
        } else if self
            .resolve_feature(FEATURE_COLOR_LED_EFFECTS)
            .await
            .is_ok()
        {
            self.set_rgb_8070(&normalized, effect, primary_rgb, secondary_rgb)
                .await
        } else {
            Err(LogiHubError::Unsupported(
                "device exposes neither HID++ 0x8071 nor 0x8070 RGB features".into(),
            ))
        }
    }

    async fn set_rgb_8071(
        &mut self,
        config: &RgbConfig,
        effect: RgbEffect,
        primary: (u8, u8, u8),
        secondary: (u8, u8, u8),
    ) -> Result<(), LogiHubError> {
        let info = self
            .call_feature(FEATURE_RGB_EFFECTS, 0, &[0xFF, 0xFF])
            .await?;
        let zones = info[6].clamp(1, 2);

        // Request software lighting control (`fn 5`) before applying cluster effects.
        // Fall back to `[0x01]` on invalid-argument (`0x02`/`0x03`) and ignore only when
        // `fn 5` itself is unsupported (`0x06`/`0x08`); surface all other protocol errors.
        if let Err(err) = self
            .call_feature(FEATURE_RGB_EFFECTS, 5, &[0x01, 0x01])
            .await
        {
            if is_hidpp_invalid_argument_error(&err) {
                if let Err(err2) = self.call_feature(FEATURE_RGB_EFFECTS, 5, &[0x01]).await
                    && !is_hidpp_unsupported_fn_error(&err2)
                {
                    return Err(err2);
                }
            } else if !is_hidpp_unsupported_fn_error(&err) {
                return Err(err);
            }
        }

        for zone in 0..zones {
            let zone_rgb = if zone == 1 { secondary } else { primary };
            let mut params = build_8071_cluster_effect_params(
                zone,
                effect,
                zone_rgb,
                config.speed,
                config.brightness,
            );
            if let Err(err) = self.call_feature(FEATURE_RGB_EFFECTS, 1, &params).await {
                if is_hidpp_invalid_argument_error(&err) {
                    params[12] = 0x00;
                    self.call_feature(FEATURE_RGB_EFFECTS, 1, &params).await?;
                } else {
                    return Err(err);
                }
            }
        }
        Ok(())
    }

    async fn resolve_8070_effect_index(&mut self, zone: u8, effect: RgbEffect) -> u8 {
        if effect == RgbEffect::Off {
            return 0x00;
        }
        if !self.color_led_effects_cache.contains_key(&zone)
            && let Ok(zinfo) = self
                .call_feature(FEATURE_COLOR_LED_EFFECTS, 1, &[zone])
                .await
        {
            let count = zinfo[7].min(16);
            let mut table = Vec::with_capacity(usize::from(count));
            for idx in 0..count {
                if let Ok(einfo) = self
                    .call_feature(FEATURE_COLOR_LED_EFFECTS, 2, &[zone, idx])
                    .await
                {
                    let effect_id = u16::from_be_bytes([einfo[6], einfo[7]]);
                    table.push((idx, effect_id));
                }
            }
            if !table.is_empty() {
                self.color_led_effects_cache.insert(zone, table);
            }
        }

        if let Some(table) = self.color_led_effects_cache.get(&zone) {
            return resolve_8070_effect_index_from_table(table, effect);
        }
        default_8070_effect_index(effect)
    }

    async fn set_rgb_8070(
        &mut self,
        config: &RgbConfig,
        effect: RgbEffect,
        primary: (u8, u8, u8),
        secondary: (u8, u8, u8),
    ) -> Result<(), LogiHubError> {
        let info = self.call_feature(FEATURE_COLOR_LED_EFFECTS, 0, &[]).await?;
        let zones = info[4].clamp(1, 2);

        // Request software control (`fn 8`) best-effort; ignore only unsupported function IDs.
        if let Err(err) = self
            .call_feature(FEATURE_COLOR_LED_EFFECTS, 8, &[0x01])
            .await
            && !is_hidpp_unsupported_fn_error(&err)
        {
            return Err(err);
        }

        for zone in 0..zones {
            let zone_rgb = if zone == 1 { secondary } else { primary };
            let eff_idx = self.resolve_8070_effect_index(zone, effect).await;
            let mut params = build_8070_effect_params(
                zone,
                eff_idx,
                effect,
                zone_rgb,
                config.speed,
                config.brightness,
            );
            if let Err(err) = self
                .call_feature(FEATURE_COLOR_LED_EFFECTS, 3, &params)
                .await
            {
                if is_hidpp_invalid_argument_error(&err) {
                    params[12] = 0x00;
                    self.call_feature(FEATURE_COLOR_LED_EFFECTS, 3, &params)
                        .await?;
                } else {
                    return Err(err);
                }
            }
        }
        Ok(())
    }

    /// Reads the `OnboardProfiles` (`0x8100` fn `0`) memory layout descriptor.
    pub async fn get_onboard_profiles_desc(&mut self) -> Result<OnboardProfilesDesc, LogiHubError> {
        let resp = self.call_feature(FEATURE_ONBOARD_PROFILES, 0, &[]).await?;
        Ok(OnboardProfilesDesc {
            memory_model_id: resp[4],
            profile_format_id: resp[5],
            macro_format_id: resp[6],
            profile_count: resp[7],
            profile_count_oob: resp[8],
            button_count: resp[9],
            sector_count: resp[10],
            sector_size: u16::from_be_bytes([resp[11], resp[12]]),
            mechanical_layout: resp[13],
            various_info: resp[14],
        })
    }

    /// Reads the current `OnboardProfiles` operating mode (`0x8100` fn `2`).
    #[allow(dead_code)]
    pub async fn get_onboard_mode(&mut self) -> Result<OnboardMode, LogiHubError> {
        let resp = self.call_feature(FEATURE_ONBOARD_PROFILES, 2, &[]).await?;
        match resp[4] {
            0x01 => Ok(OnboardMode::Onboard),
            0x02 => Ok(OnboardMode::Host),
            other => Err(LogiHubError::Hardware(format!(
                "unknown HID++ onboard mode 0x{other:02x}"
            ))),
        }
    }

    /// Sets the `OnboardProfiles` operating mode (`0x8100` fn `1`).
    #[allow(dead_code)]
    pub async fn set_onboard_mode(&mut self, mode: OnboardMode) -> Result<(), LogiHubError> {
        self.call_feature(FEATURE_ONBOARD_PROFILES, 1, &[mode as u8])
            .await?;
        Ok(())
    }

    /// Reads the currently active onboard profile sector ID (`0x8100` fn `4`).
    pub async fn get_active_profile_sector(&mut self) -> Result<u16, LogiHubError> {
        let resp = self.call_feature(FEATURE_ONBOARD_PROFILES, 4, &[]).await?;
        Ok(u16::from_be_bytes([resp[4], resp[5]]))
    }

    /// Activates an onboard profile by sector ID (`0x8100` fn `3`).
    pub async fn set_active_profile_sector(&mut self, sector_id: u16) -> Result<(), LogiHubError> {
        let [hi, lo] = sector_id.to_be_bytes();
        self.call_feature(FEATURE_ONBOARD_PROFILES, 3, &[hi, lo])
            .await?;
        Ok(())
    }

    /// Reads 16 bytes from onboard flash at `(sector, offset)` (`0x8100` fn `5`).
    pub async fn read_onboard_memory(
        &mut self,
        sector: u16,
        offset: u16,
    ) -> Result<[u8; 16], LogiHubError> {
        let [s_hi, s_lo] = sector.to_be_bytes();
        let [o_hi, o_lo] = offset.to_be_bytes();
        let resp = self
            .call_feature(FEATURE_ONBOARD_PROFILES, 5, &[s_hi, s_lo, o_hi, o_lo])
            .await?;
        let mut out = [0u8; 16];
        out.copy_from_slice(&resp[4..20]);
        Ok(out)
    }

    /// Writes up to 16 bytes to onboard flash at `(sector, offset)` and commits (`0x8100` fn `6/7/8`).
    ///
    /// Note: Callers MUST enforce `EepromCommitGuard` before invoking this flash write sequence.
    #[allow(dead_code)]
    pub async fn write_onboard_memory_block(
        &mut self,
        sector: u16,
        offset: u16,
        data: &[u8],
    ) -> Result<(), LogiHubError> {
        if data.is_empty() || data.len() > 16 {
            return Err(LogiHubError::Config(format!(
                "onboard memory write requires 1..=16 bytes (got {})",
                data.len()
            )));
        }
        let [s_hi, s_lo] = sector.to_be_bytes();
        let [o_hi, o_lo] = offset.to_be_bytes();
        let [l_hi, l_lo] = (data.len() as u16).to_be_bytes();

        self.call_feature(
            FEATURE_ONBOARD_PROFILES,
            6,
            &[s_hi, s_lo, o_hi, o_lo, l_hi, l_lo],
        )
        .await?;

        let mut chunk = [0xFFu8; 16];
        chunk[..data.len()].copy_from_slice(data);
        self.call_feature(FEATURE_ONBOARD_PROFILES, 7, &chunk)
            .await?;
        self.call_feature(FEATURE_ONBOARD_PROFILES, 8, &[]).await?;
        Ok(())
    }

    /// Discovers onboard profile slots from the `0x8100` directory sector (`0x0000`)
    /// and matches the currently active sector ID.
    pub async fn list_onboard_slots(&mut self) -> Result<Vec<OnboardProfileSlot>, LogiHubError> {
        let desc = self.get_onboard_profiles_desc().await?;
        let active_sector = self.get_active_profile_sector().await?;
        let count = desc.profile_count.min(4);
        if count == 0 {
            return Err(LogiHubError::Unsupported(
                "device reports 0 onboard profiles".into(),
            ));
        }

        if let Ok(dir) = self.read_onboard_memory(0x0000, 0x0000).await {
            let mut slots = Vec::with_capacity(usize::from(count));
            for i in 0..usize::from(count) {
                let base = i * 4;
                let sector_id = u16::from_be_bytes([dir[base], dir[base + 1]]);
                if sector_id == 0xFFFF || sector_id == 0x0000 {
                    continue;
                }
                let enabled = (dir[base + 2] & 0x01) != 0;
                slots.push(OnboardProfileSlot {
                    index: i as u8,
                    sector_id,
                    enabled,
                    active: sector_id == active_sector,
                });
            }
            if !slots.is_empty() {
                return Ok(slots);
            }
        }

        // Fallback when directory sector is unreadable or uninitialized: map 1..=count.
        let mut slots = Vec::with_capacity(usize::from(count));
        for i in 0..count {
            let sector_id = u16::from(i) + 1;
            slots.push(OnboardProfileSlot {
                index: i,
                sector_id,
                enabled: true,
                active: sector_id == active_sector,
            });
        }
        Ok(slots)
    }

    /// Reads an entire `0x8100` onboard sector in 16-byte chunks and validates its CRC-16/CCITT trailer.
    ///
    /// Rejects sectors outside `64..=512` bytes or with a checksum mismatch so callers never
    /// decode or overwrite an uninitialized/unfamiliar flash sector layout.
    pub async fn read_onboard_sector(
        &mut self,
        sector_id: u16,
        sector_size: usize,
    ) -> Result<Vec<u8>, LogiHubError> {
        if !(64..=512).contains(&sector_size) {
            return Err(LogiHubError::Unsupported(format!(
                "unsupported onboard sector size {sector_size} bytes"
            )));
        }
        let mut sector = Vec::with_capacity(sector_size);
        let chunks = sector_size.div_ceil(16);
        for chunk_idx in 0..chunks {
            let offset = u16::try_from(chunk_idx * 16).map_err(|_| {
                LogiHubError::Config("onboard memory sector offset overflow".into())
            })?;
            let chunk = self.read_onboard_memory(sector_id, offset).await?;
            sector.extend_from_slice(&chunk);
        }
        sector.truncate(sector_size);

        let crc_offset = sector.len() - 2;
        let stored_crc = u16::from_be_bytes([sector[crc_offset], sector[crc_offset + 1]]);
        let computed_crc = crc16_ccitt(&sector[..crc_offset]);
        if stored_crc != computed_crc {
            return Err(LogiHubError::Unsupported(format!(
                "onboard sector 0x{sector_id:04x} CRC mismatch (stored 0x{stored_crc:04x}, computed 0x{computed_crc:04x})"
            )));
        }
        Ok(sector)
    }

    /// Streams a full `0x8100` sector to onboard flash and commits once (`fn 6` -> N×`fn 7` -> `fn 8`).
    ///
    /// Writing the modified bindings and updated CRC-16/CCITT trailer under a single `fn 8`
    /// commit ensures firmware never validates an intermediate half-patched sector. Callers MUST
    /// enforce `EepromCommitGuard` before calling this method.
    pub async fn write_onboard_sector(
        &mut self,
        sector_id: u16,
        sector: &[u8],
    ) -> Result<(), LogiHubError> {
        if sector.is_empty() || sector.len() > 512 {
            return Err(LogiHubError::Config(format!(
                "invalid onboard sector write length {} bytes",
                sector.len()
            )));
        }
        let len_u16 = u16::try_from(sector.len())
            .map_err(|_| LogiHubError::Config("onboard sector length exceeds u16".into()))?;
        let [s_hi, s_lo] = sector_id.to_be_bytes();
        let [l_hi, l_lo] = len_u16.to_be_bytes();

        // fn 6: initiate write session at (sector_id, offset = 0x0000, total_len)
        self.call_feature(
            FEATURE_ONBOARD_PROFILES,
            6,
            &[s_hi, s_lo, 0x00, 0x00, l_hi, l_lo],
        )
        .await?;

        // fn 7: stream consecutive 16-byte chunks padded with flash-erased 0xFF bytes
        for chunk in sector.chunks(16) {
            let mut block = [0xFFu8; 16];
            block[..chunk.len()].copy_from_slice(chunk);
            self.call_feature(FEATURE_ONBOARD_PROFILES, 7, &block)
                .await?;
        }

        // fn 8: commit staged sector and trigger firmware CRC verification
        self.call_feature(FEATURE_ONBOARD_PROFILES, 8, &[]).await?;
        Ok(())
    }

    /// Reads and decodes button mappings from the currently active `0x8100` onboard profile sector.
    pub async fn read_onboard_buttons(&mut self) -> Result<Vec<ButtonMapping>, LogiHubError> {
        let desc = self.get_onboard_profiles_desc().await?;
        if desc.button_count == 0 || desc.button_count > MAX_ONBOARD_BUTTONS {
            return Err(LogiHubError::Unsupported(format!(
                "unsupported onboard button count {}",
                desc.button_count
            )));
        }
        let min_sector_len = ONBOARD_BUTTON_TABLE_OFFSET
            + usize::from(desc.button_count) * ONBOARD_BUTTON_ENTRY_SIZE
            + 2;
        if usize::from(desc.sector_size) < min_sector_len {
            return Err(LogiHubError::Unsupported(format!(
                "onboard sector size {} smaller than button table ({min_sector_len})",
                desc.sector_size
            )));
        }

        let active_sector = self.get_active_profile_sector().await?;
        if active_sector == 0x0000 {
            return Err(LogiHubError::Unsupported(
                "device is in host mode or has no active 0x8100 onboard profile sector (0x0000)"
                    .into(),
            ));
        }
        let sector = self
            .read_onboard_sector(active_sector, usize::from(desc.sector_size))
            .await?;

        let mut buttons = Vec::with_capacity(usize::from(desc.button_count));
        for index in 0..desc.button_count {
            let off = ONBOARD_BUTTON_TABLE_OFFSET + usize::from(index) * ONBOARD_BUTTON_ENTRY_SIZE;
            let raw = [
                sector[off],
                sector[off + 1],
                sector[off + 2],
                sector[off + 3],
            ];
            buttons.push(ButtonMapping {
                index,
                action: decode_onboard_button_binding(raw),
            });
        }
        Ok(buttons)
    }

    /// Validates button updates, reads & verifies the active `0x8100` sector, and prepares a patch.
    ///
    /// Returns `Ok(None)` when all requested mappings already match hardware state (anti-no-op),
    /// or `Ok(Some((sector_id, patched_sector)))` ready for a guarded [`Self::write_onboard_sector`].
    pub async fn prepare_onboard_buttons_patch(
        &mut self,
        updates: &[(u8, &str)],
    ) -> Result<Option<(u16, Vec<u8>)>, LogiHubError> {
        let mut encoded = Vec::with_capacity(updates.len());
        for &(index, action) in updates {
            encoded.push((index, encode_onboard_button_binding(action)?));
        }
        if encoded.is_empty() {
            return Ok(None);
        }

        let desc = self.get_onboard_profiles_desc().await?;
        let active_sector = self.get_active_profile_sector().await?;
        if active_sector == 0x0000 {
            return Err(LogiHubError::Unsupported(
                "device is in host mode or has no active 0x8100 onboard profile sector (0x0000)"
                    .into(),
            ));
        }
        let mut sector = self
            .read_onboard_sector(active_sector, usize::from(desc.sector_size))
            .await?;

        if patch_onboard_buttons_in_sector(&mut sector, desc.button_count, &encoded)? {
            Ok(Some((active_sector, sector)))
        } else {
            Ok(None)
        }
    }
}

fn is_hidpp_invalid_argument_error(err: &LogiHubError) -> bool {
    matches!(err, LogiHubError::Hardware(msg) if msg.contains("error 0x02") || msg.contains("error 0x03"))
}

fn is_hidpp_unsupported_fn_error(err: &LogiHubError) -> bool {
    matches!(err, LogiHubError::Unsupported(_))
        || matches!(err, LogiHubError::Hardware(msg) if msg.contains("error 0x06") || msg.contains("error 0x08"))
}

/// Builds the 16-byte parameter payload for HID++ `0x8071` `setClusterEffect` (`fn 1`).
///
/// Byte offsets follow `libratbag`'s Logitech HID++ 2.0 `0x8071` specification across both zones
/// (`0` = logo, `1` = scroll wheel):
/// - `Off` (`0x00`): `params[1] = 0x00`, zeroed effect bytes.
/// - `Fixed` (`0x01`): `params[1] = 0x01`, `params[2..5] = [R, G, B]` scaled by brightness.
/// - `Breathing` (`0x02`): `params[1] = 0x02`, `params[2..5] = [R, G, B]`, `params[5..7] = period_ms` BE,
///   `params[7] = 0x00` (waveform), `params[8] = brightness` (`1..=100`).
/// - `Color Cycle` (`0x03`): `params[1] = 0x03`, `params[2..7] = [0; 5]` padding,
///   `params[7..9] = period_ms` BE, `params[9] = brightness` (`1..=100`).
pub fn build_8071_cluster_effect_params(
    cluster: u8,
    effect: RgbEffect,
    rgb: (u8, u8, u8),
    speed: u8,
    brightness: u8,
) -> [u8; 16] {
    let mut params = [0u8; 16];
    params[0] = cluster;

    let clamped_bright = brightness.min(100);
    if clamped_bright == 0 || effect == RgbEffect::Off {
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
            params[7] = 0x00; // waveform = 0x00 (smooth sine pulse)
            params[8] = clamped_bright.clamp(1, 100);
        }
        RgbEffect::Cycle => {
            params[1] = 0x03;
            // params[2..7] remain 0x00 (5 padding bytes before period_ms BE)
            params[7] = p_hi;
            params[8] = p_lo;
            params[9] = clamped_bright.clamp(1, 100);
        }
    }

    params[12] = 0x01;
    params
}

/// Default `0x8070` effect index when a device does not expose an effect table.
pub fn default_8070_effect_index(effect: RgbEffect) -> u8 {
    match effect {
        RgbEffect::Off => 0x00,
        RgbEffect::Fixed | RgbEffect::BatteryReactive => 0x01,
        RgbEffect::Breathing => 0x02,
        RgbEffect::Cycle => 0x03,
    }
}

/// Resolves the firmware `eff_idx` for `effect` from a `0x8070 fn 2` `(index, effect_id)` table.
///
/// On Logitech G403 HERO (`046d:c08f`), `0x8070` v4 maps `0x0003` (Color Cycle) to index `2`
/// and `0x000A` (Breathing) to index `3` — inverted relative to G733.
pub fn resolve_8070_effect_index_from_table(table: &[(u8, u16)], effect: RgbEffect) -> u8 {
    let matched = table.iter().find_map(|&(idx, effect_id)| match effect {
        RgbEffect::Off if effect_id == 0x0000 => Some(idx),
        RgbEffect::Fixed | RgbEffect::BatteryReactive if effect_id == 0x0001 => Some(idx),
        RgbEffect::Cycle if effect_id == 0x0003 => Some(idx),
        RgbEffect::Breathing if effect_id == 0x000A || effect_id == 0x0002 => Some(idx),
        _ => None,
    });
    matched.unwrap_or_else(|| default_8070_effect_index(effect))
}

/// Builds the 16-byte `0x8070` `setZoneEffect` (`fn 3`) payload using a resolved `effect_idx`.
pub fn build_8070_effect_params(
    zone: u8,
    effect_idx: u8,
    effect: RgbEffect,
    rgb: (u8, u8, u8),
    speed: u8,
    brightness: u8,
) -> [u8; 16] {
    let mut params = [0u8; 16];
    params[0] = zone;
    let clamped_bright = brightness.min(100);
    if clamped_bright == 0 || effect == RgbEffect::Off {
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
            params[1] = effect_idx;
            params[2] = scaled.0;
            params[3] = scaled.1;
            params[4] = scaled.2;
        }
        RgbEffect::Breathing => {
            params[1] = effect_idx;
            params[2] = rgb.0;
            params[3] = rgb.1;
            params[4] = rgb.2;
            params[5] = p_hi;
            params[6] = p_lo;
            params[7] = 0x00;
            params[8] = clamped_bright.clamp(1, 100);
        }
        RgbEffect::Cycle => {
            params[1] = effect_idx;
            params[7] = p_hi;
            params[8] = p_lo;
            params[9] = clamped_bright.clamp(1, 100);
        }
    }
    params[12] = 0x01;
    params
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    type MockResponseQueue = Arc<Mutex<VecDeque<Result<[u8; HIDPP_LONG_LEN], LogiHubError>>>>;
    type MockRequestLog = Arc<Mutex<Vec<(HidppTarget, u8, u8, Vec<u8>)>>>;

    #[derive(Clone)]
    struct MockHidppTransport {
        responses: MockResponseQueue,
        requests: MockRequestLog,
    }

    impl MockHidppTransport {
        fn new() -> Self {
            Self {
                responses: Arc::new(Mutex::new(VecDeque::new())),
                requests: Arc::new(Mutex::new(Vec::new())),
            }
        }

        fn push_frame(&self, feature_idx: u8, fn_sw: u8, payload: &[u8]) {
            let mut frame = [0u8; HIDPP_LONG_LEN];
            frame[0] = HIDPP_LONG_REPORT_ID;
            frame[1] = G403_HIDPP_TARGET.device_index;
            frame[2] = feature_idx;
            frame[3] = fn_sw;
            let len = payload.len().min(16);
            frame[4..4 + len].copy_from_slice(&payload[..len]);
            self.responses.lock().unwrap().push_back(Ok(frame));
        }

        fn push_err(&self, err: LogiHubError) {
            self.responses.lock().unwrap().push_back(Err(err));
        }

        fn requests(&self) -> Vec<(HidppTarget, u8, u8, Vec<u8>)> {
            self.requests.lock().unwrap().clone()
        }
    }

    impl HidppAsyncTransport for MockHidppTransport {
        fn exchange<'a>(
            &'a self,
            target: HidppTarget,
            feature_idx: u8,
            fn_sw: u8,
            params: &'a [u8],
        ) -> BoxFuture<'a, Result<[u8; HIDPP_LONG_LEN], LogiHubError>> {
            Box::pin(async move {
                self.requests
                    .lock()
                    .unwrap()
                    .push((target, feature_idx, fn_sw, params.to_vec()));
                self.responses
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or_else(|| Err(LogiHubError::Hardware("mock queue empty".into())))
            })
        }
    }

    #[test]
    fn frame_codec_encodes_short_and_long_and_decodes_errors() {
        let short =
            encode_frame(0xff, 0x05, make_fn_sw(2, DEFAULT_SOFTWARE_ID), &[1, 2, 3]).unwrap();
        assert_eq!(short.as_bytes(), &[0x10, 0xff, 0x05, 0x2a, 1, 2, 3]);
        assert_eq!(short.to_long()[0], 0x11);
        assert_eq!(&short.to_long()[4..7], &[1, 2, 3]);

        let long_params = [0xAAu8; 16];
        let long = encode_frame(0xff, 0x09, 0x1a, &long_params).unwrap();
        assert!(matches!(long, HidppFrame::Long(_)));
        assert_eq!(long.as_bytes()[0], 0x11);
        assert_eq!(&long.as_bytes()[4..20], &long_params);

        assert!(encode_frame(0xff, 0x09, 0x1a, &[0u8; 17]).is_err());

        // Short response zero-pads cleanly and validates device_index
        let short_resp = [0x10, 0xff, 0x05, 0x2a, 0x03, 0x20, 0x00];
        let decoded = decode_response_frame(&short_resp, 0xff, 0x05, 0x2a)
            .unwrap()
            .unwrap();
        assert_eq!(&decoded[4..7], &[0x03, 0x20, 0x00]);
        assert_eq!(&decoded[7..20], &[0u8; 13]);

        // Unrelated device_index is ignored
        assert!(
            decode_response_frame(&short_resp, 0x01, 0x05, 0x2a)
                .unwrap()
                .is_none()
        );

        // HID++ 2.0 (0xFF) and 1.0 (0x8F) error frames
        let err_v2 = [0x10, 0xff, 0xff, 0x05, 0x2a, 0x05, 0x00];
        let res_v2 = decode_response_frame(&err_v2, 0xff, 0x05, 0x2a).unwrap_err();
        assert!(is_hidpp_invalid_feature_error(&res_v2));

        let err_v1 = [0x10, 0xff, 0x8f, 0x05, 0x2a, 0x02, 0x00];
        let res_v1 = decode_response_frame(&err_v1, 0xff, 0x05, 0x2a).unwrap_err();
        assert!(matches!(res_v1, LogiHubError::Hardware(msg) if msg.contains("0x02")));

        let err_unsupported = [
            0x11, 0xff, 0xff, 0x05, 0x2a, 0x08, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ];
        let res_unsup = decode_response_frame(&err_unsupported, 0xff, 0x05, 0x2a).unwrap_err();
        assert!(matches!(res_unsup, LogiHubError::Unsupported(_)));
    }

    #[tokio::test]
    async fn iroot_discovery_caches_and_recovers_on_error_05() {
        let transport = MockHidppTransport::new();
        // 1st resolve -> index 0x04
        transport.push_frame(0x00, 0x0a, &[0x04, 0x00, 0x01]);
        // 1st call -> succeeds (cached, no extra IRoot query)
        transport.push_frame(0x04, 0x2a, &[0x00, 0x03, 0x20, 0x03, 0x20]);
        // 2nd call -> fails with 0x05, invalidates cache, re-resolves to 0x07, retries
        transport.push_err(LogiHubError::Hardware(
            "HID++ 2.0 (0xff) error 0x05 for feature 0x04".into(),
        ));
        transport.push_frame(0x00, 0x0a, &[0x07, 0x00, 0x01]);
        transport.push_frame(0x07, 0x2a, &[0x00, 0x06, 0x40, 0x03, 0x20]);

        let mut client = HidppClient::new(transport.clone(), G403_HIDPP_TARGET);
        let (dpi1, def1) = client.get_dpi(0).await.unwrap();
        assert_eq!((dpi1, def1), (800, Some(800)));

        let (dpi2, _) = client.get_dpi(0).await.unwrap();
        assert_eq!(dpi2, 1600);

        let reqs = transport.requests();
        assert_eq!(reqs.len(), 5);
        assert_eq!(reqs[0].1, 0x00); // IRoot
        assert_eq!(reqs[1].1, 0x04); // cached
        assert_eq!(reqs[2].1, 0x04); // hits 0x05
        assert_eq!(reqs[3].1, 0x00); // re-resolve IRoot
        assert_eq!(reqs[4].1, 0x07); // retried on new index
    }

    #[tokio::test]
    async fn adjustable_dpi_parses_range_and_validates_set() {
        let transport = MockHidppTransport::new();
        // Resolve 0x2201 -> idx 0x03
        transport.push_frame(0x00, 0x0a, &[0x03, 0x00, 0x01]);
        // getSensorDpiList(0): min=100 (0x0064), step=50 (0xE032), max=25600 (0x6400)
        transport.push_frame(
            0x03,
            0x1a,
            &[0x00, 0x00, 0x64, 0xE0, 0x32, 0x64, 0x00, 0x00, 0x00],
        );
        // setSensorDpi(0, 1600) -> cached idx 0x03, calls getSensorDpiList + setSensorDpi
        transport.push_frame(
            0x03,
            0x1a,
            &[0x00, 0x00, 0x64, 0xE0, 0x32, 0x64, 0x00, 0x00, 0x00],
        );
        transport.push_frame(0x03, 0x3a, &[0x00, 0x06, 0x40]);
        // Invalid step (825) fails before issuing write
        transport.push_frame(
            0x03,
            0x1a,
            &[0x00, 0x00, 0x64, 0xE0, 0x32, 0x64, 0x00, 0x00, 0x00],
        );

        let mut client = HidppClient::new(transport.clone(), G403_HIDPP_TARGET);
        let caps = client.get_dpi_capabilities(0).await.unwrap();
        assert_eq!(
            caps,
            DpiCapabilities::Range {
                min: 100,
                max: 25600,
                step: 50
            }
        );
        assert!(caps.contains(800));
        assert!(!caps.contains(825));

        client.set_dpi(0, 1600).await.unwrap();
        assert!(client.set_dpi(0, 825).await.is_err());

        let reqs = transport.requests();
        assert_eq!(reqs.last().unwrap().2, make_fn_sw(1, DEFAULT_SOFTWARE_ID));
    }

    #[tokio::test]
    async fn report_rate_reads_bitmask_and_validates_writes() {
        let transport = MockHidppTransport::new();
        // Resolve 0x8060 -> idx 0x06
        transport.push_frame(0x00, 0x0a, &[0x06, 0x00, 0x00]);
        // getReportRateList -> 0x8B = bits 0 (1ms/1000Hz), 1 (2ms/500Hz), 3 (4ms/250Hz), 7 (8ms/125Hz)
        transport.push_frame(0x06, 0x0a, &[0x8B]);
        // getReportRate -> 1ms (1000Hz)
        transport.push_frame(0x06, 0x1a, &[0x01]);
        // setReportRate(500Hz): checks list (0x83 = 1000,500,125) -> writes 2ms
        transport.push_frame(0x06, 0x0a, &[0x83]);
        transport.push_frame(0x06, 0x2a, &[0x02]);
        // setReportRate(250Hz): rejected because bit 3 absent in 0x83
        transport.push_frame(0x06, 0x0a, &[0x83]);

        let mut client = HidppClient::new(transport.clone(), G403_HIDPP_TARGET);
        assert_eq!(
            client.get_supported_report_rates().await.unwrap(),
            vec![125, 250, 500, 1000]
        );
        assert_eq!(client.get_report_rate().await.unwrap(), 1000);
        client.set_report_rate(500).await.unwrap();
        assert!(client.set_report_rate(250).await.is_err());

        let reqs = transport.requests();
        assert_eq!(reqs[4].3, vec![0x02]);
    }

    #[tokio::test]
    async fn rgb_supports_8071_and_8070_fallback_and_off() {
        // Case 1: 0x8071 RgbEffects
        let t1 = MockHidppTransport::new();
        t1.push_frame(0x00, 0x0a, &[0x09, 0x00, 0x00]); // 0x8071 -> 0x09
        t1.push_frame(0x09, 0x0a, &[0xFF, 0x00, 0x02]); // 2 zones
        t1.push_frame(0x09, 0x5a, &[]); // setControlMode
        t1.push_frame(0x09, 0x1a, &[]); // zone 0
        t1.push_frame(0x09, 0x1a, &[]); // zone 1

        let mut c1 = HidppClient::new(t1.clone(), G403_HIDPP_TARGET);
        let cfg = RgbConfig {
            enabled: true,
            effect: RgbEffect::Fixed,
            color_hex: "#102030".into(),
            brightness: 100,
            sync_zones: false,
            secondary_color_hex: Some("#AABBCC".into()),
            ..RgbConfig::default()
        };
        c1.set_rgb(&cfg).await.unwrap();
        let reqs1 = t1.requests();
        assert_eq!(reqs1[3].3[0], 0);
        assert_eq!(&reqs1[3].3[1..5], &[0x01, 0x10, 0x20, 0x30]);
        assert_eq!(reqs1[4].3[0], 1);
        assert_eq!(&reqs1[4].3[1..5], &[0x01, 0xAA, 0xBB, 0xCC]);

        // Case 2: 0x8071 unsupported -> falls back to 0x8070 ColorLedEffects (Off)
        let t2 = MockHidppTransport::new();
        t2.push_frame(0x00, 0x0a, &[0x00, 0x00, 0x00]); // 0x8071 missing
        t2.push_frame(0x00, 0x0a, &[0x08, 0x00, 0x00]); // 0x8070 -> 0x08
        t2.push_frame(0x08, 0x0a, &[0x01]); // 1 zone
        t2.push_frame(0x08, 0x8a, &[]); // setSwControl
        t2.push_frame(0x08, 0x3a, &[]); // setZoneEffect Off

        let mut c2 = HidppClient::new(t2.clone(), G403_HIDPP_TARGET);
        c2.set_rgb(&RgbConfig {
            enabled: false,
            ..RgbConfig::default()
        })
        .await
        .unwrap();
        let reqs2 = t2.requests();
        assert_eq!(reqs2[4].1, 0x08);
        assert_eq!(reqs2[4].3[1], 0x00);
    }

    #[tokio::test]
    async fn onboard_profiles_lists_slots_selects_profile_and_reads_writes_memory() {
        let transport = MockHidppTransport::new();
        transport.push_frame(0x00, 0x0a, &[0x0A, 0x00, 0x00]); // 0x8100 -> 0x0A
        // getOnboardProfilesDesc: 3 profiles, 1 oob, 6 buttons, 4 sectors, 256-byte sectors
        transport.push_frame(0x0A, 0x0a, &[1, 1, 1, 3, 1, 6, 4, 0x01, 0x00, 0, 2]);
        // getActiveProfile -> sector 0x0001
        transport.push_frame(0x0A, 0x4a, &[0x00, 0x01]);
        // memoryRead(0x0000, 0x0000) directory:
        // slot 0 -> 0x0001 enabled, slot 1 -> 0x0002 enabled, slot 2 -> 0x0003 disabled
        transport.push_frame(
            0x0A,
            0x5a,
            &[
                0x00, 0x01, 0x01, 0x00, 0x00, 0x02, 0x01, 0x00, 0x00, 0x03, 0x00, 0x00, 0xFF, 0xFF,
                0x00, 0x00,
            ],
        );
        // setActiveProfile(0x0002)
        transport.push_frame(0x0A, 0x3a, &[]);
        // write_onboard_memory_block(0x0002, 0x0010, &[0xDE, 0xAD])
        transport.push_frame(0x0A, 0x6a, &[]);
        transport.push_frame(0x0A, 0x7a, &[]);
        transport.push_frame(0x0A, 0x8a, &[]);

        let mut client = HidppClient::new(transport.clone(), G403_HIDPP_TARGET);
        let slots = client.list_onboard_slots().await.unwrap();
        assert_eq!(
            slots,
            vec![
                OnboardProfileSlot {
                    index: 0,
                    sector_id: 0x0001,
                    enabled: true,
                    active: true,
                },
                OnboardProfileSlot {
                    index: 1,
                    sector_id: 0x0002,
                    enabled: true,
                    active: false,
                },
                OnboardProfileSlot {
                    index: 2,
                    sector_id: 0x0003,
                    enabled: false,
                    active: false,
                },
            ]
        );

        client.set_active_profile_sector(0x0002).await.unwrap();
        client
            .write_onboard_memory_block(0x0002, 0x0010, &[0xDE, 0xAD])
            .await
            .unwrap();

        let reqs = transport.requests();
        assert_eq!(reqs[4].3, vec![0x00, 0x02]);
        assert_eq!(reqs[5].3, vec![0x00, 0x02, 0x00, 0x10, 0x00, 0x02]);
        assert_eq!(&reqs[6].3[..3], &[0xDE, 0xAD, 0xFF]);
    }

    fn build_valid_sector(size: usize, bindings: &[[u8; 4]]) -> Vec<u8> {
        let mut sector = vec![0u8; size];
        sector[0] = 1; // 1000Hz
        for (idx, binding) in bindings.iter().enumerate() {
            let off = ONBOARD_BUTTON_TABLE_OFFSET + idx * ONBOARD_BUTTON_ENTRY_SIZE;
            sector[off..off + 4].copy_from_slice(binding);
        }
        let crc_off = size - 2;
        let [hi, lo] = crc16_ccitt(&sector[..crc_off]).to_be_bytes();
        sector[crc_off] = hi;
        sector[crc_off + 1] = lo;
        sector
    }

    #[test]
    fn button_binding_codec_validates_and_roundtrips() {
        assert_eq!(crc16_ccitt(b"123456789"), 0x29B1);

        assert_eq!(
            encode_onboard_button_binding("button 1").unwrap(),
            [0x80, 0x01, 0x00, 0x01]
        );
        assert_eq!(
            encode_onboard_button_binding("Button 5").unwrap(),
            [0x80, 0x01, 0x00, 0x10]
        );
        assert_eq!(
            encode_onboard_button_binding("dpi_cycle_up").unwrap(),
            [0x90, 0x05, 0x00, 0x00]
        );
        assert_eq!(
            encode_onboard_button_binding("resolution-cycle-down").unwrap(),
            [0x90, 0x04, 0x00, 0x00]
        );
        assert_eq!(
            encode_onboard_button_binding("disabled").unwrap(),
            [0x80, 0x00, 0x00, 0x00]
        );

        assert_eq!(
            decode_onboard_button_binding([0x80, 0x01, 0x00, 0x01]),
            "button 1"
        );
        assert_eq!(
            decode_onboard_button_binding([0x80, 0x01, 0x00, 0x10]),
            "button 5"
        );
        assert_eq!(
            decode_onboard_button_binding([0x90, 0x05, 0x00, 0x00]),
            "dpi_cycle_up"
        );
        assert_eq!(
            decode_onboard_button_binding([0x90, 0x03, 0x00, 0x00]),
            "dpi_cycle_up"
        );
        assert_eq!(
            decode_onboard_button_binding([0x90, 0x04, 0x00, 0x00]),
            "dpi_cycle_down"
        );
        assert_eq!(
            decode_onboard_button_binding([0x80, 0x00, 0x00, 0x00]),
            "disabled"
        );
        assert_eq!(
            decode_onboard_button_binding([0xFF, 0x00, 0x00, 0x00]),
            "disabled"
        );

        // Reject invalid actions
        for bad in ["", "button 0", "button 6", "macro_evil", "button x"] {
            assert!(
                encode_onboard_button_binding(bad).is_err(),
                "expected '{bad}' to be rejected"
            );
        }
    }

    #[test]
    fn patch_onboard_buttons_enforces_crc_bounds_and_noop_diff() {
        let defaults = [
            [0x80, 0x01, 0x00, 0x01],
            [0x80, 0x01, 0x00, 0x02],
            [0x80, 0x01, 0x00, 0x04],
            [0x80, 0x01, 0x00, 0x08],
            [0x80, 0x01, 0x00, 0x10],
            [0x90, 0x05, 0x00, 0x00],
        ];
        let mut sector = build_valid_sector(64, &defaults);

        // No-op returns Ok(false)
        assert!(
            !patch_onboard_buttons_in_sector(&mut sector, 6, &[(5, [0x90, 0x05, 0x00, 0x00])])
                .unwrap()
        );

        // Out-of-bounds button index rejected
        assert!(
            patch_onboard_buttons_in_sector(&mut sector, 6, &[(6, [0x80, 0x00, 0x00, 0x00])])
                .is_err()
        );

        // Valid change updates binding and recomputes valid CRC-16/CCITT
        assert!(
            patch_onboard_buttons_in_sector(&mut sector, 6, &[(4, [0x90, 0x04, 0x00, 0x00])])
                .unwrap()
        );
        let off4 = ONBOARD_BUTTON_TABLE_OFFSET + 4 * ONBOARD_BUTTON_ENTRY_SIZE;
        assert_eq!(&sector[off4..off4 + 4], &[0x90, 0x04, 0x00, 0x00]);
        let crc_off = sector.len() - 2;
        assert_eq!(
            u16::from_be_bytes([sector[crc_off], sector[crc_off + 1]]),
            crc16_ccitt(&sector[..crc_off])
        );

        // Corrupt CRC rejected before patching
        sector[crc_off] ^= 0xFF;
        assert!(
            patch_onboard_buttons_in_sector(&mut sector, 6, &[(0, [0x80, 0x00, 0x00, 0x00])])
                .is_err()
        );
    }

    #[tokio::test]
    async fn client_reads_patches_and_writes_onboard_buttons_atomically() {
        let sector = build_valid_sector(
            64,
            &[
                [0x80, 0x01, 0x00, 0x01],
                [0x80, 0x01, 0x00, 0x02],
                [0x80, 0x01, 0x00, 0x04],
                [0x80, 0x01, 0x00, 0x08],
                [0x80, 0x01, 0x00, 0x10],
                [0x90, 0x05, 0x00, 0x00],
            ],
        );

        let transport = MockHidppTransport::new();
        // Resolve 0x8100 -> 0x0A
        transport.push_frame(0x00, 0x0a, &[0x0A, 0x00, 0x00]);
        // read_onboard_buttons: desc (sector_size=64, 6 buttons), active_sector=1, 4x16B chunks
        transport.push_frame(0x0A, 0x0a, &[1, 1, 1, 3, 1, 6, 4, 0x00, 64, 0, 2]);
        transport.push_frame(0x0A, 0x4a, &[0x00, 0x01]);
        for chunk in sector.chunks(16) {
            transport.push_frame(0x0A, 0x5a, chunk);
        }

        let mut client = HidppClient::new(transport.clone(), G403_HIDPP_TARGET);
        let btns = client.read_onboard_buttons().await.unwrap();
        assert_eq!(btns.len(), 6);
        assert_eq!(btns[0].action, "button 1");
        assert_eq!(btns[4].action, "button 5");
        assert_eq!(btns[5].action, "dpi_cycle_up");

        // No-op prepare returns None without needing write frames
        transport.push_frame(0x0A, 0x0a, &[1, 1, 1, 3, 1, 6, 4, 0x00, 64, 0, 2]);
        transport.push_frame(0x0A, 0x4a, &[0x00, 0x01]);
        for chunk in sector.chunks(16) {
            transport.push_frame(0x0A, 0x5a, chunk);
        }
        assert!(
            client
                .prepare_onboard_buttons_patch(&[(5, "dpi_cycle_up")])
                .await
                .unwrap()
                .is_none()
        );

        // Actual change prepares sector patch and writes atomically (1x fn6 + 4x fn7 + 1x fn8)
        transport.push_frame(0x0A, 0x0a, &[1, 1, 1, 3, 1, 6, 4, 0x00, 64, 0, 2]);
        transport.push_frame(0x0A, 0x4a, &[0x00, 0x01]);
        for chunk in sector.chunks(16) {
            transport.push_frame(0x0A, 0x5a, chunk);
        }
        let (sector_id, patched) = client
            .prepare_onboard_buttons_patch(&[(5, "disabled")])
            .await
            .unwrap()
            .expect("expected sector patch");
        assert_eq!(sector_id, 0x0001);

        transport.push_frame(0x0A, 0x6a, &[]);
        for _ in 0..4 {
            transport.push_frame(0x0A, 0x7a, &[]);
        }
        transport.push_frame(0x0A, 0x8a, &[]);
        client
            .write_onboard_sector(sector_id, &patched)
            .await
            .unwrap();

        let reqs = transport.requests();
        // Last 6 requests are fn6, 4x fn7, fn8
        let tail = &reqs[reqs.len() - 6..];
        assert_eq!(tail[0].2, make_fn_sw(6, DEFAULT_SOFTWARE_ID));
        assert_eq!(tail[0].3, vec![0x00, 0x01, 0x00, 0x00, 0x00, 64]);
        assert_eq!(tail[1].2, make_fn_sw(7, DEFAULT_SOFTWARE_ID));
        assert_eq!(tail[5].2, make_fn_sw(8, DEFAULT_SOFTWARE_ID));
    }

    #[tokio::test]
    async fn onboard_desc_decodes_real_g403_layout_and_rejects_host_mode_sector_zero() {
        let transport = MockHidppTransport::new();
        // Resolve 0x8100 -> 0x0A
        transport.push_frame(0x00, 0x0a, &[0x0A, 0x00, 0x00]);
        // Real G403 HERO 0x8100 fn0 response:
        // mem=1, prof_fmt=1, macro_fmt=1, prof_count=5, prof_oob=1, btn_count=6, sector_count=16, sector_size=256 (0x0100)
        transport.push_frame(0x0A, 0x0a, &[1, 1, 1, 5, 1, 6, 16, 0x01, 0x00, 1, 2]);

        let mut client = HidppClient::new(transport.clone(), G403_HIDPP_TARGET);
        let desc = client.get_onboard_profiles_desc().await.unwrap();
        assert_eq!(desc.profile_count, 5);
        assert_eq!(desc.button_count, 6);
        assert_eq!(desc.sector_size, 256);

        // read_onboard_buttons must reject active_sector=0x0000 cleanly without reading sector 0
        transport.push_frame(0x0A, 0x0a, &[1, 1, 1, 5, 1, 6, 16, 0x01, 0x00, 1, 2]);
        transport.push_frame(0x0A, 0x4a, &[0x00, 0x00]);
        let err = client.read_onboard_buttons().await.unwrap_err();
        assert!(matches!(err, LogiHubError::Unsupported(msg) if msg.contains("host mode")));
        assert_eq!(transport.requests().len(), 4);
    }

    #[test]
    fn g403_buttons_1_to_5_and_dpi_cycle_up_roundtrip_big_endian() {
        let hw_bytes: [([u8; 4], &str); 6] = [
            ([0x80, 0x01, 0x00, 0x01], "button 1"),
            ([0x80, 0x01, 0x00, 0x02], "button 2"),
            ([0x80, 0x01, 0x00, 0x04], "button 3"),
            ([0x80, 0x01, 0x00, 0x08], "button 4"),
            ([0x80, 0x01, 0x00, 0x10], "button 5"),
            ([0x90, 0x05, 0x00, 0x00], "dpi_cycle_up"),
        ];
        for (raw, expected) in hw_bytes {
            let decoded = decode_onboard_button_binding(raw);
            assert_eq!(decoded, expected);
            let re_encoded = encode_onboard_button_binding(&decoded).unwrap();
            assert_eq!(re_encoded, raw);
        }
    }

    #[test]
    fn rgb_8071_cluster_payloads_match_spec_across_both_zones() {
        for zone in [0u8, 1u8] {
            let off = build_8071_cluster_effect_params(zone, RgbEffect::Off, (255, 0, 0), 5, 100);
            assert_eq!(off[0], zone);
            assert_eq!(off[1], 0x00);
            assert_eq!(&off[2..12], &[0u8; 10]);
            assert_eq!(off[12], 0x01);

            let zero_bright =
                build_8071_cluster_effect_params(zone, RgbEffect::Cycle, (255, 255, 255), 5, 0);
            assert_eq!(zero_bright[0], zone);
            assert_eq!(zero_bright[1], 0x00);
            assert_eq!(zero_bright[12], 0x01);

            let fixed =
                build_8071_cluster_effect_params(zone, RgbEffect::Fixed, (200, 100, 50), 5, 50);
            assert_eq!(fixed[0], zone);
            assert_eq!(fixed[1], 0x01);
            assert_eq!(&fixed[2..5], &[100, 50, 25]);
            assert_eq!(fixed[12], 0x01);

            let breathing = build_8071_cluster_effect_params(
                zone,
                RgbEffect::Breathing,
                (0x12, 0x34, 0x56),
                6,
                75,
            );
            assert_eq!(breathing[0], zone);
            assert_eq!(breathing[1], 0x02);
            assert_eq!(&breathing[2..5], &[0x12, 0x34, 0x56]);
            assert_eq!(&breathing[5..7], &[0x13, 0x88]); // 5000 ms BE
            assert_eq!(breathing[7], 0x00); // waveform = 0x00
            assert_eq!(breathing[8], 75); // brightness 1..=100
            assert_eq!(breathing[12], 0x01);

            let cycle = build_8071_cluster_effect_params(zone, RgbEffect::Cycle, (0, 0, 0), 10, 60);
            assert_eq!(cycle[0], zone);
            assert_eq!(cycle[1], 0x03);
            assert_eq!(&cycle[2..7], &[0u8; 5]); // 5 bytes padding
            assert_eq!(&cycle[7..9], &[0x03, 0xE8]); // 1000 ms BE
            assert_eq!(cycle[9], 60); // brightness (never 0)
            assert_eq!(cycle[12], 0x01);
        }
    }

    #[tokio::test]
    async fn rgb_8071_propagates_hidpp_error_and_retries_control_mode() {
        let t = MockHidppTransport::new();
        t.push_frame(0x00, 0x0a, &[0x09, 0x00, 0x00]); // 0x8071 -> 0x09
        t.push_frame(0x09, 0x0a, &[0xFF, 0x00, 0x02]); // 2 zones
        t.push_err(LogiHubError::Hardware(
            "HID++ 2.0 (0xff) error 0x02 (invalid argument) for feature 0x09 fn_sw 0x5a".into(),
        ));
        t.push_frame(0x09, 0x5a, &[]); // retry fn 5 with [0x01] succeeds
        t.push_err(LogiHubError::Hardware(
            "HID++ 2.0 (0xff) error 0x04 (hardware error) for feature 0x09 fn_sw 0x1a".into(),
        ));

        let mut client = HidppClient::new(t.clone(), G403_HIDPP_TARGET);
        let cfg = RgbConfig {
            enabled: true,
            effect: RgbEffect::Cycle,
            speed: 5,
            brightness: 80,
            ..RgbConfig::default()
        };
        let err = client.set_rgb(&cfg).await.unwrap_err();
        assert!(matches!(err, LogiHubError::Hardware(msg) if msg.contains("0x04")));
        let reqs = t.requests();
        assert_eq!(reqs[2].3, vec![0x01, 0x01]);
        assert_eq!(reqs[3].3, vec![0x01]);
    }

    #[test]
    fn g403_8070_table_resolves_cycle_idx_2_and_breathing_idx_3() {
        let g403_table = [(0u8, 0x0000u16), (1, 0x0001), (2, 0x0003), (3, 0x000A)];
        assert_eq!(
            resolve_8070_effect_index_from_table(&g403_table, RgbEffect::Off),
            0
        );
        assert_eq!(
            resolve_8070_effect_index_from_table(&g403_table, RgbEffect::Fixed),
            1
        );
        assert_eq!(
            resolve_8070_effect_index_from_table(&g403_table, RgbEffect::Cycle),
            2
        );
        assert_eq!(
            resolve_8070_effect_index_from_table(&g403_table, RgbEffect::Breathing),
            3
        );

        let cycle = build_8070_effect_params(0, 2, RgbEffect::Cycle, (0, 0, 0), 8, 100);
        assert_eq!(cycle[0], 0x00);
        assert_eq!(cycle[1], 0x02);
        assert_eq!(&cycle[2..7], &[0, 0, 0, 0, 0]);
        assert_eq!(
            u16::from_be_bytes([cycle[7], cycle[8]]),
            speed_to_period_ms(8)
        );
        assert_eq!(cycle[9], 100);
        assert_eq!(cycle[12], 0x01);

        let breathing =
            build_8070_effect_params(1, 3, RgbEffect::Breathing, (0xFF, 0x00, 0x00), 8, 80);
        assert_eq!(breathing[0], 0x01);
        assert_eq!(breathing[1], 0x03);
        assert_eq!(&breathing[2..5], &[0xFF, 0x00, 0x00]);
        assert_eq!(
            u16::from_be_bytes([breathing[5], breathing[6]]),
            speed_to_period_ms(8)
        );
        assert_eq!(breathing[7], 0x00);
        assert_eq!(breathing[8], 80);
        assert_eq!(breathing[12], 0x01);
    }

    #[test]
    fn parse_g403_async_frame_decodes_physical_dpi_cycle_events() {
        for stage in 0u8..5 {
            let mut frame = [0u8; 20];
            frame[0] = 0x11;
            frame[1] = 0xff;
            frame[2] = 0x0f;
            frame[3] = 0x10;
            frame[4] = stage;
            assert_eq!(
                parse_g403_async_frame(&frame, 0x0f),
                Some(G403AsyncEvent::DpiStageChanged(stage))
            );
        }
        // Reject out-of-range stage or non-event sw_id
        let bad = [
            0x11, 0xff, 0x0f, 0x1a, 0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ];
        assert_eq!(parse_g403_async_frame(&bad, 0x0f), None);
        let oob = [
            0x11, 0xff, 0x0f, 0x10, 0x09, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ];
        assert_eq!(parse_g403_async_frame(&oob, 0x0f), None);
    }
}
