//! Pure UI formatting and input-parsing helpers for `logihub-gui`.

use std::fmt;

use pineapple_core::models::{AudioNode, RgbEffect};

/// Selectable RGB effect wrapper implementing `Display` for `iced` pick lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RgbEffectOption(pub RgbEffect);

impl fmt::Display for RgbEffectOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(rgb_effect_label(self.0))
    }
}

/// Selectable PipeWire audio sink/source wrapper for `iced` pick lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioNodeOption(pub AudioNode);

impl fmt::Display for AudioNodeOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_default {
            write!(f, "* {}", self.0.name)
        } else {
            write!(f, "  {}", self.0.name)
        }
    }
}

/// Returns supported G403 button remapping actions for `iced` pick lists.
pub fn button_action_options() -> Vec<String> {
    vec![
        "button 1".to_string(),
        "button 2".to_string(),
        "button 3".to_string(),
        "button 4".to_string(),
        "button 5".to_string(),
        "dpi_cycle_up".to_string(),
        "dpi_cycle_down".to_string(),
        "disabled".to_string(),
    ]
}

/// Returns all RGB effects in UI display order.
pub fn all_rgb_effects() -> Vec<RgbEffectOption> {
    vec![
        RgbEffectOption(RgbEffect::Fixed),
        RgbEffectOption(RgbEffect::Breathing),
        RgbEffectOption(RgbEffect::Cycle),
        RgbEffectOption(RgbEffect::BatteryReactive),
        RgbEffectOption(RgbEffect::Off),
    ]
}

/// Returns a human-readable label for an `RgbEffect`.
pub fn rgb_effect_label(effect: RgbEffect) -> &'static str {
    match effect {
        RgbEffect::Fixed => "Fixed",
        RgbEffect::Breathing => "Breathing",
        RgbEffect::Cycle => "Cycle",
        RgbEffect::BatteryReactive => "Battery Reactive",
        RgbEffect::Off => "Off",
    }
}

/// Parses a comma-separated list of DPI stages (e.g. `"400, 800, 1600, 3200"`).
pub fn parse_dpi_stages_csv(input: &str) -> Result<Vec<u16>, String> {
    let mut stages = Vec::new();
    for part in input.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let dpi: u16 = trimmed
            .parse()
            .map_err(|_| format!("invalid DPI value '{trimmed}'"))?;
        if !(100..=25600).contains(&dpi) {
            return Err(format!("DPI {dpi} out of range (100..=25600)"));
        }
        stages.push(dpi);
    }
    if stages.is_empty() {
        return Err("enter at least one DPI stage".to_string());
    }
    if stages.len() > 5 {
        return Err("G403 HERO supports at most 5 DPI stages".to_string());
    }
    Ok(stages)
}

/// Formats an optional remaining battery duration in minutes.
pub fn format_remaining_time(estimated_minutes: Option<u32>) -> String {
    match estimated_minutes {
        Some(mins) => {
            let h = mins / 60;
            let m = mins % 60;
            if h > 0 {
                format!("~{h}h {m}m left")
            } else {
                format!("~{m}m left")
            }
        }
        None => "Charging / N/A".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpi_csv_parser_validates_bounds_and_count() {
        assert_eq!(
            parse_dpi_stages_csv("400, 800, 1600, 3200").unwrap(),
            vec![400, 800, 1600, 3200]
        );
        assert!(parse_dpi_stages_csv("").is_err());
        assert!(parse_dpi_stages_csv("50, 800").is_err());
        assert!(parse_dpi_stages_csv("100, 200, 300, 400, 500, 600").is_err());
        assert!(parse_dpi_stages_csv("abc").is_err());
    }

    #[test]
    fn remaining_time_formatting() {
        assert_eq!(format_remaining_time(None), "Charging / N/A");
        assert_eq!(format_remaining_time(Some(45)), "~45m left");
        assert_eq!(format_remaining_time(Some(135)), "~2h 15m left");
    }
}
