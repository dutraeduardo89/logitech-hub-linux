//! OpenRGB SDK TCP client (`127.0.0.1:6742`) and battery-reactive lighting logic.

use std::time::Duration;

use pineapple_core::error::PineappleError;
use pineapple_core::models::{BatteryState, ChargingState, LedZone, RgbConfig, RgbEffect};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

/// Default OpenRGB SDK server address.
#[allow(dead_code)]
pub const DEFAULT_OPENRGB_ADDR: &str = "127.0.0.1:6742";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const IO_TIMEOUT: Duration = Duration::from_secs(2);
const OPENRGB_PROTOCOL_VERSION: u32 = 3;

#[allow(dead_code)]
const PKT_REQUEST_CONTROLLER_COUNT: u32 = 0;
#[allow(dead_code)]
const PKT_REQUEST_CONTROLLER_DATA: u32 = 1;
#[allow(dead_code)]
const PKT_REQUEST_PROTOCOL_VERSION: u32 = 40;
#[allow(dead_code)]
const PKT_SET_CLIENT_NAME: u32 = 50;
#[allow(dead_code)]
const PKT_UPDATE_LEDS: u32 = 1050;
#[allow(dead_code)]
const PKT_SET_CUSTOM_MODE: u32 = 1052;
#[allow(dead_code)]
const PKT_UPDATE_MODE: u32 = 1100;

/// Discovered OpenRGB mode metadata.
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRgbMode {
    /// Zero-based mode index.
    pub id: u32,
    /// Mode name reported by OpenRGB.
    pub name: String,
    /// Mode capability flags.
    pub flags: u32,
    /// Minimum speed value.
    pub speed_min: u32,
    /// Maximum speed value.
    pub speed_max: u32,
}

/// Discovered OpenRGB controller summary.
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRgbDeviceInfo {
    /// OpenRGB controller index.
    pub index: u32,
    /// Controller name.
    pub name: String,
    /// Discovered LED zones.
    pub zones: Vec<LedZone>,
    /// Supported modes.
    pub modes: Vec<OpenRgbMode>,
    /// Total LED count on the controller.
    pub led_count: u16,
}

/// Parses `#RRGGBB` or `RRGGBB` into `(r, g, b)` bytes.
pub fn parse_hex_color(hex: &str) -> Result<(u8, u8, u8), PineappleError> {
    let trimmed = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
    if trimmed.len() != 6 {
        return Err(PineappleError::Config(format!(
            "invalid hex color '{hex}' (expected #RRGGBB)"
        )));
    }
    let r = u8::from_str_radix(&trimmed[0..2], 16)
        .map_err(|_| PineappleError::Config(format!("invalid hex color '{hex}'")))?;
    let g = u8::from_str_radix(&trimmed[2..4], 16)
        .map_err(|_| PineappleError::Config(format!("invalid hex color '{hex}'")))?;
    let b = u8::from_str_radix(&trimmed[4..6], 16)
        .map_err(|_| PineappleError::Config(format!("invalid hex color '{hex}'")))?;
    Ok((r, g, b))
}

/// Computes the effective RGB configuration for battery-reactive mode.
pub fn battery_reactive_rgb(battery: &BatteryState, fallback: &RgbConfig) -> RgbConfig {
    if battery.charging == ChargingState::Full {
        return RgbConfig {
            enabled: true,
            effect: RgbEffect::Fixed,
            color_hex: "#00FF00".to_string(),
            speed: fallback.speed,
            battery_reactive: true,
        };
    }
    if battery.charging == ChargingState::Charging {
        return RgbConfig {
            enabled: true,
            effect: RgbEffect::Breathing,
            color_hex: "#00FF00".to_string(),
            speed: 4,
            battery_reactive: true,
        };
    }
    if battery.percentage.is_some_and(|pct| pct < 15) {
        return RgbConfig {
            enabled: true,
            effect: RgbEffect::Breathing,
            color_hex: "#FF0000".to_string(),
            speed: 8,
            battery_reactive: true,
        };
    }
    fallback.clone()
}

