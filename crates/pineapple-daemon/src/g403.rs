//! Logitech G403 HERO control over `ratbagd` D-Bus (`org.freedesktop.ratbag1`).

use std::collections::HashMap;

use pineapple_core::error::PineappleError;
use pineapple_core::models::{ButtonMapping, G403State, RgbConfig, RgbEffect};
use zbus::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use crate::rgb::parse_hex_color;

const RATBAG_BUS: &str = "org.freedesktop.ratbag1";
const RATBAG_MANAGER_PATH: &str = "/org/freedesktop/ratbag1";
const RATBAG_MANAGER_IFACE: &str = "org.freedesktop.ratbag1.Manager";
const RATBAG_DEVICE_IFACE: &str = "org.freedesktop.ratbag1.Device";
const RATBAG_PROFILE_IFACE: &str = "org.freedesktop.ratbag1.Profile";
const RATBAG_RESOLUTION_IFACE: &str = "org.freedesktop.ratbag1.Resolution";
const RATBAG_LED_IFACE: &str = "org.freedesktop.ratbag1.Led";
const RATBAG_BUTTON_IFACE: &str = "org.freedesktop.ratbag1.Button";
const DBUS_PROPS_IFACE: &str = "org.freedesktop.DBus.Properties";

const SPECIAL_RESOLUTION_CYCLE_UP: u32 = (1 << 30) | 7;
const SPECIAL_RESOLUTION_CYCLE_DOWN: u32 = (1 << 30) | 8;

/// USB vendor/product prefix reported by `ratbagd` for Logitech G403 HERO.
pub const G403_MODEL_PREFIX: &str = "usb:046d:c08f";

/// Extracts a DPI value from a `ratbagd` `Resolution` D-Bus variant (`u32`, `(u32, u32)`,
/// or nested `Value` wrapping either).
pub fn parse_resolution_value(val: &Value<'_>) -> Option<u16> {
    match val {
        Value::Value(inner) => parse_resolution_value(inner),
        Value::U32(dpi) => u16::try_from(*dpi).ok(),
        Value::Structure(s) => match s.fields().first() {
            Some(Value::U32(x)) => u16::try_from(*x).ok(),
            _ => None,
        },
        _ => None,
    }
}

/// Validates a list of DPI stages for G403 HERO (`100..=25600` DPI).
pub fn validate_dpi_stages(stages: &[u16]) -> Result<(), PineappleError> {
    if stages.is_empty() {
        return Err(PineappleError::Unsupported(
            "DPI stages list cannot be empty".into(),
        ));
    }
    for &dpi in stages {
        if !(100..=25600).contains(&dpi) {
            return Err(PineappleError::Unsupported(format!(
                "DPI {dpi} out of supported range (100..=25600)"
            )));
        }
    }
    Ok(())
}

/// Validates a requested polling rate against `supported` (if non-empty).
pub fn validate_polling_rate(rate_hz: u16, supported: &[u32]) -> Result<(), PineappleError> {
    if !supported.is_empty() && !supported.contains(&u32::from(rate_hz)) {
        return Err(PineappleError::Unsupported(format!(
            "polling rate {rate_hz} Hz not supported (available: {supported:?})"
        )));
    }
    if supported.is_empty() && ![125, 250, 500, 1000].contains(&rate_hz) {
        return Err(PineappleError::Unsupported(format!(
            "unsupported polling rate {rate_hz} Hz"
        )));
    }
    Ok(())
}

/// D-Bus client for controlling the Logitech G403 HERO via `ratbagd`.
#[derive(Debug, Default, Clone, Copy)]
pub struct RatbagG403Backend;

impl RatbagG403Backend {
    /// Creates a new `ratbagd` backend handle.
    pub fn new() -> Self {
        Self
    }

