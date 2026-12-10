//! Pure formatting and input-parsing helpers for `logihub-gui`.

/// Parses a comma-separated list of DPI stages (e.g. `"400, 800, 1600, 3200"`).
#[allow(dead_code)]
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

/// Safe WebKitGTK/glibc memory and rendering defaults applied only when unset.
pub const WEBKIT_ENV_DEFAULTS: [(&str, &str); 3] = [
    ("WEBKIT_DISABLE_DMABUF_RENDERER", "1"),
    ("WEBKIT_DISABLE_COMPOSITING_MODE", "1"),
    ("MALLOC_ARENA_MAX", "2"),
];

/// Returns only those [`WEBKIT_ENV_DEFAULTS`] whose keys are not yet set.
pub fn missing_webkit_env_defaults<F>(is_set: F) -> Vec<(&'static str, &'static str)>
where
    F: Fn(&str) -> bool,
{
    WEBKIT_ENV_DEFAULTS
        .iter()
        .filter(|(key, _)| !is_set(key))
        .copied()
        .collect()
}

/// Formats an optional remaining battery duration in minutes.
#[allow(dead_code)]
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

    #[test]
    fn returns_all_webkit_defaults_when_unset() {
        let result = missing_webkit_env_defaults(|_| false);
        assert_eq!(
            result,
            vec![
                ("WEBKIT_DISABLE_DMABUF_RENDERER", "1"),
                ("WEBKIT_DISABLE_COMPOSITING_MODE", "1"),
                ("MALLOC_ARENA_MAX", "2"),
            ]
        );
    }

    #[test]
    fn respects_user_defined_webkit_env_vars() {
        let result = missing_webkit_env_defaults(|key| key == "WEBKIT_DISABLE_DMABUF_RENDERER");
        assert_eq!(
            result,
            vec![
                ("WEBKIT_DISABLE_COMPOSITING_MODE", "1"),
                ("MALLOC_ARENA_MAX", "2"),
            ]
        );
    }
}