/// Encodes a 16-byte OpenRGB SDK packet header + payload.
pub fn encode_packet(device_id: u32, packet_id: u32, payload: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(16 + payload.len());
    buf.extend_from_slice(b"ORGB");
    buf.extend_from_slice(&device_id.to_le_bytes());
    buf.extend_from_slice(&packet_id.to_le_bytes());
    buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    buf.extend_from_slice(payload);
    buf
}

/// TCP client for a local OpenRGB SDK server (optional fallback).
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct OpenRgbClient {
    addr: String,
}

impl Default for OpenRgbClient {
    fn default() -> Self {
        Self::new(DEFAULT_OPENRGB_ADDR)
    }
}

#[allow(dead_code)]
impl OpenRgbClient {
    /// Creates an OpenRGB client targeting `addr` (e.g. `127.0.0.1:6742`).
    pub fn new(addr: impl Into<String>) -> Self {
        Self { addr: addr.into() }
    }

    /// Applies `config` to the controller matching `device_key` (`"g733"` or `"g403"`).
    pub async fn apply_rgb(
        &self,
        device_key: &str,
        config: &RgbConfig,
        battery: Option<&BatteryState>,
    ) -> Result<(), PineappleError> {
        let effective = if config.effect == RgbEffect::BatteryReactive
            || (device_key.eq_ignore_ascii_case("g733") && config.battery_reactive)
        {
            battery
                .map(|b| battery_reactive_rgb(b, config))
                .unwrap_or_else(|| config.clone())
        } else {
            config.clone()
        };

        let (r, g, b) = if !effective.enabled || effective.effect == RgbEffect::Off {
            (0u8, 0u8, 0u8)
        } else {
            parse_hex_color(&effective.color_hex)?
        };

        let mut stream = self.connect_and_handshake().await?;
        let count = request_controller_count(&mut stream).await?;
        let needle = match device_key.to_ascii_lowercase().as_str() {
            "g733" => "g733",
            "g403" => "g403",
            other => {
                return Err(PineappleError::Unsupported(format!(
                    "unknown RGB device '{other}'"
                )));
            }
        };

        let mut matched = None;
        for idx in 0..count {
            if let Ok(info) = request_controller_data(&mut stream, idx).await
                && info.name.to_ascii_lowercase().contains(needle)
            {
                matched = Some(info);
                break;
            }
        }

        let dev = matched.ok_or_else(|| {
            PineappleError::DeviceNotFound(format!(
                "device '{device_key}' not found in OpenRGB server"
            ))
        })?;
        tracing::debug!(device = %dev.name, zones = dev.zones.len(), "applying OpenRGB settings");

        let target_mode_name = match effective.effect {
            RgbEffect::Fixed => "direct",
            RgbEffect::Breathing => "breathing",
            RgbEffect::Cycle => "spectrum cycle",
            RgbEffect::Off => "off",
            RgbEffect::BatteryReactive => "static",
        };

        if let Some(mode) = dev.modes.iter().find(|m| {
            let lower = m.name.to_ascii_lowercase();
            lower == target_mode_name
                || (effective.effect == RgbEffect::Fixed && lower == "static")
                || (effective.effect == RgbEffect::Cycle && lower.contains("cycle"))
        }) {
            send_update_mode(&mut stream, dev.index, mode, (r, g, b), effective.speed).await?;
        }

        send_packet(&mut stream, dev.index, PKT_SET_CUSTOM_MODE, &[]).await?;
        let led_count = dev.led_count.max(1) as usize;
        let mut payload = Vec::with_capacity(4 + 2 + led_count * 4);
        payload.extend_from_slice(&((2 + led_count * 4) as u32).to_le_bytes());
        payload.extend_from_slice(&(led_count as u16).to_le_bytes());
        for _ in 0..led_count {
            payload.extend_from_slice(&[r, g, b, 0]);
        }
        send_packet(&mut stream, dev.index, PKT_UPDATE_LEDS, &payload).await
    }