    /// Reads the current G403 HERO state from `ratbagd`.
    pub async fn read_state(&self) -> Result<G403State, PineappleError> {
        let conn = system_bus().await?;
        let device_path = find_g403_device(&conn).await?;
        let profile_path = find_active_profile(&conn, &device_path).await?;

        let profile_props = get_all_props(&conn, &profile_path, RATBAG_PROFILE_IFACE).await?;
        let active_profile = profile_props
            .get("Index")
            .and_then(|v| u32::try_from(v.clone()).ok())
            .and_then(|idx| u8::try_from(idx).ok());
        let polling_rate_hz = profile_props
            .get("ReportRate")
            .and_then(|v| u32::try_from(v.clone()).ok())
            .and_then(|r| u16::try_from(r).ok());

        let res_paths = get_object_paths(&profile_props, "Resolutions");
        let mut dpi_stages = Vec::with_capacity(res_paths.len());
        let mut active_dpi = None;

        for res_path in &res_paths {
            let res_props = get_all_props(&conn, res_path, RATBAG_RESOLUTION_IFACE).await?;
            let dpi = res_props
                .get("Resolution")
                .and_then(|v| parse_resolution_value(v));
            let is_active = res_props
                .get("IsActive")
                .and_then(|v| bool::try_from(v.clone()).ok())
                .unwrap_or(false);
            if let Some(d) = dpi {
                dpi_stages.push(d);
                if is_active {
                    active_dpi = Some(d);
                }
            }
        }

        let btn_paths = get_object_paths(&profile_props, "Buttons");
        let mut buttons = Vec::with_capacity(btn_paths.len());
        for btn_path in &btn_paths {
            if let Ok(btn_props) = get_all_props(&conn, btn_path, RATBAG_BUTTON_IFACE).await {
                let index = btn_props
                    .get("Index")
                    .and_then(|v| u32::try_from(v.clone()).ok())
                    .and_then(|i| u8::try_from(i).ok())
                    .unwrap_or(buttons.len() as u8);
                let action = btn_props
                    .get("Mapping")
                    .map(|v| decode_button_mapping(v))
                    .unwrap_or_else(|| "unknown".to_string());
                buttons.push(ButtonMapping { index, action });
            }
        }

        Ok(G403State {
            connected: true,
            dpi_stages,
            active_dpi,
            polling_rate_hz,
            active_profile,
            rgb: Default::default(),
            buttons,
        })
    }

    /// Sets the active DPI on the G403 HERO and commits to device memory.
    pub async fn set_active_dpi(&self, dpi: u16) -> Result<(), PineappleError> {
        validate_dpi_stages(&[dpi])?;
        let conn = system_bus().await?;
        let device_path = find_g403_device(&conn).await?;
        let profile_path = find_active_profile(&conn, &device_path).await?;
        let profile_props = get_all_props(&conn, &profile_path, RATBAG_PROFILE_IFACE).await?;
        let res_paths = get_object_paths(&profile_props, "Resolutions");
        if res_paths.is_empty() {
            return Err(PineappleError::Unsupported(
                "G403 profile exposes no DPI stages".into(),
            ));
        }

        let mut active_path = None;
        for res_path in &res_paths {
            let res_props = get_all_props(&conn, res_path, RATBAG_RESOLUTION_IFACE).await?;
            if res_props
                .get("Resolution")
                .and_then(|v| parse_resolution_value(v))
                == Some(dpi)
            {
                call_method(&conn, res_path, RATBAG_RESOLUTION_IFACE, "SetActive", &()).await?;
                commit_device(&conn, &device_path).await?;
                return Ok(());
            }
            if res_props
                .get("IsActive")
                .and_then(|v| bool::try_from(v.clone()).ok())
                .unwrap_or(false)
            {
                active_path = Some(res_path.clone());
            }
        }

        let target_path = active_path.unwrap_or_else(|| res_paths[0].clone());
        let target_props = get_all_props(&conn, &target_path, RATBAG_RESOLUTION_IFACE).await?;
        set_resolution_prop(&conn, &target_path, target_props.get("Resolution"), dpi).await?;
        call_method(
            &conn,
            &target_path,
            RATBAG_RESOLUTION_IFACE,
            "SetActive",
            &(),
        )
        .await?;
        commit_device(&conn, &device_path).await
    }

