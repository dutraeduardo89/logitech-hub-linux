//! Shared RGB color parsing and battery-reactive lighting helpers.

use pineapple_core::error::PineappleError;
use pineapple_core::models::{BatteryState, ChargingState, RgbConfig, RgbEffect};

/// Normalizes `enabled` and `battery_reactive` flags to match `cfg.effect`.
pub fn normalize_rgb_config(mut cfg: RgbConfig) -> RgbConfig {
    cfg.battery_reactive = cfg.effect == RgbEffect::BatteryReactive;
    cfg.enabled = cfg.effect != RgbEffect::Off;
    cfg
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