    async fn connect_and_handshake(&self) -> Result<TcpStream, PineappleError> {
        let mut stream = timeout(CONNECT_TIMEOUT, TcpStream::connect(&self.addr))
            .await
            .map_err(|_| {
                PineappleError::Hardware(format!(
                    "timed out connecting to OpenRGB server at {}",
                    self.addr
                ))
            })?
            .map_err(|err| {
                PineappleError::Hardware(format!(
                    "OpenRGB server unavailable at {}: {err}",
                    self.addr
                ))
            })?;

        send_packet(
            &mut stream,
            0,
            PKT_REQUEST_PROTOCOL_VERSION,
            &OPENRGB_PROTOCOL_VERSION.to_le_bytes(),
        )
        .await?;
        let _ = read_packet(&mut stream).await;

        let mut name_bytes = b"pineapple-hub\0".to_vec();
        send_packet(&mut stream, 0, PKT_SET_CLIENT_NAME, &name_bytes).await?;
        name_bytes.clear();

        Ok(stream)
    }
}

#[allow(dead_code)]
async fn send_packet(
    stream: &mut TcpStream,
    device_id: u32,
    packet_id: u32,
    payload: &[u8],
) -> Result<(), PineappleError> {
    let packet = encode_packet(device_id, packet_id, payload);
    timeout(IO_TIMEOUT, stream.write_all(&packet))
        .await
        .map_err(|_| PineappleError::Hardware("OpenRGB write timed out".into()))?
        .map_err(|err| PineappleError::Hardware(format!("OpenRGB write failed: {err}")))
}

#[allow(dead_code)]
async fn read_packet(stream: &mut TcpStream) -> Result<(u32, u32, Vec<u8>), PineappleError> {
    let mut header = [0u8; 16];
    timeout(IO_TIMEOUT, stream.read_exact(&mut header))
        .await
        .map_err(|_| PineappleError::Hardware("OpenRGB read timed out".into()))?
        .map_err(|err| PineappleError::Hardware(format!("OpenRGB read failed: {err}")))?;

    if &header[0..4] != b"ORGB" {
        return Err(PineappleError::Hardware(
            "invalid OpenRGB packet magic".into(),
        ));
    }

    let device_id = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    let packet_id = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
    let len = u32::from_le_bytes([header[12], header[13], header[14], header[15]]) as usize;
    if len > 1024 * 1024 {
        return Err(PineappleError::Hardware(
            "OpenRGB response exceeded 1 MiB limit".into(),
        ));
    }

    let mut payload = vec![0u8; len];
    if len > 0 {
        timeout(IO_TIMEOUT, stream.read_exact(&mut payload))
            .await
            .map_err(|_| PineappleError::Hardware("OpenRGB payload read timed out".into()))?
            .map_err(|err| {
                PineappleError::Hardware(format!("OpenRGB payload read failed: {err}"))
            })?;
    }

    Ok((device_id, packet_id, payload))
}

#[allow(dead_code)]
async fn request_controller_count(stream: &mut TcpStream) -> Result<u32, PineappleError> {
    send_packet(stream, 0, PKT_REQUEST_CONTROLLER_COUNT, &[]).await?;
    let (_dev, _pkt, data) = read_packet(stream).await?;
    if data.len() < 4 {
        return Err(PineappleError::Hardware(
            "truncated OpenRGB controller count".into(),
        ));
    }
    Ok(u32::from_le_bytes([data[0], data[1], data[2], data[3]]))
}

#[allow(dead_code)]
async fn request_controller_data(
    stream: &mut TcpStream,
    index: u32,
) -> Result<OpenRgbDeviceInfo, PineappleError> {
    send_packet(
        stream,
        index,
        PKT_REQUEST_CONTROLLER_DATA,
        &OPENRGB_PROTOCOL_VERSION.to_le_bytes(),
    )
    .await?;
    let (_dev, _pkt, data) = read_packet(stream).await?;
    parse_controller_data(index, &data)
}