    /// Updates G403 DPI stages in order up to the number of hardware stages available.
    pub async fn set_dpi_stages(&self, stages: &[u16]) -> Result<(), PineappleError> {
        validate_dpi_stages(stages)?;
        let conn = system_bus().await?;
        let device_path = find_g403_device(&conn).await?;
        let profile_path = find_active_profile(&conn, &device_path).await?;
        let profile_props = get_all_props(&conn, &profile_path, RATBAG_PROFILE_IFACE).await?;
        let res_paths = get_object_paths(&profile_props, "Resolutions");
        if res_paths.is_empty() {
            return Err(PineappleError::Unsupported(
                "G403 profile exposes no DPI stages".into(),
            ));
        }
        if stages.len() > res_paths.len() {
            return Err(PineappleError::Unsupported(format!(
                "G403 supports at most {} DPI stages, got {}",
                res_paths.len(),
                stages.len()
            )));
        }

        for (res_path, &dpi) in res_paths.iter().zip(stages.iter()) {
            let props = get_all_props(&conn, res_path, RATBAG_RESOLUTION_IFACE).await?;
            set_resolution_prop(&conn, res_path, props.get("Resolution"), dpi).await?;
        }
        commit_device(&conn, &device_path).await
    }

    /// Sets the G403 USB polling rate in Hz (`125`, `250`, `500`, `1000`).
    pub async fn set_polling_rate(&self, rate_hz: u16) -> Result<(), PineappleError> {
        let conn = system_bus().await?;
        let device_path = find_g403_device(&conn).await?;
        let profile_path = find_active_profile(&conn, &device_path).await?;
        let profile_props = get_all_props(&conn, &profile_path, RATBAG_PROFILE_IFACE).await?;

        let supported = profile_props
            .get("ReportRates")
            .and_then(|v| Vec::<u32>::try_from(v.clone()).ok())
            .unwrap_or_default();
        validate_polling_rate(rate_hz, &supported)?;

        set_prop(
            &conn,
            &profile_path,
            RATBAG_PROFILE_IFACE,
            "ReportRate",
            Value::from(u32::from(rate_hz)),
        )
        .await?;
        commit_device(&conn, &device_path).await
    }

    /// Switches the active onboard profile by zero-based index.
    pub async fn set_onboard_profile(&self, index: u8) -> Result<(), PineappleError> {
        let conn = system_bus().await?;
        let device_path = find_g403_device(&conn).await?;
        let dev_props = get_all_props(&conn, &device_path, RATBAG_DEVICE_IFACE).await?;
        let profile_paths = get_object_paths(&dev_props, "Profiles");

        for path in profile_paths {
            let props = get_all_props(&conn, &path, RATBAG_PROFILE_IFACE).await?;
            if props
                .get("Index")
                .and_then(|v| u32::try_from(v.clone()).ok())
                == Some(u32::from(index))
            {
                call_method(&conn, &path, RATBAG_PROFILE_IFACE, "SetActive", &()).await?;
                commit_device(&conn, &device_path).await?;
                return Ok(());
            }
        }

        Err(PineappleError::Unsupported(format!(
            "onboard profile index {index} not available on G403"
        )))
    }

