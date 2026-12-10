//! Shared RGB color parsing and battery-reactive lighting helpers.

use logihub_core::error::LogiHubError;
use logihub_core::models::{BatteryState, ChargingState, RgbConfig, RgbEffect};

/// Maps UI animation speed (`1..=10`) to an exact hardware period in milliseconds (`10000..=1000`).
///
/// Both G403 (`ratbagd` `EffectDuration`, HID++ `0x8071`/`0x8070`) and G733 (HID++ `0x8070`)
/// share this single mapping so `Breathing` and `Cycle` animations stay locked at the same cadence.
pub fn speed_to_period_ms(speed: u8) -> u16 {
    11_000 - u16::from(speed.clamp(1, 10)) * 1_000
}

/// Sanitizes an [`RgbConfig`] for cross-device LIGHTSYNC synchronization.
///
/// Forces `battery_reactive = false` on synced themes so background G733 battery polls do not
/// overwrite the color/effect shared with the mouse. If `cfg.effect` is `BatteryReactive`,
/// falls back to `fallback` (if non-reactive) or `RgbEffect::Fixed`.
pub fn sanitize_synced_rgb(mut cfg: RgbConfig, fallback: Option<&RgbConfig>) -> RgbConfig {
    if cfg.effect == RgbEffect::BatteryReactive {
        if let Some(fb) = fallback.filter(|f| f.effect != RgbEffect::BatteryReactive) {
            cfg = fb.clone();
        } else {
            cfg.effect = RgbEffect::Fixed;
        }
    }
    cfg.battery_reactive = false;
    normalize_rgb_config(cfg)
}

/// Normalizes `enabled`, `brightness`, `speed`, and `battery_reactive` flags to match `cfg.effect`.
pub fn normalize_rgb_config(mut cfg: RgbConfig) -> RgbConfig {
    cfg.speed = cfg.speed.clamp(1, 10);
    cfg.brightness = cfg.brightness.min(100);
    cfg.battery_reactive = cfg.effect == RgbEffect::BatteryReactive;
    cfg.enabled = cfg.effect != RgbEffect::Off && cfg.brightness > 0;
    if let Some(ref mut sec) = cfg.secondary_color_hex {
        let trimmed = sec.trim().to_string();
        if trimmed.is_empty() {
            cfg.secondary_color_hex = None;
        } else {
            *sec = trimmed.to_ascii_uppercase();
        }
    }
    cfg
}

/// Scales an `(r, g, b)` tuple by a `0..=100` brightness percentage.
pub fn scale_rgb_brightness(rgb: (u8, u8, u8), brightness: u8) -> (u8, u8, u8) {
    let pct = u16::from(brightness.min(100));
    (
        ((u16::from(rgb.0) * pct) / 100) as u8,
        ((u16::from(rgb.1) * pct) / 100) as u8,
        ((u16::from(rgb.2) * pct) / 100) as u8,
    )
}

/// Parses `#RRGGBB` or `RRGGBB` into `(r, g, b)` bytes.
pub fn parse_hex_color(hex: &str) -> Result<(u8, u8, u8), LogiHubError> {
    let trimmed = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
    if trimmed.len() != 6 {
        return Err(LogiHubError::Config(format!(
            "invalid hex color '{hex}' (expected #RRGGBB)"
        )));
    }
    let r = u8::from_str_radix(&trimmed[0..2], 16)
        .map_err(|_| LogiHubError::Config(format!("invalid hex color '{hex}'")))?;
    let g = u8::from_str_radix(&trimmed[2..4], 16)
        .map_err(|_| LogiHubError::Config(format!("invalid hex color '{hex}'")))?;
    let b = u8::from_str_radix(&trimmed[4..6], 16)
        .map_err(|_| LogiHubError::Config(format!("invalid hex color '{hex}'")))?;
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
            brightness: fallback.brightness,
            sync_zones: true,
            secondary_color_hex: None,
        };
    }
    if battery.charging == ChargingState::Charging {
        return RgbConfig {
            enabled: true,
            effect: RgbEffect::Breathing,
            color_hex: "#00FF00".to_string(),
            speed: 4,
            battery_reactive: true,
            brightness: fallback.brightness,
            sync_zones: true,
            secondary_color_hex: None,
        };
    }
    if battery.percentage.is_some_and(|pct| pct < 15) {
        return RgbConfig {
            enabled: true,
            effect: RgbEffect::Breathing,
            color_hex: "#FF0000".to_string(),
            speed: 8,
            battery_reactive: true,
            brightness: fallback.brightness,
            sync_zones: true,
            secondary_color_hex: None,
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

    #[test]
    fn speed_to_period_ms_clamps_and_decreases_monotonically() {
        assert_eq!(speed_to_period_ms(0), 10_000);
        assert_eq!(speed_to_period_ms(1), 10_000);
        assert_eq!(speed_to_period_ms(5), 6_000);
        assert_eq!(speed_to_period_ms(10), 1_000);
        assert_eq!(speed_to_period_ms(255), 1_000);

        for s in 1..10 {
            assert!(speed_to_period_ms(s) > speed_to_period_ms(s + 1));
        }
    }

    #[test]
    fn sanitize_synced_rgb_clears_battery_reactive_and_handles_fallback() {
        let reactive = RgbConfig {
            enabled: true,
            effect: RgbEffect::BatteryReactive,
            color_hex: "#00FF00".into(),
            speed: 5,
            battery_reactive: true,
            brightness: 80,
            sync_zones: true,
            secondary_color_hex: None,
        };
        let fallback = RgbConfig {
            enabled: true,
            effect: RgbEffect::Cycle,
            color_hex: "#FF2A54".into(),
            speed: 8,
            battery_reactive: false,
            brightness: 90,
            sync_zones: true,
            secondary_color_hex: None,
        };

        let with_fb = sanitize_synced_rgb(reactive.clone(), Some(&fallback));
        assert_eq!(with_fb.effect, RgbEffect::Cycle);
        assert!(!with_fb.battery_reactive);

        let without_fb = sanitize_synced_rgb(reactive, None);
        assert_eq!(without_fb.effect, RgbEffect::Fixed);
        assert!(!without_fb.battery_reactive);
    }
}