#[allow(dead_code)]
async fn send_update_mode(
    stream: &mut TcpStream,
    device_id: u32,
    mode: &OpenRgbMode,
    rgb: (u8, u8, u8),
    speed: u8,
) -> Result<(), PineappleError> {
    let mapped_speed = if mode.speed_max > mode.speed_min {
        let span = mode.speed_max - mode.speed_min;
        mode.speed_min + (span * u32::from(speed.clamp(1, 10) - 1)) / 9
    } else {
        mode.speed_min
    };

    let mut body = Vec::new();
    body.extend_from_slice(&mode.id.to_le_bytes());
    write_str(&mut body, &mode.name);
    body.extend_from_slice(&0i32.to_le_bytes()); // mode value
    body.extend_from_slice(&mode.flags.to_le_bytes());
    body.extend_from_slice(&mode.speed_min.to_le_bytes());
    body.extend_from_slice(&mode.speed_max.to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes()); // brightness_min
    body.extend_from_slice(&0u32.to_le_bytes()); // brightness_max
    body.extend_from_slice(&1u32.to_le_bytes()); // colors_min
    body.extend_from_slice(&1u32.to_le_bytes()); // colors_max
    body.extend_from_slice(&mapped_speed.to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes()); // brightness
    body.extend_from_slice(&0u32.to_le_bytes()); // direction
    body.extend_from_slice(&1u32.to_le_bytes()); // color_mode (MODE_COLORS_PER_LED)
    body.extend_from_slice(&1u16.to_le_bytes()); // 1 mode color
    body.extend_from_slice(&[rgb.0, rgb.1, rgb.2, 0]);

    let mut framed = Vec::with_capacity(4 + body.len());
    framed.extend_from_slice(&((4 + body.len()) as u32).to_le_bytes());
    framed.extend_from_slice(&body);
    send_packet(stream, device_id, PKT_UPDATE_MODE, &framed).await
}

#[allow(dead_code)]
fn write_str(buf: &mut Vec<u8>, text: &str) {
    let bytes = text.as_bytes();
    buf.extend_from_slice(&((bytes.len() + 1) as u16).to_le_bytes());
    buf.extend_from_slice(bytes);
    buf.push(0);
}

#[allow(dead_code)]
fn parse_controller_data(index: u32, data: &[u8]) -> Result<OpenRgbDeviceInfo, PineappleError> {
    let mut cursor = 0usize;
    let _data_size = read_u32(data, &mut cursor)?;
    let _device_type = read_u32(data, &mut cursor)?;
    let name = read_str(data, &mut cursor)?;
    let _vendor = read_str(data, &mut cursor)?;
    let _description = read_str(data, &mut cursor)?;
    let _version = read_str(data, &mut cursor)?;
    let _serial = read_str(data, &mut cursor)?;
    let _location = read_str(data, &mut cursor)?;

    let num_modes = read_u16(data, &mut cursor)? as usize;
    let _active_mode = read_u32(data, &mut cursor)?;
    let mut modes = Vec::with_capacity(num_modes.min(64));
    for id in 0..num_modes {
        let mode_name = read_str(data, &mut cursor)?;
        let _value = read_u32(data, &mut cursor)?;
        let flags = read_u32(data, &mut cursor)?;
        let speed_min = read_u32(data, &mut cursor)?;
        let speed_max = read_u32(data, &mut cursor)?;
        let _brightness_min = read_u32(data, &mut cursor)?;
        let _brightness_max = read_u32(data, &mut cursor)?;
        let _colors_min = read_u32(data, &mut cursor)?;
        let _colors_max = read_u32(data, &mut cursor)?;
        let _speed = read_u32(data, &mut cursor)?;
        let _brightness = read_u32(data, &mut cursor)?;
        let _direction = read_u32(data, &mut cursor)?;
        let _color_mode = read_u32(data, &mut cursor)?;
        let num_colors = read_u16(data, &mut cursor)? as usize;
        skip_bytes(data, &mut cursor, num_colors * 4)?;
        modes.push(OpenRgbMode {
            id: id as u32,
            name: mode_name,
            flags,
            speed_min,
            speed_max,
        });
    }

    let num_zones = read_u16(data, &mut cursor)? as usize;
    let mut zones = Vec::with_capacity(num_zones.min(64));
    for zone_idx in 0..num_zones {
        let zname = read_str(data, &mut cursor)?;
        let _ztype = read_u32(data, &mut cursor)?;
        let _leds_min = read_u32(data, &mut cursor)?;
        let _leds_max = read_u32(data, &mut cursor)?;
        let _leds_count = read_u32(data, &mut cursor)?;
        let matrix_len = read_u16(data, &mut cursor)? as usize;
        skip_bytes(data, &mut cursor, matrix_len)?;
        zones.push(LedZone {
            id: zone_idx.to_string(),
            name: zname,
        });
    }

    let led_count = read_u16(data, &mut cursor).unwrap_or(1);

    Ok(OpenRgbDeviceInfo {
        index,
        name,
        zones,
        modes,
        led_count,
    })
}