    /// Configures all G403 HERO LEDs directly via `org.freedesktop.ratbag1.Led`.
    pub async fn set_leds(&self, config: &RgbConfig) -> Result<(), PineappleError> {
        let clamped_brightness = config.brightness.min(100);
        let mode = if clamped_brightness == 0 {
            0
        } else {
            rgb_effect_to_ratbag_mode(config)
        };
        let (r0, g0, b0) = if mode == 0 {
            (0u8, 0u8, 0u8)
        } else {
            parse_hex_color(&config.color_hex)?
        };
        let (r1, g1, b1) = if mode == 0 {
            (0u8, 0u8, 0u8)
        } else if !config.sync_zones
            && let Some(ref sec_hex) = config.secondary_color_hex
        {
            parse_hex_color(sec_hex).unwrap_or((r0, g0, b0))
        } else {
            (r0, g0, b0)
        };
        let ratbag_brightness = (u32::from(clamped_brightness) * 255) / 100;
        let duration_ms = speed_to_duration_ms(config.speed);

        let conn = system_bus().await?;
        let device_path = find_g403_device(&conn).await?;
        let profile_path = find_active_profile(&conn, &device_path).await?;
        let profile_props = get_all_props(&conn, &profile_path, RATBAG_PROFILE_IFACE).await?;
        let led_paths = get_object_paths(&profile_props, "Leds");
        if led_paths.is_empty() {
            return Err(PineappleError::Unsupported(
                "G403 profile exposes no ratbagd LEDs".into(),
            ));
        }

        for (zone_idx, led_path) in led_paths.iter().enumerate() {
            set_prop(&conn, led_path, RATBAG_LED_IFACE, "Mode", Value::from(mode)).await?;

            if mode != 0 {
                let (r, g, b) = if zone_idx == 1 {
                    (r1, g1, b1)
                } else {
                    (r0, g0, b0)
                };
                set_prop(
                    &conn,
                    led_path,
                    RATBAG_LED_IFACE,
                    "Color",
                    Value::from((u32::from(r), u32::from(g), u32::from(b))),
                )
                .await?;
                set_prop(
                    &conn,
                    led_path,
                    RATBAG_LED_IFACE,
                    "Brightness",
                    Value::from(ratbag_brightness),
                )
                .await?;
                if mode == 2 || mode == 3 {
                    set_prop(
                        &conn,
                        led_path,
                        RATBAG_LED_IFACE,
                        "EffectDuration",
                        Value::from(duration_ms),
                    )
                    .await?;
                }
            }
        }

        commit_device(&conn, &device_path).await
    }

    /// Remaps a G403 HERO button by zero-based index (`button 1`..`button 5`,
    /// `dpi_cycle_up`, `dpi_cycle_down`, `disabled`).
    pub async fn set_button_mapping(&self, index: u8, action: &str) -> Result<(), PineappleError> {
        let (action_type, code) = encode_button_mapping(action)?;
        let conn = system_bus().await?;
        let device_path = find_g403_device(&conn).await?;
        let profile_path = find_active_profile(&conn, &device_path).await?;
        let profile_props = get_all_props(&conn, &profile_path, RATBAG_PROFILE_IFACE).await?;
        let btn_paths = get_object_paths(&profile_props, "Buttons");

        for btn_path in &btn_paths {
            let props = get_all_props(&conn, btn_path, RATBAG_BUTTON_IFACE).await?;
            if props
                .get("Index")
                .and_then(|v| u32::try_from(v.clone()).ok())
                == Some(u32::from(index))
            {
                let mapping = Value::from((action_type, Value::from(code)));
                set_prop(&conn, btn_path, RATBAG_BUTTON_IFACE, "Mapping", mapping).await?;
                return commit_device(&conn, &device_path).await;
            }
        }

        Err(PineappleError::Unsupported(format!(
            "button index {index} not found on G403"
        )))
    }
}

/// Decodes a `ratbagd` `Button.Mapping` `(uv)` D-Bus value into a readable action string.
pub fn decode_button_mapping(val: &Value<'_>) -> String {
    let Value::Structure(s) = val else {
        return "unknown".to_string();
    };
    let fields = s.fields();
    let Some(Value::U32(kind)) = fields.first() else {
        return "unknown".to_string();
    };
    let inner_u32 = fields.get(1).and_then(|v| match v {
        Value::Value(inner) => match inner.as_ref() {
            Value::U32(n) => Some(*n),
            _ => None,
        },
        Value::U32(n) => Some(*n),
        _ => None,
    });

    match (*kind, inner_u32) {
        (0, _) => "disabled".to_string(),
        (1, Some(btn)) => format!("button {btn}"),
        (2, Some(SPECIAL_RESOLUTION_CYCLE_UP)) => "dpi_cycle_up".to_string(),
        (2, Some(SPECIAL_RESOLUTION_CYCLE_DOWN)) => "dpi_cycle_down".to_string(),
        (2, Some(code)) => format!("special:{code}"),
        (3, _) => "macro".to_string(),
        _ => "unknown".to_string(),
    }
}

/// Encodes an action string into `(action_type, code)` for `ratbagd` `Button.Mapping`.
pub fn encode_button_mapping(action: &str) -> Result<(u32, u32), PineappleError> {
    let norm = action.trim().to_ascii_lowercase();
    match norm.as_str() {
        "disabled" | "none" => Ok((0, 0)),
        "dpi_cycle_up" | "resolution-cycle-up" => Ok((2, SPECIAL_RESOLUTION_CYCLE_UP)),
        "dpi_cycle_down" | "resolution-cycle-down" => Ok((2, SPECIAL_RESOLUTION_CYCLE_DOWN)),
        _ => {
            if let Some(rest) = norm.strip_prefix("button ")
                && let Ok(num) = rest.trim().parse::<u32>()
                && (1..=16).contains(&num)
            {
                return Ok((1, num));
            }
            Err(PineappleError::Unsupported(format!(
                "unsupported button action '{action}' (expected: button 1..5, dpi_cycle_up, dpi_cycle_down, disabled)"
            )))
        }
    }
}

/// Maps `RgbConfig` to `org.freedesktop.ratbag1.Led.Mode` (`0`=off, `1`=on, `2`=cycle, `3`=breathing).
pub fn rgb_effect_to_ratbag_mode(config: &RgbConfig) -> u32 {
    if !config.enabled {
        return 0;
    }
    match config.effect {
        RgbEffect::Off => 0,
        RgbEffect::Fixed | RgbEffect::BatteryReactive => 1,
        RgbEffect::Cycle => 2,
        RgbEffect::Breathing => 3,
    }
}

/// Maps UI speed (`1..=10`) to `ratbagd` `EffectDuration` in milliseconds (`10000..=1000`).
pub fn speed_to_duration_ms(speed: u8) -> u32 {
    11_000 - u32::from(speed.clamp(1, 10)) * 1_000
}

async fn system_bus() -> Result<Connection, PineappleError> {
    Connection::system()
        .await
        .map_err(|err| PineappleError::Hardware(format!("ratbagd D-Bus unavailable: {err}")))
}

async fn find_g403_device(conn: &Connection) -> Result<OwnedObjectPath, PineappleError> {
    let mgr_path = OwnedObjectPath::try_from(RATBAG_MANAGER_PATH)
        .map_err(|err| PineappleError::Hardware(err.to_string()))?;
    let props = get_all_props(conn, &mgr_path, RATBAG_MANAGER_IFACE).await?;
    let devices = get_object_paths(&props, "Devices");

    for path in devices {
        let dev_props = match get_all_props(conn, &path, RATBAG_DEVICE_IFACE).await {
            Ok(p) => p,
            Err(_) => continue,
        };
        let model = dev_props
            .get("Model")
            .and_then(|v| String::try_from(v.clone()).ok())
            .unwrap_or_default();
        let name = dev_props
            .get("Name")
            .and_then(|v| String::try_from(v.clone()).ok())
            .unwrap_or_default();
        if model.starts_with(G403_MODEL_PREFIX) || name.contains("G403") {
            return Ok(path);
        }
    }

    Err(PineappleError::DeviceNotFound(
        "Logitech G403 HERO not found in ratbagd".into(),
    ))
}