#[allow(dead_code)]
fn read_u16(data: &[u8], cursor: &mut usize) -> Result<u16, PineappleError> {
    if *cursor + 2 > data.len() {
        return Err(PineappleError::Hardware(
            "truncated OpenRGB controller data (u16)".into(),
        ));
    }
    let v = u16::from_le_bytes([data[*cursor], data[*cursor + 1]]);
    *cursor += 2;
    Ok(v)
}

#[allow(dead_code)]
fn read_u32(data: &[u8], cursor: &mut usize) -> Result<u32, PineappleError> {
    if *cursor + 4 > data.len() {
        return Err(PineappleError::Hardware(
            "truncated OpenRGB controller data (u32)".into(),
        ));
    }
    let v = u32::from_le_bytes([
        data[*cursor],
        data[*cursor + 1],
        data[*cursor + 2],
        data[*cursor + 3],
    ]);
    *cursor += 4;
    Ok(v)
}

#[allow(dead_code)]
fn read_str(data: &[u8], cursor: &mut usize) -> Result<String, PineappleError> {
    let len = read_u16(data, cursor)? as usize;
    if *cursor + len > data.len() {
        return Err(PineappleError::Hardware(
            "truncated OpenRGB controller data (str)".into(),
        ));
    }
    let slice = &data[*cursor..*cursor + len];
    *cursor += len;
    let trimmed = slice.strip_suffix(&[0]).unwrap_or(slice);
    Ok(String::from_utf8_lossy(trimmed).into_owned())
}