async fn find_active_profile(
    conn: &Connection,
    device_path: &OwnedObjectPath,
) -> Result<OwnedObjectPath, PineappleError> {
    let dev_props = get_all_props(conn, device_path, RATBAG_DEVICE_IFACE).await?;
    let profiles = get_object_paths(&dev_props, "Profiles");
    if profiles.is_empty() {
        return Err(PineappleError::Unsupported(
            "G403 exposes no ratbagd profiles".into(),
        ));
    }

    for path in &profiles {
        if let Ok(props) = get_all_props(conn, path, RATBAG_PROFILE_IFACE).await
            && props
                .get("IsActive")
                .and_then(|v| bool::try_from(v.clone()).ok())
                .unwrap_or(false)
        {
            return Ok(path.clone());
        }
    }

    Ok(profiles[0].clone())
}

async fn commit_device(
    conn: &Connection,
    device_path: &OwnedObjectPath,
) -> Result<(), PineappleError> {
    let msg = conn
        .call_method(
            Some(RATBAG_BUS),
            device_path,
            Some(RATBAG_DEVICE_IFACE),
            "Commit",
            &(),
        )
        .await
        .map_err(|err| PineappleError::Hardware(format!("ratbagd Device.Commit: {err}")))?;
    let code: u32 = msg
        .body()
        .deserialize()
        .map_err(|err| PineappleError::Hardware(format!("ratbagd decode Commit: {err}")))?;
    if code != 0 {
        return Err(PineappleError::Hardware(format!(
            "ratbagd Commit returned error code {code}"
        )));
    }
    Ok(())
}

async fn set_resolution_prop(
    conn: &Connection,
    res_path: &OwnedObjectPath,
    existing: Option<&OwnedValue>,
    dpi: u16,
) -> Result<(), PineappleError> {
    let is_pair = existing.is_some_and(|v| {
        let mut cur: &Value<'_> = v;
        while let Value::Value(inner) = cur {
            cur = inner;
        }
        matches!(cur, Value::Structure(_))
    });
    let inner = if is_pair {
        Value::from((u32::from(dpi), u32::from(dpi)))
    } else {
        Value::from(u32::from(dpi))
    };
    // `org.freedesktop.ratbag1.Resolution.Resolution` has D-Bus signature `v`,
    // so `Properties.Set` expects a variant wrapping that inner variant.
    let wrapped = Value::Value(Box::new(inner));
    set_prop(
        conn,
        res_path,
        RATBAG_RESOLUTION_IFACE,
        "Resolution",
        wrapped,
    )
    .await
}

async fn get_all_props(
    conn: &Connection,
    path: &OwnedObjectPath,
    iface: &str,
) -> Result<HashMap<String, OwnedValue>, PineappleError> {
    let msg = conn
        .call_method(
            Some(RATBAG_BUS),
            path,
            Some(DBUS_PROPS_IFACE),
            "GetAll",
            &(iface),
        )
        .await
        .map_err(|err| PineappleError::Hardware(format!("ratbagd GetAll({iface}): {err}")))?;
    msg.body()
        .deserialize::<HashMap<String, OwnedValue>>()
        .map_err(|err| PineappleError::Hardware(format!("ratbagd decode({iface}): {err}")))
}

async fn set_prop(
    conn: &Connection,
    path: &OwnedObjectPath,
    iface: &str,
    prop: &str,
    value: Value<'_>,
) -> Result<(), PineappleError> {
    conn.call_method(
        Some(RATBAG_BUS),
        path,
        Some(DBUS_PROPS_IFACE),
        "Set",
        &(iface, prop, value),
    )
    .await
    .map_err(|err| PineappleError::Hardware(format!("ratbagd Set({iface}.{prop}): {err}")))?;
    Ok(())
}

async fn call_method(
    conn: &Connection,
    path: &OwnedObjectPath,
    iface: &str,
    method: &str,
    args: &(),
) -> Result<(), PineappleError> {
    conn.call_method(Some(RATBAG_BUS), path, Some(iface), method, args)
        .await
        .map_err(|err| PineappleError::Hardware(format!("ratbagd {iface}.{method}: {err}")))?;
    Ok(())
}

fn get_object_paths(props: &HashMap<String, OwnedValue>, key: &str) -> Vec<OwnedObjectPath> {
    props
        .get(key)
        .and_then(|v| Vec::<OwnedObjectPath>::try_from(v.clone()).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_resolution_handles_u32_and_pair() {
        let single = OwnedValue::from(800u32);
        assert_eq!(parse_resolution_value(&single), Some(800));

        let nested_single =
            OwnedValue::try_from(Value::Value(Box::new(Value::from(1200u32)))).unwrap();
        assert_eq!(parse_resolution_value(&nested_single), Some(1200));

        let pair = OwnedValue::try_from(Value::from((1600u32, 1600u32))).unwrap();
        assert_eq!(parse_resolution_value(&pair), Some(1600));

        let invalid = OwnedValue::try_from(Value::from("bad")).unwrap();
        assert_eq!(parse_resolution_value(&invalid), None);
    }

    #[test]
    fn dpi_stage_validation_rejects_empty_and_out_of_bounds() {
        assert!(validate_dpi_stages(&[]).is_err());
        assert!(validate_dpi_stages(&[50]).is_err());
        assert!(validate_dpi_stages(&[30000]).is_err());
        assert!(validate_dpi_stages(&[400, 800, 3600]).is_ok());
    }

    #[test]
    fn polling_rate_validation_checks_supported_and_defaults() {
        assert!(validate_polling_rate(1000, &[125, 250, 500, 1000]).is_ok());
        assert!(validate_polling_rate(333, &[125, 250, 500, 1000]).is_err());
        assert!(validate_polling_rate(500, &[]).is_ok());
        assert!(validate_polling_rate(750, &[]).is_err());
    }

    #[test]
    fn ratbag_led_mode_and_duration_mapping() {
        assert_eq!(
            rgb_effect_to_ratbag_mode(&RgbConfig {
                enabled: false,
                effect: RgbEffect::Fixed,
                ..RgbConfig::default()
            }),
            0
        );
        assert_eq!(
            rgb_effect_to_ratbag_mode(&RgbConfig {
                enabled: true,
                effect: RgbEffect::Fixed,
                ..RgbConfig::default()
            }),
            1
        );
        assert_eq!(
            rgb_effect_to_ratbag_mode(&RgbConfig {
                enabled: true,
                effect: RgbEffect::Cycle,
                ..RgbConfig::default()
            }),
            2
        );
        assert_eq!(
            rgb_effect_to_ratbag_mode(&RgbConfig {
                enabled: true,
                effect: RgbEffect::Breathing,
                ..RgbConfig::default()
            }),
            3
        );
        assert_eq!(speed_to_duration_ms(1), 10000);
        assert_eq!(speed_to_duration_ms(10), 1000);
    }

    #[test]
    fn button_mapping_encode_and_decode() {
        assert_eq!(encode_button_mapping("button 1").unwrap(), (1, 1));
        assert_eq!(
            encode_button_mapping("dpi_cycle_up").unwrap(),
            (2, SPECIAL_RESOLUTION_CYCLE_UP)
        );
        assert_eq!(encode_button_mapping("disabled").unwrap(), (0, 0));
        assert!(encode_button_mapping("invalid_action").is_err());

        let v = Value::from((2u32, Value::from(SPECIAL_RESOLUTION_CYCLE_UP)));
        assert_eq!(decode_button_mapping(&v), "dpi_cycle_up");
        let b = Value::from((1u32, Value::from(4u32)));
        assert_eq!(decode_button_mapping(&b), "button 4");
    }
}