#[allow(dead_code)]
fn skip_bytes(data: &[u8], cursor: &mut usize, count: usize) -> Result<(), PineappleError> {
    if *cursor + count > data.len() {
        return Err(PineappleError::Hardware(
            "truncated OpenRGB controller data (skip)".into(),
        ));
    }
    *cursor += count;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn hex_color_parsing() {
        assert_eq!(parse_hex_color("#FFAA00").unwrap(), (255, 170, 0));
        assert_eq!(parse_hex_color("00b4d8").unwrap(), (0, 180, 216));
        assert!(parse_hex_color("#GGGGGG").is_err());
        assert!(parse_hex_color("#123").is_err());
    }

    #[test]
    fn battery_reactive_states() {
        let fallback = RgbConfig::default();

        let full = battery_reactive_rgb(
            &BatteryState {
                charging: ChargingState::Full,
                percentage: Some(100),
                ..Default::default()
            },
            &fallback,
        );
        assert_eq!(full.color_hex, "#00FF00");
        assert_eq!(full.effect, RgbEffect::Fixed);

        let charging = battery_reactive_rgb(
            &BatteryState {
                charging: ChargingState::Charging,
                percentage: Some(50),
                ..Default::default()
            },
            &fallback,
        );
        assert_eq!(charging.color_hex, "#00FF00");
        assert_eq!(charging.effect, RgbEffect::Breathing);

        let low = battery_reactive_rgb(
            &BatteryState {
                charging: ChargingState::Discharging,
                percentage: Some(10),
                ..Default::default()
            },
            &fallback,
        );
        assert_eq!(low.color_hex, "#FF0000");
        assert_eq!(low.effect, RgbEffect::Breathing);

        let normal = battery_reactive_rgb(
            &BatteryState {
                charging: ChargingState::Discharging,
                percentage: Some(75),
                ..Default::default()
            },
            &fallback,
        );
        assert_eq!(normal, fallback);
    }

    #[test]
    fn packet_framing_header() {
        let pkt = encode_packet(2, PKT_UPDATE_LEDS, &[1, 2, 3]);
        assert_eq!(&pkt[0..4], b"ORGB");
        assert_eq!(u32::from_le_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]), 2);
        assert_eq!(
            u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]),
            PKT_UPDATE_LEDS
        );
        assert_eq!(u32::from_le_bytes([pkt[12], pkt[13], pkt[14], pkt[15]]), 3);
        assert_eq!(&pkt[16..], &[1, 2, 3]);
    }

    fn build_mock_controller_data(name: &str) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&0u32.to_le_bytes()); // data_size placeholder
        body.extend_from_slice(&0u32.to_le_bytes()); // device_type
        write_str(&mut body, name);
        write_str(&mut body, "Logitech");
        write_str(&mut body, "Mock device");
        write_str(&mut body, "1.0");
        write_str(&mut body, "0001");
        write_str(&mut body, "HID");
        body.extend_from_slice(&0u16.to_le_bytes()); // num_modes
        body.extend_from_slice(&0u32.to_le_bytes()); // active_mode
        body.extend_from_slice(&1u16.to_le_bytes()); // num_zones
        write_str(&mut body, "Logo");
        body.extend_from_slice(&0u32.to_le_bytes()); // ztype
        body.extend_from_slice(&1u32.to_le_bytes()); // min
        body.extend_from_slice(&1u32.to_le_bytes()); // max
        body.extend_from_slice(&1u32.to_le_bytes()); // count
        body.extend_from_slice(&0u16.to_le_bytes()); // matrix_len
        body.extend_from_slice(&1u16.to_le_bytes()); // led_count
        body
    }

    #[tokio::test]
    async fn offline_openrgb_returns_hardware_error() {
        let client = OpenRgbClient::new("127.0.0.1:1");
        let err = client
            .apply_rgb("g733", &RgbConfig::default(), None)
            .await
            .unwrap_err();
        assert!(matches!(err, PineappleError::Hardware(_)));
    }

    #[tokio::test]
    async fn mock_openrgb_server_applies_leds() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut updated = false;
            while let Ok((_dev, pkt_id, _data)) = read_packet(&mut sock).await {
                match pkt_id {
                    PKT_REQUEST_PROTOCOL_VERSION => {
                        send_packet(
                            &mut sock,
                            0,
                            PKT_REQUEST_PROTOCOL_VERSION,
                            &3u32.to_le_bytes(),
                        )
                        .await
                        .unwrap();
                    }
                    PKT_REQUEST_CONTROLLER_COUNT => {
                        send_packet(
                            &mut sock,
                            0,
                            PKT_REQUEST_CONTROLLER_COUNT,
                            &1u32.to_le_bytes(),
                        )
                        .await
                        .unwrap();
                    }
                    PKT_REQUEST_CONTROLLER_DATA => {
                        let payload = build_mock_controller_data("Logitech G403 HERO");
                        send_packet(&mut sock, 0, PKT_REQUEST_CONTROLLER_DATA, &payload)
                            .await
                            .unwrap();
                    }
                    PKT_UPDATE_LEDS => {
                        updated = true;
                        break;
                    }
                    _ => {}
                }
            }
            assert!(updated);
        });

        let client = OpenRgbClient::new(addr.to_string());
        client
            .apply_rgb("g403", &RgbConfig::default(), None)
            .await
            .expect("apply_rgb against mock server");
        server.await.unwrap();
    }
}
