//! Logitech G403 HERO control over native HID++ 2.0 (`/dev/hidraw` actor) with
//! automatic fallback to `ratbagd` D-Bus (`org.freedesktop.ratbag1`).

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use logihub_core::error::LogiHubError;
use logihub_core::models::{
    ButtonMapping, G403State, MouseSettings, RgbConfig, RgbEffect, validate_button_action,
};
use tokio::sync::Mutex;
use tracing::{debug, info, warn};
use zbus::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use crate::hid_actor::{HidActorHandle, HidppTarget};
use crate::hidpp20::{
    BoxFuture, G403_HIDPP_TARGET, HidppAsyncTransport, HidppClient, encode_onboard_button_binding,
};
use crate::rgb::{normalize_rgb_config, parse_hex_color, speed_to_period_ms};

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

/// Minimum spacing enforced between actual G403 EEPROM commits.
pub const EEPROM_MIN_COMMIT_INTERVAL: Duration = Duration::from_millis(350);

/// Sliding window used to detect rapid burst writes to G403 EEPROM.
pub const EEPROM_BURST_WINDOW: Duration = Duration::from_secs(10);

/// Maximum actual EEPROM commits allowed within [`EEPROM_BURST_WINDOW`].
pub const EEPROM_MAX_COMMITS_PER_WINDOW: usize = 6;

/// Metadata for one `ratbagd` onboard profile slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RatbagProfileSlot {
    pub index: u8,
    pub is_active: bool,
    pub is_disabled: bool,
}

/// Resolution of a request to switch the active G403 onboard profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileSwitchAction {
    /// Target profile is already active; skip `SetActive` and EEPROM commit.
    NoOpAlreadyActive,
    /// Switch to the validated onboard profile index.
    SwitchTo(u8),
}

/// Returns sorted, deduplicated zero-based indices of enabled onboard profiles.
///
/// Falls back to the active profile index if all reported profiles are marked disabled.
pub fn extract_available_profiles(slots: &[RatbagProfileSlot]) -> Vec<u8> {
    let mut indices: Vec<u8> = slots
        .iter()
        .filter(|s| !s.is_disabled)
        .map(|s| s.index)
        .collect();
    indices.sort_unstable();
    indices.dedup();
    if indices.is_empty()
        && let Some(active) = slots.iter().find(|s| s.is_active)
    {
        return vec![active.index];
    }
    indices
}

/// Validates a requested onboard profile slot against the profiles exposed by `ratbagd`.
pub fn resolve_onboard_profile_action(
    requested: u8,
    slots: &[RatbagProfileSlot],
) -> Result<ProfileSwitchAction, LogiHubError> {
    if slots.is_empty() {
        return Err(LogiHubError::Unsupported(
            "G403 exposes no ratbagd profiles".into(),
        ));
    }
    let available = extract_available_profiles(slots);
    let slot = slots.iter().find(|s| s.index == requested).ok_or_else(|| {
        LogiHubError::Unsupported(format!(
            "onboard profile Slot {} (index {requested}) is not available on G403 (available slots: {available:?})",
            u16::from(requested) + 1
        ))
    })?;
    if slot.is_disabled {
        return Err(LogiHubError::Unsupported(format!(
            "onboard profile Slot {} (index {requested}) is disabled on G403 (available slots: {available:?})",
            u16::from(requested) + 1
        )));
    }
    if slot.is_active {
        Ok(ProfileSwitchAction::NoOpAlreadyActive)
    } else {
        Ok(ProfileSwitchAction::SwitchTo(requested))
    }
}

/// Decision returned by [`EepromCommitGuard::evaluate_commit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitDecision {
    /// Commit may proceed immediately.
    Allow,
    /// Commit is under burst cap but must wait the returned duration to respect `min_interval`.
    Delay(Duration),
    /// Burst cap exceeded; commit must be rejected to protect EEPROM endurance.
    RateLimited { retry_after: Duration },
}

/// Tracks and rate-limits actual hardware EEPROM commits on the G403 HERO.
#[derive(Debug)]
pub struct EepromCommitGuard {
    min_interval: Duration,
    burst_window: Duration,
    max_commits_per_window: usize,
    recent_commits: VecDeque<Instant>,
    commits_total: u64,
    skipped_noops: u64,
}

impl Default for EepromCommitGuard {
    fn default() -> Self {
        Self::new(
            EEPROM_MIN_COMMIT_INTERVAL,
            EEPROM_BURST_WINDOW,
            EEPROM_MAX_COMMITS_PER_WINDOW,
        )
    }
}

impl EepromCommitGuard {
    /// Creates a new EEPROM commit guard with explicit pacing and burst bounds.
    pub fn new(
        min_interval: Duration,
        burst_window: Duration,
        max_commits_per_window: usize,
    ) -> Self {
        Self {
            min_interval,
            burst_window,
            max_commits_per_window,
            recent_commits: VecDeque::new(),
            commits_total: 0,
            skipped_noops: 0,
        }
    }

    /// Evaluates whether an EEPROM commit at `now` should proceed, pace, or trip burst protection.
    pub fn evaluate_commit(&mut self, now: Instant) -> CommitDecision {
        if let Some(cutoff) = now.checked_sub(self.burst_window) {
            while self.recent_commits.front().is_some_and(|t| *t <= cutoff) {
                self.recent_commits.pop_front();
            }
        }

        if self.recent_commits.len() >= self.max_commits_per_window
            && let Some(oldest) = self.recent_commits.front()
        {
            let retry_after = oldest
                .checked_add(self.burst_window)
                .map_or(self.burst_window, |expiry| {
                    expiry.saturating_duration_since(now)
                });
            return CommitDecision::RateLimited { retry_after };
        }

        if let Some(last) = self.recent_commits.back() {
            let elapsed = now.saturating_duration_since(*last);
            if elapsed < self.min_interval {
                return CommitDecision::Delay(self.min_interval - elapsed);
            }
        }

        CommitDecision::Allow
    }

    /// Records a completed hardware EEPROM commit timestamp.
    pub fn record_commit(&mut self, now: Instant) {
        self.recent_commits.push_back(now);
        self.commits_total += 1;
    }

    /// Records a skipped no-op operation where hardware state already matched.
    pub fn record_noop(&mut self) {
        self.skipped_noops += 1;
    }

    /// Returns `(commits_total, skipped_noops)`.
    #[cfg(test)]
    pub fn stats(&self) -> (u64, u64) {
        (self.commits_total, self.skipped_noops)
    }
}

/// Snapshot of a single `ratbagd` LED zone read from D-Bus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedZoneState {
    pub mode: u32,
    pub color: Option<(u32, u32, u32)>,
    pub brightness: Option<u32>,
    pub duration_ms: Option<u32>,
}

/// Minimal property writes needed to bring one LED zone in sync without redundant EEPROM wear.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LedZoneDiff {
    pub write_mode: bool,
    pub write_color: bool,
    pub write_brightness: bool,
    pub write_duration: bool,
}

impl LedZoneDiff {
    /// Returns `true` if any LED property differs from the desired state.
    pub fn any_change(&self) -> bool {
        self.write_mode || self.write_color || self.write_brightness || self.write_duration
    }
}

/// Computes the minimal LED property changes required for one zone.
pub fn compute_led_diff(
    current: &LedZoneState,
    desired_mode: u32,
    desired_color: (u8, u8, u8),
    desired_brightness: u32,
    desired_duration_ms: u32,
) -> LedZoneDiff {
    let desired_color_u32 = (
        u32::from(desired_color.0),
        u32::from(desired_color.1),
        u32::from(desired_color.2),
    );
    LedZoneDiff {
        write_mode: current.mode != desired_mode,
        write_color: desired_mode != 0 && current.color != Some(desired_color_u32),
        write_brightness: desired_mode != 0 && current.brightness != Some(desired_brightness),
        write_duration: matches!(desired_mode, 2 | 3)
            && current.duration_ms != Some(desired_duration_ms),
    }
}

/// Execution plan for changing the active G403 DPI stage without redundant commits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveDpiPlan {
    NoOp,
    ActivateStage(usize),
    UpdateAndActivate {
        stage_index: usize,
        write_resolution: bool,
        activate: bool,
    },
}

/// Plans the minimal D-Bus operations needed to make `target_dpi` active.
pub fn plan_active_dpi_change(
    stages: &[(Option<u16>, bool)],
    target_dpi: u16,
) -> Result<ActiveDpiPlan, LogiHubError> {
    if stages.is_empty() {
        return Err(LogiHubError::Unsupported(
            "G403 profile exposes no DPI stages".into(),
        ));
    }

    for (idx, &(dpi, active)) in stages.iter().enumerate() {
        if dpi == Some(target_dpi) {
            return Ok(if active {
                ActiveDpiPlan::NoOp
            } else {
                ActiveDpiPlan::ActivateStage(idx)
            });
        }
    }

    let stage_index = stages.iter().position(|&(_, active)| active).unwrap_or(0);
    let (current_dpi, current_active) = stages[stage_index];
    Ok(ActiveDpiPlan::UpdateAndActivate {
        stage_index,
        write_resolution: current_dpi != Some(target_dpi),
        activate: !current_active,
    })
}

fn g403_op_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn eeprom_guard() -> &'static Mutex<EepromCommitGuard> {
    static GUARD: OnceLock<Mutex<EepromCommitGuard>> = OnceLock::new();
    GUARD.get_or_init(|| Mutex::new(EepromCommitGuard::default()))
}

async fn record_noop_skip(op: &str) {
    let mut guard = eeprom_guard().lock().await;
    guard.record_noop();
    debug!(
        operation = op,
        "G403 hardware state unchanged; skipped EEPROM commit"
    );
}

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
pub fn validate_dpi_stages(stages: &[u16]) -> Result<(), LogiHubError> {
    if stages.is_empty() {
        return Err(LogiHubError::Unsupported(
            "DPI stages list cannot be empty".into(),
        ));
    }
    for &dpi in stages {
        if !(100..=25600).contains(&dpi) {
            return Err(LogiHubError::Unsupported(format!(
                "DPI {dpi} out of supported range (100..=25600)"
            )));
        }
    }
    Ok(())
}

/// Validates a requested polling rate against `supported` (if non-empty).
pub fn validate_polling_rate(rate_hz: u16, supported: &[u32]) -> Result<(), LogiHubError> {
    if !supported.is_empty() && !supported.contains(&u32::from(rate_hz)) {
        return Err(LogiHubError::Unsupported(format!(
            "polling rate {rate_hz} Hz not supported (available: {supported:?})"
        )));
    }
    if supported.is_empty() && ![125, 250, 500, 1000].contains(&rate_hz) {
        return Err(LogiHubError::Unsupported(format!(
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
    pub async fn read_state(&self) -> Result<G403State, LogiHubError> {
        let conn = system_bus().await?;
        let device_path = find_g403_device(&conn).await?;
        let entries = read_profile_entries(&conn, &device_path).await?;
        let slots: Vec<RatbagProfileSlot> = entries.iter().map(|(s, _, _)| *s).collect();
        let available_profiles = extract_available_profiles(&slots);

        let (_, _profile_path, profile_props) = entries
            .iter()
            .find(|(s, _, _)| s.is_active)
            .or_else(|| entries.first())
            .ok_or_else(|| LogiHubError::Unsupported("G403 exposes no ratbagd profiles".into()))?;
        let active_profile = profile_props
            .get("Index")
            .and_then(|v| u32::try_from(v.clone()).ok())
            .and_then(|idx| u8::try_from(idx).ok());
        let polling_rate_hz = profile_props
            .get("ReportRate")
            .and_then(|v| u32::try_from(v.clone()).ok())
            .and_then(|r| u16::try_from(r).ok());

        let res_paths = get_object_paths(profile_props, "Resolutions");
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

        let btn_paths = get_object_paths(profile_props, "Buttons");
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

        let mut rgb = RgbConfig::default();
        let led_paths = get_object_paths(profile_props, "Leds");
        if let Some(led_path) = led_paths.first()
            && let Ok(led_props) =
                get_all_props(&conn, led_path, "org.freedesktop.ratbag1.Led").await
        {
            let mode = led_props
                .get("Mode")
                .and_then(|v| u32::try_from(v.clone()).ok())
                .unwrap_or(1);
            let duration_ms = led_props
                .get("EffectDuration")
                .and_then(|v| u32::try_from(v.clone()).ok())
                .unwrap_or(5000);
            let brightness_raw = led_props
                .get("Brightness")
                .and_then(|v| u32::try_from(v.clone()).ok())
                .unwrap_or(255);
            let color_hex = led_props
                .get("Color")
                .and_then(|v| <(u32, u32, u32)>::try_from(v.clone()).ok())
                .map(|(r, g, b)| format!("#{:02X}{:02X}{:02X}", r.min(255), g.min(255), b.min(255)))
                .unwrap_or_else(|| rgb.color_hex.clone());
            let (enabled, effect) = match mode {
                0 => (false, RgbEffect::Off),
                2 => (true, RgbEffect::Cycle),
                3 => (true, RgbEffect::Breathing),
                _ => (true, RgbEffect::Fixed),
            };
            let brightness = ((brightness_raw.min(255) * 100 + 127) / 255) as u8;
            let speed = if duration_ms <= 1500 {
                10
            } else if duration_ms >= 10000 {
                1
            } else {
                (10 - ((duration_ms - 1500) * 9 / 8500)).clamp(1, 10) as u8
            };
            rgb = RgbConfig {
                enabled,
                effect,
                color_hex,
                speed,
                brightness,
                ..RgbConfig::default()
            };
        }

        Ok(G403State {
            connected: true,
            dpi_stages,
            active_dpi,
            polling_rate_hz,
            active_profile,
            available_profiles,
            rgb,
            buttons,
        })
    }

    /// Sets the active DPI on the G403 HERO and commits to device memory only if changed.
    pub async fn set_active_dpi(&self, dpi: u16) -> Result<(), LogiHubError> {
        validate_dpi_stages(&[dpi])?;
        let _op_guard = g403_op_lock().lock().await;
        let conn = system_bus().await?;
        let device_path = find_g403_device(&conn).await?;
        let profile_path = find_active_profile(&conn, &device_path).await?;
        let profile_props = get_all_props(&conn, &profile_path, RATBAG_PROFILE_IFACE).await?;

        if apply_active_dpi_diff(&conn, &profile_props, dpi).await? {
            commit_device_guarded(&conn, &device_path).await
        } else {
            record_noop_skip("set_active_dpi").await;
            Ok(())
        }
    }

    /// Updates G403 DPI stages in order up to the number of hardware stages available,
    /// skipping writes and EEPROM commits when hardware stages already match.
    pub async fn set_dpi_stages(&self, stages: &[u16]) -> Result<(), LogiHubError> {
        validate_dpi_stages(stages)?;
        let _op_guard = g403_op_lock().lock().await;
        let conn = system_bus().await?;
        let device_path = find_g403_device(&conn).await?;
        let profile_path = find_active_profile(&conn, &device_path).await?;
        let profile_props = get_all_props(&conn, &profile_path, RATBAG_PROFILE_IFACE).await?;
        let res_paths = get_object_paths(&profile_props, "Resolutions");

        if apply_dpi_stages_diff(&conn, &res_paths, stages).await? {
            commit_device_guarded(&conn, &device_path).await
        } else {
            record_noop_skip("set_dpi_stages").await;
            Ok(())
        }
    }

    /// Sets the G403 USB polling rate in Hz (`125`, `250`, `500`, `1000`), skipping no-ops.
    pub async fn set_polling_rate(&self, rate_hz: u16) -> Result<(), LogiHubError> {
        let _op_guard = g403_op_lock().lock().await;
        let conn = system_bus().await?;
        let device_path = find_g403_device(&conn).await?;
        let profile_path = find_active_profile(&conn, &device_path).await?;
        let profile_props = get_all_props(&conn, &profile_path, RATBAG_PROFILE_IFACE).await?;

        if apply_polling_rate_diff(&conn, &profile_path, &profile_props, rate_hz).await? {
            commit_device_guarded(&conn, &device_path).await
        } else {
            record_noop_skip("set_polling_rate").await;
            Ok(())
        }
    }

    /// Switches the active onboard profile by zero-based index after validating hardware slots.
    pub async fn set_onboard_profile(&self, index: u8) -> Result<(), LogiHubError> {
        let _op_guard = g403_op_lock().lock().await;
        let conn = system_bus().await?;
        let device_path = find_g403_device(&conn).await?;
        let entries = read_profile_entries(&conn, &device_path).await?;
        let slots: Vec<RatbagProfileSlot> = entries.iter().map(|(s, _, _)| *s).collect();

        match resolve_onboard_profile_action(index, &slots)? {
            ProfileSwitchAction::NoOpAlreadyActive => {
                record_noop_skip("set_onboard_profile").await;
                Ok(())
            }
            ProfileSwitchAction::SwitchTo(target_idx) => {
                let (_, path, _) = entries
                    .iter()
                    .find(|(s, _, _)| s.index == target_idx)
                    .ok_or_else(|| {
                        LogiHubError::Unsupported(format!(
                            "onboard profile Slot {} (index {target_idx}) not available on G403",
                            u16::from(target_idx) + 1
                        ))
                    })?;
                call_method(&conn, path, RATBAG_PROFILE_IFACE, "SetActive", &()).await?;
                commit_device_guarded(&conn, &device_path).await
            }
        }
    }

    /// Configures all G403 HERO LEDs directly via `org.freedesktop.ratbag1.Led`,
    /// writing only changed properties and skipping EEPROM commit when unchanged.
    pub async fn set_leds(&self, config: &RgbConfig) -> Result<(), LogiHubError> {
        let _op_guard = g403_op_lock().lock().await;
        let conn = system_bus().await?;
        let device_path = find_g403_device(&conn).await?;
        let profile_path = find_active_profile(&conn, &device_path).await?;
        let profile_props = get_all_props(&conn, &profile_path, RATBAG_PROFILE_IFACE).await?;
        let led_paths = get_object_paths(&profile_props, "Leds");

        if apply_leds_diff(&conn, &led_paths, config).await? {
            commit_device_guarded(&conn, &device_path).await
        } else {
            record_noop_skip("set_leds").await;
            Ok(())
        }
    }

    /// Remaps a G403 HERO button by zero-based index (`button 1`..`button 5`,
    /// `dpi_cycle_up`, `dpi_cycle_down`, `disabled`), skipping no-op writes.
    pub async fn set_button_mapping(&self, index: u8, action: &str) -> Result<(), LogiHubError> {
        let _op_guard = g403_op_lock().lock().await;
        let conn = system_bus().await?;
        let device_path = find_g403_device(&conn).await?;
        let profile_path = find_active_profile(&conn, &device_path).await?;
        let profile_props = get_all_props(&conn, &profile_path, RATBAG_PROFILE_IFACE).await?;
        let btn_paths = get_object_paths(&profile_props, "Buttons");

        if apply_button_mapping_diff(&conn, &btn_paths, index, action).await? {
            commit_device_guarded(&conn, &device_path).await
        } else {
            record_noop_skip("set_button_mapping").await;
            Ok(())
        }
    }

    /// Applies an entire [`MouseSettings`] in a single serialized pass with at most one EEPROM commit.
    pub async fn apply_mouse_profile(&self, mouse: &MouseSettings) -> Vec<String> {
        self.apply_mouse_profile_opts(mouse, true).await
    }

    /// Applies [`MouseSettings`] with optional RGB skipping (used when cross-device sync
    /// dispatches LEDs in parallel with other devices via `tokio::join!`).
    pub async fn apply_mouse_profile_opts(
        &self,
        mouse: &MouseSettings,
        include_rgb: bool,
    ) -> Vec<String> {
        let mut warnings = Vec::new();
        let _op_guard = g403_op_lock().lock().await;
        let conn = match system_bus().await {
            Ok(c) => c,
            Err(err) => {
                warnings.push(format!("G403 ratbagd: {err}"));
                return warnings;
            }
        };
        let device_path = match find_g403_device(&conn).await {
            Ok(p) => p,
            Err(err) => {
                warnings.push(format!("G403 device: {err}"));
                return warnings;
            }
        };
        let profile_path = match find_active_profile(&conn, &device_path).await {
            Ok(p) => p,
            Err(err) => {
                warnings.push(format!("G403 profile: {err}"));
                return warnings;
            }
        };
        let profile_props = match get_all_props(&conn, &profile_path, RATBAG_PROFILE_IFACE).await {
            Ok(p) => p,
            Err(err) => {
                warnings.push(format!("G403 profile props: {err}"));
                return warnings;
            }
        };

        let mut any_changed = false;

        if !mouse.dpi_stages.is_empty() {
            let res_paths = get_object_paths(&profile_props, "Resolutions");
            match validate_dpi_stages(&mouse.dpi_stages) {
                Ok(()) => match apply_dpi_stages_diff(&conn, &res_paths, &mouse.dpi_stages).await {
                    Ok(changed) => any_changed |= changed,
                    Err(err) => warnings.push(format!("G403 dpi_stages: {err}")),
                },
                Err(err) => warnings.push(format!("G403 dpi_stages: {err}")),
            }
        }

        match apply_active_dpi_diff(&conn, &profile_props, mouse.active_dpi).await {
            Ok(changed) => any_changed |= changed,
            Err(err) => warnings.push(format!("G403 active_dpi: {err}")),
        }

        match apply_polling_rate_diff(&conn, &profile_path, &profile_props, mouse.polling_rate_hz)
            .await
        {
            Ok(changed) => any_changed |= changed,
            Err(err) => warnings.push(format!("G403 polling_rate: {err}")),
        }

        let btn_paths = get_object_paths(&profile_props, "Buttons");
        for btn in &mouse.buttons {
            match apply_button_mapping_diff(&conn, &btn_paths, btn.index, &btn.action).await {
                Ok(changed) => any_changed |= changed,
                Err(err) => warnings.push(format!("G403 button {}: {err}", btn.index)),
            }
        }

        if include_rgb {
            let led_paths = get_object_paths(&profile_props, "Leds");
            match apply_leds_diff(&conn, &led_paths, &mouse.rgb).await {
                Ok(changed) => any_changed |= changed,
                Err(err) => warnings.push(format!("G403 LEDs: {err}")),
            }
        }

        if any_changed {
            if let Err(err) = commit_device_guarded(&conn, &device_path).await {
                warnings.push(format!("G403 commit: {err}"));
            }
        } else {
            record_noop_skip("apply_mouse_profile").await;
        }

        warnings
    }
}

fn decode_button_parts(val: &Value<'_>) -> Option<(u32, Option<u32>)> {
    let Value::Structure(s) = val else {
        return None;
    };
    let fields = s.fields();
    let Value::U32(kind) = fields.first()? else {
        return None;
    };
    let inner_u32 = fields.get(1).and_then(|v| match v {
        Value::Value(inner) => match inner.as_ref() {
            Value::U32(n) => Some(*n),
            _ => None,
        },
        Value::U32(n) => Some(*n),
        _ => None,
    });
    Some((*kind, inner_u32))
}

/// Extracts raw `(action_type, code)` from a `ratbagd` `Button.Mapping` `(uv)` D-Bus value.
pub fn decode_button_mapping_raw(val: &Value<'_>) -> Option<(u32, u32)> {
    let (kind, code) = decode_button_parts(val)?;
    Some((kind, code?))
}

/// Decodes a `ratbagd` `Button.Mapping` `(uv)` D-Bus value into a readable action string.
pub fn decode_button_mapping(val: &Value<'_>) -> String {
    let Some((kind, inner_u32)) = decode_button_parts(val) else {
        return "unknown".to_string();
    };

    match (kind, inner_u32) {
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
///
/// Enforces the canonical action whitelist (`button 1`..`button 5`, `dpi_cycle_up`,
/// `dpi_cycle_down`, `disabled`) via [`validate_button_action`].
pub fn encode_button_mapping(action: &str) -> Result<(u32, u32), LogiHubError> {
    let canonical = validate_button_action(action)?;
    match canonical.as_str() {
        "disabled" => Ok((0, 0)),
        "dpi_cycle_up" => Ok((2, SPECIAL_RESOLUTION_CYCLE_UP)),
        "dpi_cycle_down" => Ok((2, SPECIAL_RESOLUTION_CYCLE_DOWN)),
        _ => {
            let num: u32 = canonical
                .strip_prefix("button ")
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| {
                    LogiHubError::Unsupported(format!("unsupported button action '{action}'"))
                })?;
            Ok((1, num))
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

/// Maps UI speed (`1..=10`) to `ratbagd` `EffectDuration` in milliseconds (`10000..=1000`)
/// using the shared [`speed_to_period_ms`] function for cross-device phase parity.
pub fn speed_to_duration_ms(speed: u8) -> u32 {
    u32::from(speed_to_period_ms(speed))
}

async fn system_bus() -> Result<Connection, LogiHubError> {
    Connection::system()
        .await
        .map_err(|err| LogiHubError::Hardware(format!("ratbagd D-Bus unavailable: {err}")))
}

async fn find_g403_device(conn: &Connection) -> Result<OwnedObjectPath, LogiHubError> {
    let mgr_path = OwnedObjectPath::try_from(RATBAG_MANAGER_PATH)
        .map_err(|err| LogiHubError::Hardware(err.to_string()))?;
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

    Err(LogiHubError::DeviceNotFound(
        "Logitech G403 HERO not found in ratbagd".into(),
    ))
}

async fn apply_dpi_stages_diff(
    conn: &Connection,
    res_paths: &[OwnedObjectPath],
    stages: &[u16],
) -> Result<bool, LogiHubError> {
    if res_paths.is_empty() {
        return Err(LogiHubError::Unsupported(
            "G403 profile exposes no DPI stages".into(),
        ));
    }
    if stages.len() > res_paths.len() {
        return Err(LogiHubError::Unsupported(format!(
            "G403 supports at most {} DPI stages, got {}",
            res_paths.len(),
            stages.len()
        )));
    }

    let mut changed = false;
    for (res_path, &dpi) in res_paths.iter().zip(stages.iter()) {
        let props = get_all_props(conn, res_path, RATBAG_RESOLUTION_IFACE).await?;
        let current = props
            .get("Resolution")
            .and_then(|v| parse_resolution_value(v));
        if current != Some(dpi) {
            set_resolution_prop(conn, res_path, props.get("Resolution"), dpi).await?;
            changed = true;
        }
    }
    Ok(changed)
}

async fn apply_active_dpi_diff(
    conn: &Connection,
    profile_props: &HashMap<String, OwnedValue>,
    dpi: u16,
) -> Result<bool, LogiHubError> {
    validate_dpi_stages(&[dpi])?;
    let res_paths = get_object_paths(profile_props, "Resolutions");
    let mut res_props_list = Vec::with_capacity(res_paths.len());
    let mut stage_states = Vec::with_capacity(res_paths.len());
    for res_path in &res_paths {
        let props = get_all_props(conn, res_path, RATBAG_RESOLUTION_IFACE).await?;
        let current_dpi = props
            .get("Resolution")
            .and_then(|v| parse_resolution_value(v));
        let is_active = props
            .get("IsActive")
            .and_then(|v| bool::try_from(v.clone()).ok())
            .unwrap_or(false);
        stage_states.push((current_dpi, is_active));
        res_props_list.push(props);
    }

    match plan_active_dpi_change(&stage_states, dpi)? {
        ActiveDpiPlan::NoOp => Ok(false),
        ActiveDpiPlan::ActivateStage(idx) => {
            call_method(
                conn,
                &res_paths[idx],
                RATBAG_RESOLUTION_IFACE,
                "SetActive",
                &(),
            )
            .await?;
            Ok(true)
        }
        ActiveDpiPlan::UpdateAndActivate {
            stage_index,
            write_resolution,
            activate,
        } => {
            let target_path = &res_paths[stage_index];
            if write_resolution {
                set_resolution_prop(
                    conn,
                    target_path,
                    res_props_list[stage_index].get("Resolution"),
                    dpi,
                )
                .await?;
            }
            if activate {
                call_method(conn, target_path, RATBAG_RESOLUTION_IFACE, "SetActive", &()).await?;
            }
            Ok(write_resolution || activate)
        }
    }
}

async fn apply_polling_rate_diff(
    conn: &Connection,
    profile_path: &OwnedObjectPath,
    profile_props: &HashMap<String, OwnedValue>,
    rate_hz: u16,
) -> Result<bool, LogiHubError> {
    let supported = profile_props
        .get("ReportRates")
        .and_then(|v| Vec::<u32>::try_from(v.clone()).ok())
        .unwrap_or_default();
    validate_polling_rate(rate_hz, &supported)?;

    let current = profile_props
        .get("ReportRate")
        .and_then(|v| u32::try_from(v.clone()).ok());
    if current == Some(u32::from(rate_hz)) {
        return Ok(false);
    }

    set_prop(
        conn,
        profile_path,
        RATBAG_PROFILE_IFACE,
        "ReportRate",
        Value::from(u32::from(rate_hz)),
    )
    .await?;
    Ok(true)
}

async fn apply_button_mapping_diff(
    conn: &Connection,
    btn_paths: &[OwnedObjectPath],
    index: u8,
    action: &str,
) -> Result<bool, LogiHubError> {
    let (action_type, code) = encode_button_mapping(action)?;
    for btn_path in btn_paths {
        let props = get_all_props(conn, btn_path, RATBAG_BUTTON_IFACE).await?;
        if props
            .get("Index")
            .and_then(|v| u32::try_from(v.clone()).ok())
            == Some(u32::from(index))
        {
            let current = props
                .get("Mapping")
                .and_then(|v| decode_button_mapping_raw(v));
            if current == Some((action_type, code)) {
                return Ok(false);
            }
            let mapping = Value::from((action_type, Value::from(code)));
            set_prop(conn, btn_path, RATBAG_BUTTON_IFACE, "Mapping", mapping).await?;
            return Ok(true);
        }
    }

    Err(LogiHubError::Unsupported(format!(
        "button index {index} not found on G403"
    )))
}

async fn apply_leds_diff(
    conn: &Connection,
    led_paths: &[OwnedObjectPath],
    config: &RgbConfig,
) -> Result<bool, LogiHubError> {
    if led_paths.is_empty() {
        return Err(LogiHubError::Unsupported(
            "G403 profile exposes no ratbagd LEDs".into(),
        ));
    }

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

    let mut any_changed = false;
    for (zone_idx, led_path) in led_paths.iter().enumerate() {
        let led_props = get_all_props(conn, led_path, RATBAG_LED_IFACE).await?;
        let current = LedZoneState {
            mode: led_props
                .get("Mode")
                .and_then(|v| u32::try_from(v.clone()).ok())
                .unwrap_or(u32::MAX),
            color: led_props
                .get("Color")
                .and_then(|v| <(u32, u32, u32)>::try_from(v.clone()).ok()),
            brightness: led_props
                .get("Brightness")
                .and_then(|v| u32::try_from(v.clone()).ok()),
            duration_ms: led_props
                .get("EffectDuration")
                .and_then(|v| u32::try_from(v.clone()).ok()),
        };
        let desired_color = if zone_idx == 1 {
            (r1, g1, b1)
        } else {
            (r0, g0, b0)
        };
        let diff = compute_led_diff(
            &current,
            mode,
            desired_color,
            ratbag_brightness,
            duration_ms,
        );
        if !diff.any_change() {
            continue;
        }
        any_changed = true;
        if diff.write_mode {
            set_prop(conn, led_path, RATBAG_LED_IFACE, "Mode", Value::from(mode)).await?;
        }
        if diff.write_color {
            set_prop(
                conn,
                led_path,
                RATBAG_LED_IFACE,
                "Color",
                Value::from((
                    u32::from(desired_color.0),
                    u32::from(desired_color.1),
                    u32::from(desired_color.2),
                )),
            )
            .await?;
        }
        if diff.write_brightness {
            set_prop(
                conn,
                led_path,
                RATBAG_LED_IFACE,
                "Brightness",
                Value::from(ratbag_brightness),
            )
            .await?;
        }
        if diff.write_duration {
            set_prop(
                conn,
                led_path,
                RATBAG_LED_IFACE,
                "EffectDuration",
                Value::from(duration_ms),
            )
            .await?;
        }
    }

    Ok(any_changed)
}

type RatbagProfileEntry = (
    RatbagProfileSlot,
    OwnedObjectPath,
    HashMap<String, OwnedValue>,
);

async fn read_profile_entries(
    conn: &Connection,
    device_path: &OwnedObjectPath,
) -> Result<Vec<RatbagProfileEntry>, LogiHubError> {
    let dev_props = get_all_props(conn, device_path, RATBAG_DEVICE_IFACE).await?;
    let profiles = get_object_paths(&dev_props, "Profiles");
    if profiles.is_empty() {
        return Err(LogiHubError::Unsupported(
            "G403 exposes no ratbagd profiles".into(),
        ));
    }

    let mut entries = Vec::with_capacity(profiles.len());
    for (pos, path) in profiles.into_iter().enumerate() {
        let Ok(props) = get_all_props(conn, &path, RATBAG_PROFILE_IFACE).await else {
            continue;
        };
        let index = props
            .get("Index")
            .and_then(|v| u32::try_from(v.clone()).ok())
            .and_then(|idx| u8::try_from(idx).ok())
            .unwrap_or(pos as u8);
        let is_active = props
            .get("IsActive")
            .and_then(|v| bool::try_from(v.clone()).ok())
            .unwrap_or(false);
        let is_disabled = props
            .get("Disabled")
            .or_else(|| props.get("IsDisabled"))
            .and_then(|v| bool::try_from(v.clone()).ok())
            .unwrap_or(false);

        entries.push((
            RatbagProfileSlot {
                index,
                is_active,
                is_disabled,
            },
            path,
            props,
        ));
    }

    Ok(entries)
}

async fn find_active_profile(
    conn: &Connection,
    device_path: &OwnedObjectPath,
) -> Result<OwnedObjectPath, LogiHubError> {
    let dev_props = get_all_props(conn, device_path, RATBAG_DEVICE_IFACE).await?;
    let profiles = get_object_paths(&dev_props, "Profiles");
    if profiles.is_empty() {
        return Err(LogiHubError::Unsupported(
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

async fn run_with_eeprom_guard<F, Fut, V>(
    guard_mutex: &Mutex<EepromCommitGuard>,
    op: F,
) -> Result<V, LogiHubError>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<V, LogiHubError>>,
{
    loop {
        let decision = {
            let mut guard = guard_mutex.lock().await;
            guard.evaluate_commit(Instant::now())
        };
        match decision {
            CommitDecision::Allow => break,
            CommitDecision::Delay(wait) => {
                debug!(wait_ms = wait.as_millis(), "pacing G403 EEPROM commit");
                tokio::time::sleep(wait).await;
            }
            CommitDecision::RateLimited { retry_after } => {
                warn!(
                    retry_after_ms = retry_after.as_millis(),
                    "G403 EEPROM write burst protection triggered"
                );
                return Err(LogiHubError::Unsupported(format!(
                    "G403 EEPROM write protection active (too many writes in {}s; retry in {}s)",
                    EEPROM_BURST_WINDOW.as_secs(),
                    retry_after.as_secs().max(1)
                )));
            }
        }
    }

    let result = op().await?;
    let mut guard = guard_mutex.lock().await;
    guard.record_commit(Instant::now());
    Ok(result)
}

fn is_eeprom_rate_limited_error(err: &LogiHubError) -> bool {
    matches!(err, LogiHubError::Unsupported(msg) if msg.contains("G403 EEPROM write protection active"))
}

async fn commit_device_guarded(
    conn: &Connection,
    device_path: &OwnedObjectPath,
) -> Result<(), LogiHubError> {
    run_with_eeprom_guard(eeprom_guard(), || commit_device(conn, device_path)).await
}

async fn commit_device(
    conn: &Connection,
    device_path: &OwnedObjectPath,
) -> Result<(), LogiHubError> {
    let msg = conn
        .call_method(
            Some(RATBAG_BUS),
            device_path,
            Some(RATBAG_DEVICE_IFACE),
            "Commit",
            &(),
        )
        .await
        .map_err(|err| LogiHubError::Hardware(format!("ratbagd Device.Commit: {err}")))?;
    let code: u32 = msg
        .body()
        .deserialize()
        .map_err(|err| LogiHubError::Hardware(format!("ratbagd decode Commit: {err}")))?;
    if code != 0 {
        return Err(LogiHubError::Hardware(format!(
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
) -> Result<(), LogiHubError> {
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
) -> Result<HashMap<String, OwnedValue>, LogiHubError> {
    let msg = conn
        .call_method(
            Some(RATBAG_BUS),
            path,
            Some(DBUS_PROPS_IFACE),
            "GetAll",
            &(iface),
        )
        .await
        .map_err(|err| LogiHubError::Hardware(format!("ratbagd GetAll({iface}): {err}")))?;
    msg.body()
        .deserialize::<HashMap<String, OwnedValue>>()
        .map_err(|err| LogiHubError::Hardware(format!("ratbagd decode({iface}): {err}")))
}

async fn set_prop(
    conn: &Connection,
    path: &OwnedObjectPath,
    iface: &str,
    prop: &str,
    value: Value<'_>,
) -> Result<(), LogiHubError> {
    conn.call_method(
        Some(RATBAG_BUS),
        path,
        Some(DBUS_PROPS_IFACE),
        "Set",
        &(iface, prop, value),
    )
    .await
    .map_err(|err| LogiHubError::Hardware(format!("ratbagd Set({iface}.{prop}): {err}")))?;
    Ok(())
}

async fn call_method(
    conn: &Connection,
    path: &OwnedObjectPath,
    iface: &str,
    method: &str,
    args: &(),
) -> Result<(), LogiHubError> {
    conn.call_method(Some(RATBAG_BUS), path, Some(iface), method, args)
        .await
        .map_err(|err| LogiHubError::Hardware(format!("ratbagd {iface}.{method}: {err}")))?;
    Ok(())
}

fn get_object_paths(props: &HashMap<String, OwnedValue>, key: &str) -> Vec<OwnedObjectPath> {
    props
        .get(key)
        .and_then(|v| Vec::<OwnedObjectPath>::try_from(v.clone()).ok())
        .unwrap_or_default()
}

/// Async fallback backend trait implemented by [`RatbagG403Backend`] and test mocks.
pub trait G403FallbackBackend: Send + Sync {
    fn read_state(&self) -> BoxFuture<'_, Result<G403State, LogiHubError>>;
    fn set_active_dpi(&self, dpi: u16) -> BoxFuture<'_, Result<(), LogiHubError>>;
    fn set_dpi_stages<'a>(&'a self, stages: &'a [u16]) -> BoxFuture<'a, Result<(), LogiHubError>>;
    fn set_polling_rate(&self, rate_hz: u16) -> BoxFuture<'_, Result<(), LogiHubError>>;
    fn set_onboard_profile(&self, index: u8) -> BoxFuture<'_, Result<(), LogiHubError>>;
    fn set_leds<'a>(&'a self, config: &'a RgbConfig) -> BoxFuture<'a, Result<(), LogiHubError>>;
    fn set_button_mapping<'a>(
        &'a self,
        index: u8,
        action: &'a str,
    ) -> BoxFuture<'a, Result<(), LogiHubError>>;
    fn apply_mouse_profile<'a>(&'a self, mouse: &'a MouseSettings) -> BoxFuture<'a, Vec<String>>;
    fn apply_mouse_profile_no_rgb<'a>(
        &'a self,
        mouse: &'a MouseSettings,
    ) -> BoxFuture<'a, Vec<String>> {
        self.apply_mouse_profile(mouse)
    }
}

impl G403FallbackBackend for RatbagG403Backend {
    fn read_state(&self) -> BoxFuture<'_, Result<G403State, LogiHubError>> {
        Box::pin(RatbagG403Backend::read_state(self))
    }

    fn set_active_dpi(&self, dpi: u16) -> BoxFuture<'_, Result<(), LogiHubError>> {
        Box::pin(RatbagG403Backend::set_active_dpi(self, dpi))
    }

    fn set_dpi_stages<'a>(&'a self, stages: &'a [u16]) -> BoxFuture<'a, Result<(), LogiHubError>> {
        Box::pin(RatbagG403Backend::set_dpi_stages(self, stages))
    }

    fn set_polling_rate(&self, rate_hz: u16) -> BoxFuture<'_, Result<(), LogiHubError>> {
        Box::pin(RatbagG403Backend::set_polling_rate(self, rate_hz))
    }

    fn set_onboard_profile(&self, index: u8) -> BoxFuture<'_, Result<(), LogiHubError>> {
        Box::pin(RatbagG403Backend::set_onboard_profile(self, index))
    }

    fn set_leds<'a>(&'a self, config: &'a RgbConfig) -> BoxFuture<'a, Result<(), LogiHubError>> {
        Box::pin(RatbagG403Backend::set_leds(self, config))
    }

    fn set_button_mapping<'a>(
        &'a self,
        index: u8,
        action: &'a str,
    ) -> BoxFuture<'a, Result<(), LogiHubError>> {
        Box::pin(RatbagG403Backend::set_button_mapping(self, index, action))
    }

    fn apply_mouse_profile<'a>(&'a self, mouse: &'a MouseSettings) -> BoxFuture<'a, Vec<String>> {
        Box::pin(RatbagG403Backend::apply_mouse_profile(self, mouse))
    }

    fn apply_mouse_profile_no_rgb<'a>(
        &'a self,
        mouse: &'a MouseSettings,
    ) -> BoxFuture<'a, Vec<String>> {
        Box::pin(RatbagG403Backend::apply_mouse_profile_opts(
            self, mouse, false,
        ))
    }
}

/// Native HID++ 2.0 G403 HERO backend running over [`HidppAsyncTransport`] (`HidActorHandle`).
///
/// Invariants:
/// - All mutating operations serialize under `g403_op_lock()` to avoid interleaved flash/register writes.
/// - Hardware state is diff-checked before touching flash; identical values record a no-op without burning
///   EEPROM endurance or `EepromCommitGuard` burst budget.
/// - Flash commits (`0x8100` profile switches, LED writes, and onboard button sector commits) always pass
///   through [`EepromCommitGuard`] (`350ms` minimum spacing, `6` commits / `10s` sliding window).
pub struct NativeHidppG403Backend<T: HidppAsyncTransport> {
    transport: T,
    target: HidppTarget,
    eeprom: Option<Arc<Mutex<EepromCommitGuard>>>,
    last_rgb: Mutex<Option<RgbConfig>>,
    onboard_read_warned: AtomicBool,
}

impl<T: HidppAsyncTransport> NativeHidppG403Backend<T> {
    /// Creates a native HID++ 2.0 G403 backend backed by the global `EepromCommitGuard`.
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            target: G403_HIDPP_TARGET,
            eeprom: None,
            last_rgb: Mutex::new(None),
            onboard_read_warned: AtomicBool::new(false),
        }
    }

    /// Creates a native HID++ 2.0 backend with an isolated [`EepromCommitGuard`] for testing.
    #[cfg(test)]
    pub fn with_eeprom_guard(transport: T, guard: Arc<Mutex<EepromCommitGuard>>) -> Self {
        Self {
            transport,
            target: G403_HIDPP_TARGET,
            eeprom: Some(guard),
            last_rgb: Mutex::new(None),
            onboard_read_warned: AtomicBool::new(false),
        }
    }

    fn log_onboard_unavailable(&self, stage: &str, err: &LogiHubError) {
        if !self.onboard_read_warned.swap(true, Ordering::Relaxed) {
            warn!(
                stage = stage,
                error = %err,
                "G403 HID++ 0x8100 onboard read unavailable; enriching missing fields from ratbagd if available"
            );
        } else {
            debug!(
                stage = stage,
                error = %err,
                "G403 HID++ 0x8100 onboard read unavailable"
            );
        }
    }

    fn guard_mutex(&self) -> &Mutex<EepromCommitGuard> {
        self.eeprom.as_deref().unwrap_or_else(|| eeprom_guard())
    }

    async fn record_noop(&self, op: &str) {
        if let Some(ref custom) = self.eeprom {
            let mut guard = custom.lock().await;
            guard.record_noop();
            debug!(
                operation = op,
                "G403 native HID++ state unchanged; skipped EEPROM commit"
            );
        } else {
            record_noop_skip(op).await;
        }
    }

    /// Reads live G403 state (`DPI`, `polling rate`, `onboard slots`) via HID++ 2.0.
    pub async fn read_state(&self) -> Result<G403State, LogiHubError> {
        let mut client = HidppClient::new(&self.transport, self.target);
        let (dpi, default_dpi) = client.get_dpi(0).await?;
        let polling_rate_hz = client.get_report_rate().await.ok();
        let (active_profile, available_profiles) = match client.list_onboard_slots().await {
            Ok(slots) => {
                let mapped: Vec<RatbagProfileSlot> = slots
                    .iter()
                    .map(|s| RatbagProfileSlot {
                        index: s.index,
                        is_active: s.active,
                        is_disabled: !s.enabled,
                    })
                    .collect();
                let active = mapped.iter().find(|s| s.is_active).map(|s| s.index);
                let avail = extract_available_profiles(&mapped);
                (active, avail)
            }
            Err(err) => {
                self.log_onboard_unavailable("list_onboard_slots", &err);
                (None, Vec::new())
            }
        };

        let mut dpi_stages = Vec::new();
        if let Some(def) = default_dpi
            && def != dpi
        {
            dpi_stages.push(def);
        }
        dpi_stages.push(dpi);

        let buttons = match client.read_onboard_buttons().await {
            Ok(btns) => {
                if !btns.is_empty() {
                    self.onboard_read_warned.store(false, Ordering::Relaxed);
                }
                btns
            }
            Err(err) => {
                self.log_onboard_unavailable("read_onboard_buttons", &err);
                Vec::new()
            }
        };

        Ok(G403State {
            connected: true,
            dpi_stages,
            active_dpi: Some(dpi),
            polling_rate_hz,
            active_profile,
            available_profiles,
            rgb: RgbConfig::default(),
            buttons,
        })
    }

    /// Sets active G403 DPI via `0x2201` after diff checking against live hardware DPI.
    pub async fn set_active_dpi(&self, dpi: u16) -> Result<(), LogiHubError> {
        validate_dpi_stages(&[dpi])?;
        let _op_guard = g403_op_lock().lock().await;
        let mut client = HidppClient::new(&self.transport, self.target);
        let (current, _) = client.get_dpi(0).await?;
        if current == dpi {
            self.record_noop("native_set_active_dpi").await;
            return Ok(());
        }
        client.set_dpi(0, dpi).await
    }

    /// Validates `stages` and updates a single active DPI via `0x2201` if changed.
    ///
    /// Returns [`LogiHubError::Unsupported`] when `stages.len() > 1` because HID++ `0x2201`
    /// only exposes the current/default sensor DPI rather than the multi-stage onboard table,
    /// allowing [`G403HybridBackend`] to delegate multi-stage configuration to `ratbagd`.
    pub async fn set_dpi_stages(&self, stages: &[u16]) -> Result<(), LogiHubError> {
        validate_dpi_stages(stages)?;
        if stages.len() > 1 {
            return Err(LogiHubError::Unsupported(
                "native HID++ 0x2201 cannot write multi-stage DPI list; requires ratbagd".into(),
            ));
        }
        let _op_guard = g403_op_lock().lock().await;
        let mut client = HidppClient::new(&self.transport, self.target);
        let (current, _) = client.get_dpi(0).await?;
        if current == stages[0] {
            self.record_noop("native_set_dpi_stages").await;
            return Ok(());
        }
        client.set_dpi(0, stages[0]).await
    }

    /// Sets USB polling rate via `0x8060` after diff checking against live report rate.
    pub async fn set_polling_rate(&self, rate_hz: u16) -> Result<(), LogiHubError> {
        validate_polling_rate(rate_hz, &[125, 250, 500, 1000])?;
        let _op_guard = g403_op_lock().lock().await;
        let mut client = HidppClient::new(&self.transport, self.target);
        let current = client.get_report_rate().await?;
        if current == rate_hz {
            self.record_noop("native_set_polling_rate").await;
            return Ok(());
        }
        client.set_report_rate(rate_hz).await
    }

    /// Switches active onboard profile slot via `0x8100`, protected by diff check + `EepromCommitGuard`.
    pub async fn set_onboard_profile(&self, index: u8) -> Result<(), LogiHubError> {
        let _op_guard = g403_op_lock().lock().await;
        let mut client = HidppClient::new(&self.transport, self.target);
        let slots = client.list_onboard_slots().await?;
        let ratbag_slots: Vec<RatbagProfileSlot> = slots
            .iter()
            .map(|s| RatbagProfileSlot {
                index: s.index,
                is_active: s.active,
                is_disabled: !s.enabled,
            })
            .collect();

        match resolve_onboard_profile_action(index, &ratbag_slots)? {
            ProfileSwitchAction::NoOpAlreadyActive => {
                self.record_noop("native_set_onboard_profile").await;
                Ok(())
            }
            ProfileSwitchAction::SwitchTo(target_idx) => {
                let sector_id = slots
                    .iter()
                    .find(|s| s.index == target_idx)
                    .map(|s| s.sector_id)
                    .ok_or_else(|| {
                        LogiHubError::Unsupported(format!(
                            "onboard profile Slot {} (index {target_idx}) not available on G403",
                            u16::from(target_idx) + 1
                        ))
                    })?;
                run_with_eeprom_guard(self.guard_mutex(), || async {
                    client.set_active_profile_sector(sector_id).await
                })
                .await
            }
        }
    }

    /// Configures G403 LIGHTSYNC RGB via `0x8071`/`0x8070`, guarded by diff check + `EepromCommitGuard`.
    pub async fn set_leds(&self, config: &RgbConfig) -> Result<(), LogiHubError> {
        let normalized = normalize_rgb_config(config.clone());
        let _op_guard = g403_op_lock().lock().await;
        let mut last = self.last_rgb.lock().await;
        if last.as_ref() == Some(&normalized) {
            self.record_noop("native_set_leds").await;
            return Ok(());
        }

        let mut client = HidppClient::new(&self.transport, self.target);
        run_with_eeprom_guard(self.guard_mutex(), || async {
            client.set_rgb(&normalized).await
        })
        .await?;
        *last = Some(normalized);
        Ok(())
    }

    /// Remaps a single onboard mouse button via `0x8100` with diff check + `EepromCommitGuard`.
    pub async fn set_button_mapping(&self, index: u8, action: &str) -> Result<(), LogiHubError> {
        // Validate action upfront before acquiring hardware locks or reading flash sectors.
        let _ = encode_onboard_button_binding(action)?;
        let _op_guard = g403_op_lock().lock().await;
        let mut client = HidppClient::new(&self.transport, self.target);

        match client
            .prepare_onboard_buttons_patch(&[(index, action)])
            .await?
        {
            None => {
                self.record_noop("native_set_button_mapping").await;
                Ok(())
            }
            Some((sector_id, patched_sector)) => {
                run_with_eeprom_guard(self.guard_mutex(), || async {
                    client
                        .write_onboard_sector(sector_id, &patched_sector)
                        .await
                })
                .await
            }
        }
    }

    /// Applies multiple onboard button mappings in one CRC-verified flash commit if changed.
    pub async fn set_button_mappings_batch(
        &self,
        buttons: &[ButtonMapping],
    ) -> Result<(), LogiHubError> {
        if buttons.is_empty() {
            return Ok(());
        }
        let mut updates = Vec::with_capacity(buttons.len());
        for btn in buttons {
            let _ = encode_onboard_button_binding(&btn.action)?;
            updates.push((btn.index, btn.action.as_str()));
        }

        let _op_guard = g403_op_lock().lock().await;
        let mut client = HidppClient::new(&self.transport, self.target);
        match client.prepare_onboard_buttons_patch(&updates).await? {
            None => {
                self.record_noop("native_apply_profile:buttons").await;
                Ok(())
            }
            Some((sector_id, patched_sector)) => {
                run_with_eeprom_guard(self.guard_mutex(), || async {
                    client
                        .write_onboard_sector(sector_id, &patched_sector)
                        .await
                })
                .await
            }
        }
    }

    /// Applies DPI, polling rate, and optionally RGB from `mouse` natively with diff checks and `EepromCommitGuard`.
    async fn apply_mouse_profile_core(
        &self,
        mouse: &MouseSettings,
        include_rgb: bool,
    ) -> Result<(), LogiHubError> {
        validate_dpi_stages(&[mouse.active_dpi])?;
        validate_polling_rate(mouse.polling_rate_hz, &[125, 250, 500, 1000])?;

        let _op_guard = g403_op_lock().lock().await;
        let mut client = HidppClient::new(&self.transport, self.target);

        let (current_dpi, _) = client.get_dpi(0).await?;
        if current_dpi != mouse.active_dpi {
            client.set_dpi(0, mouse.active_dpi).await?;
        } else {
            self.record_noop("native_apply_profile:dpi").await;
        }

        let current_rate = client.get_report_rate().await?;
        if current_rate != mouse.polling_rate_hz {
            client.set_report_rate(mouse.polling_rate_hz).await?;
        } else {
            self.record_noop("native_apply_profile:polling").await;
        }

        if include_rgb {
            let normalized = normalize_rgb_config(mouse.rgb.clone());
            let mut last_rgb = self.last_rgb.lock().await;
            if last_rgb.as_ref() != Some(&normalized) {
                run_with_eeprom_guard(self.guard_mutex(), || async {
                    client.set_rgb(&normalized).await
                })
                .await?;
                *last_rgb = Some(normalized);
            } else {
                self.record_noop("native_apply_profile:rgb").await;
            }
        }

        Ok(())
    }

    /// Applies DPI, polling rate, RGB, and onboard button mappings from `mouse` natively.
    #[allow(dead_code)]
    pub async fn apply_mouse_profile(&self, mouse: &MouseSettings) -> Result<(), LogiHubError> {
        self.apply_mouse_profile_core(mouse, true).await?;
        self.set_button_mappings_batch(&mouse.buttons).await
    }
}

const BACKEND_UNKNOWN: u8 = 0;
const BACKEND_NATIVE: u8 = 1;
const BACKEND_RATBAGD: u8 = 2;
const ENRICHMENT_CACHE_TTL: Duration = Duration::from_secs(30);

static GLOBAL_ENRICHMENT_EPOCH: AtomicU64 = AtomicU64::new(1);

enum EpochCounter {
    Shared(&'static AtomicU64),
    #[cfg(test)]
    Local(AtomicU64),
}

impl EpochCounter {
    fn load(&self) -> u64 {
        match self {
            Self::Shared(counter) => counter.load(Ordering::Acquire),
            #[cfg(test)]
            Self::Local(counter) => counter.load(Ordering::Acquire),
        }
    }

    fn bump(&self) {
        match self {
            Self::Shared(counter) => {
                counter.fetch_add(1, Ordering::AcqRel);
            }
            #[cfg(test)]
            Self::Local(counter) => {
                counter.fetch_add(1, Ordering::AcqRel);
            }
        }
    }
}

#[derive(Debug, Clone)]
struct CachedFallbackEnrichment {
    fetched_at: Instant,
    epoch: u64,
    active_profile: Option<u8>,
    state: Option<G403State>,
}

fn needs_ratbag_enrichment(state: &G403State) -> bool {
    state.buttons.is_empty() || state.dpi_stages.len() <= 2 || state.available_profiles.is_empty()
}

fn merge_g403_state_with_fallback(mut native: G403State, fallback: &G403State) -> G403State {
    if native.dpi_stages.len() <= 2 && fallback.dpi_stages.len() > native.dpi_stages.len() {
        native.dpi_stages = fallback.dpi_stages.clone();
    }
    if native.buttons.is_empty() && !fallback.buttons.is_empty() {
        native.buttons = fallback.buttons.clone();
    }
    if native.available_profiles.is_empty() && !fallback.available_profiles.is_empty() {
        native.available_profiles = fallback.available_profiles.clone();
    }
    if native.active_profile.is_none() && fallback.active_profile.is_some() {
        native.active_profile = fallback.active_profile;
    }
    if native.active_dpi.is_none() {
        native.active_dpi = fallback.active_dpi;
    }
    if native.polling_rate_hz.is_none() {
        native.polling_rate_hz = fallback.polling_rate_hz;
    }
    if fallback.rgb != RgbConfig::default() {
        native.rgb = fallback.rgb.clone();
    }
    native
}

/// Unified G403 HERO controller implementing hybrid HID++ 2.0 + `ratbagd` orchestration.
///
/// ## Hybrid Enrichment & Fallback Contract
/// - **Reads (`read_state`)**: Queries native HID++ 2.0 over [`HidActorHandle`] first for low-latency
///   live sensor state (`active_dpi` via `0x2201`, `polling_rate_hz` via `0x8060`, and `0x8100`
///   slots/buttons when active). Because `0x2201` only reports `(current_dpi, default_dpi)` and
///   mice in Host mode (`active_sector == 0x0000`) or with unavailable `0x8100` sectors return empty
///   buttons or a single-element `dpi_stages` slice, any missing/truncated `buttons`, `dpi_stages`
///   (`len <= 1`), or `available_profiles` are automatically merged from `ratbagd` using a short-lived
///   TTL cache (`30s`, invalidated on mutations or profile switches) so D-Bus is never spammed.
/// - **Writes (`set_button_mapping`, `set_dpi_stages`, etc.)**: Prefers native HID++ 2.0 when
///   supported, falling back cleanly to `ratbagd` when `0x8100` is unsupported/fails in Host mode or
///   when writing multi-stage DPI lists (`len > 1`). Both paths strictly preserve [`EepromCommitGuard`]
///   and anti-no-op hardware diffing (`RateLimited` never triggers fallback).
pub struct G403HybridBackend<N: HidppAsyncTransport = HidActorHandle, F = RatbagG403Backend> {
    native: Option<NativeHidppG403Backend<N>>,
    fallback: F,
    active_mode: AtomicU8,
    enrichment_cache: Mutex<Option<CachedFallbackEnrichment>>,
    enrichment_epoch: EpochCounter,
}

impl G403HybridBackend<HidActorHandle, RatbagG403Backend> {
    /// Creates a hybrid controller using `hid_actor` for native HID++ 2.0 and `ratbagd` fallback,
    /// sharing the daemon-wide cache invalidation epoch so IPC mutations refresh poll enrichment immediately.
    pub fn new(hid_actor: Option<HidActorHandle>) -> Self {
        Self {
            native: hid_actor.map(NativeHidppG403Backend::new),
            fallback: RatbagG403Backend::new(),
            active_mode: AtomicU8::new(BACKEND_UNKNOWN),
            enrichment_cache: Mutex::new(None),
            enrichment_epoch: EpochCounter::Shared(&GLOBAL_ENRICHMENT_EPOCH),
        }
    }
}

impl<N: HidppAsyncTransport, F: G403FallbackBackend> G403HybridBackend<N, F> {
    /// Creates a hybrid controller with explicit native and fallback backends (isolated cache for tests).
    #[cfg(test)]
    pub fn with_backends(native: Option<NativeHidppG403Backend<N>>, fallback: F) -> Self {
        Self {
            native,
            fallback,
            active_mode: AtomicU8::new(BACKEND_UNKNOWN),
            enrichment_cache: Mutex::new(None),
            enrichment_epoch: EpochCounter::Local(AtomicU64::new(1)),
        }
    }

    async fn invalidate_enrichment_cache(&self) {
        self.enrichment_epoch.bump();
        *self.enrichment_cache.lock().await = None;
    }

    async fn enrich_from_fallback(&self, native_state: G403State) -> G403State {
        let epoch = self.enrichment_epoch.load();
        let active_profile = native_state.active_profile;
        {
            let guard = self.enrichment_cache.lock().await;
            if let Some(ref cached) = *guard
                && cached.epoch == epoch
                && cached.active_profile == active_profile
                && cached.fetched_at.elapsed() < ENRICHMENT_CACHE_TTL
            {
                return match cached.state {
                    Some(ref fb_state) => merge_g403_state_with_fallback(native_state, fb_state),
                    None => native_state,
                };
            }
        }

        match self.fallback.read_state().await {
            Ok(fb_state) => {
                let merged = merge_g403_state_with_fallback(native_state, &fb_state);
                let mut guard = self.enrichment_cache.lock().await;
                *guard = Some(CachedFallbackEnrichment {
                    fetched_at: Instant::now(),
                    epoch,
                    active_profile,
                    state: Some(fb_state),
                });
                merged
            }
            Err(err) => {
                debug!(
                    error = %err,
                    "G403 ratbagd enrichment unavailable; keeping native HID++ state"
                );
                let mut guard = self.enrichment_cache.lock().await;
                *guard = Some(CachedFallbackEnrichment {
                    fetched_at: Instant::now(),
                    epoch,
                    active_profile,
                    state: None,
                });
                native_state
            }
        }
    }

    fn note_native_active(&self) {
        if self.active_mode.swap(BACKEND_NATIVE, Ordering::Relaxed) != BACKEND_NATIVE {
            info!("Logitech G403 HERO using native HID++ 2.0 backend over /dev/hidraw");
        }
    }

    fn note_fallback_active(&self, reason: Option<&LogiHubError>) {
        if self.active_mode.swap(BACKEND_RATBAGD, Ordering::Relaxed) != BACKEND_RATBAGD {
            match reason {
                Some(err) => {
                    info!(error = %err, "G403 HERO native HID++ unavailable; using ratbagd fallback")
                }
                None => info!("G403 HERO using ratbagd fallback backend"),
            }
        } else if let Some(err) = reason {
            debug!(error = %err, "G403 HERO falling back to ratbagd");
        }
    }

    /// Reads G403 state via native HID++ 2.0 first, merging missing `buttons`, `dpi_stages`, or
    /// `available_profiles` from cached `ratbagd` metadata without overwriting live native sensor fields.
    pub async fn read_state(&self) -> Result<G403State, LogiHubError> {
        if let Some(ref native) = self.native {
            match native.read_state().await {
                Ok(state) => {
                    self.note_native_active();
                    if needs_ratbag_enrichment(&state) {
                        return Ok(self.enrich_from_fallback(state).await);
                    }
                    return Ok(state);
                }
                Err(err) => self.note_fallback_active(Some(&err)),
            }
        } else {
            self.note_fallback_active(None);
        }
        self.fallback.read_state().await
    }

    /// Sets active DPI via native HID++ 2.0 first, falling back to `ratbagd`.
    pub async fn set_active_dpi(&self, dpi: u16) -> Result<(), LogiHubError> {
        self.invalidate_enrichment_cache().await;
        if let Some(ref native) = self.native {
            match native.set_active_dpi(dpi).await {
                Ok(()) => {
                    self.note_native_active();
                    return Ok(());
                }
                Err(err) if is_eeprom_rate_limited_error(&err) => return Err(err),
                Err(err) => self.note_fallback_active(Some(&err)),
            }
        }
        self.fallback.set_active_dpi(dpi).await
    }

    /// Sets DPI stages via native HID++ 2.0 when single-stage, or falls back cleanly to `ratbagd`
    /// for multi-stage onboard lists (`stages.len() > 1`) while preserving `EepromCommitGuard` and
    /// anti-no-op diffing.
    pub async fn set_dpi_stages(&self, stages: &[u16]) -> Result<(), LogiHubError> {
        validate_dpi_stages(stages)?;
        self.invalidate_enrichment_cache().await;
        if let Some(ref native) = self.native {
            match native.set_dpi_stages(stages).await {
                Ok(()) => {
                    self.note_native_active();
                    return Ok(());
                }
                Err(err) if is_eeprom_rate_limited_error(&err) => return Err(err),
                Err(err) => {
                    if stages.len() > 1 {
                        debug!(error = %err, "G403 multi-stage DPI write delegated to ratbagd");
                    } else {
                        self.note_fallback_active(Some(&err));
                    }
                }
            }
        }
        self.fallback.set_dpi_stages(stages).await
    }

    /// Sets USB polling rate via native HID++ 2.0 first, falling back to `ratbagd`.
    pub async fn set_polling_rate(&self, rate_hz: u16) -> Result<(), LogiHubError> {
        self.invalidate_enrichment_cache().await;
        if let Some(ref native) = self.native {
            match native.set_polling_rate(rate_hz).await {
                Ok(()) => {
                    self.note_native_active();
                    return Ok(());
                }
                Err(err) if is_eeprom_rate_limited_error(&err) => return Err(err),
                Err(err) => self.note_fallback_active(Some(&err)),
            }
        }
        self.fallback.set_polling_rate(rate_hz).await
    }

    /// Switches active onboard profile via native HID++ 2.0 (`0x8100`) first, falling back to `ratbagd`.
    pub async fn set_onboard_profile(&self, index: u8) -> Result<(), LogiHubError> {
        self.invalidate_enrichment_cache().await;
        if let Some(ref native) = self.native {
            match native.set_onboard_profile(index).await {
                Ok(()) => {
                    self.note_native_active();
                    return Ok(());
                }
                Err(err) if is_eeprom_rate_limited_error(&err) => return Err(err),
                Err(err) => self.note_fallback_active(Some(&err)),
            }
        }
        self.fallback.set_onboard_profile(index).await
    }

    /// Configures LIGHTSYNC RGB via native HID++ 2.0 first, falling back to `ratbagd`.
    pub async fn set_leds(&self, config: &RgbConfig) -> Result<(), LogiHubError> {
        if let Some(ref native) = self.native {
            match native.set_leds(config).await {
                Ok(()) => {
                    self.note_native_active();
                    return Ok(());
                }
                Err(err) if is_eeprom_rate_limited_error(&err) => return Err(err),
                Err(err) => self.note_fallback_active(Some(&err)),
            }
        }
        self.fallback.set_leds(config).await
    }

    /// Remaps a mouse button via native HID++ 2.0 (`0x8100`) first, falling back cleanly to `ratbagd`
    /// when `0x8100` sector read/write is unavailable or the mouse is in Host mode.
    ///
    /// Rejects invalid actions upfront and never falls back to `ratbagd` when `EepromCommitGuard`
    /// trips its burst protection (`RateLimited`).
    pub async fn set_button_mapping(&self, index: u8, action: &str) -> Result<(), LogiHubError> {
        let canonical = validate_button_action(action)?;
        self.invalidate_enrichment_cache().await;
        if let Some(ref native) = self.native {
            match native.set_button_mapping(index, &canonical).await {
                Ok(()) => {
                    self.note_native_active();
                    return Ok(());
                }
                Err(err) if is_eeprom_rate_limited_error(&err) => return Err(err),
                Err(err) => self.note_fallback_active(Some(&err)),
            }
        }
        self.fallback.set_button_mapping(index, &canonical).await
    }

    /// Applies an entire [`MouseSettings`] natively first (including atomic `0x8100` button batch),
    /// delegating multi-stage DPI lists and unavailable `0x8100` writes to `ratbagd` without
    /// bypassing `EepromCommitGuard`.
    pub async fn apply_mouse_profile(&self, mouse: &MouseSettings) -> Vec<String> {
        self.apply_mouse_profile_opts(mouse, true).await
    }

    /// Applies [`MouseSettings`] with optional RGB skipping so cross-device LIGHTSYNC sync can
    /// fire G403 and G733 LEDs simultaneously via `tokio::join!`.
    pub async fn apply_mouse_profile_opts(
        &self,
        mouse: &MouseSettings,
        include_rgb: bool,
    ) -> Vec<String> {
        self.invalidate_enrichment_cache().await;
        let mut warnings = Vec::new();
        if let Some(ref native) = self.native {
            match native.apply_mouse_profile_core(mouse, include_rgb).await {
                Ok(()) => {
                    self.note_native_active();
                    if mouse.dpi_stages.len() > 1 {
                        match validate_dpi_stages(&mouse.dpi_stages) {
                            Ok(()) => match self.fallback.set_dpi_stages(&mouse.dpi_stages).await {
                                Ok(()) => {}
                                Err(err) if is_eeprom_rate_limited_error(&err) => {
                                    warnings.push(format!("G403 commit: {err}"));
                                    return warnings;
                                }
                                Err(LogiHubError::DeviceNotFound(msg)) => {
                                    debug!(error = %msg, "G403 ratbagd unavailable for multi-stage DPI sync");
                                }
                                Err(err) => warnings.push(format!("G403 dpi_stages: {err}")),
                            },
                            Err(err) => warnings.push(format!("G403 dpi_stages: {err}")),
                        }
                    }
                    if !mouse.buttons.is_empty() {
                        match native.set_button_mappings_batch(&mouse.buttons).await {
                            Ok(()) => return warnings,
                            Err(err) if is_eeprom_rate_limited_error(&err) => {
                                warnings.push(format!("G403 commit: {err}"));
                                return warnings;
                            }
                            Err(err) => {
                                self.note_fallback_active(Some(&err));
                                for btn in &mouse.buttons {
                                    if let Err(fb_err) = self
                                        .fallback
                                        .set_button_mapping(btn.index, &btn.action)
                                        .await
                                    {
                                        warnings
                                            .push(format!("G403 button {}: {fb_err}", btn.index));
                                    }
                                }
                            }
                        }
                    }
                    return warnings;
                }
                Err(err) if is_eeprom_rate_limited_error(&err) => {
                    warnings.push(format!("G403 commit: {err}"));
                    return warnings;
                }
                Err(err) => self.note_fallback_active(Some(&err)),
            }
        }
        if include_rgb {
            self.fallback.apply_mouse_profile(mouse).await
        } else {
            self.fallback.apply_mouse_profile_no_rgb(mouse).await
        }
    }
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
        for s in 0..=12 {
            assert_eq!(speed_to_duration_ms(s), u32::from(speed_to_period_ms(s)));
        }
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
        assert_eq!(decode_button_mapping_raw(&b), Some((1, 4)));
        assert_eq!(
            decode_button_mapping_raw(&v),
            Some((2, SPECIAL_RESOLUTION_CYCLE_UP))
        );
    }

    #[test]
    fn extract_available_profiles_handles_single_multi_and_disabled() {
        let single = [RatbagProfileSlot {
            index: 0,
            is_active: true,
            is_disabled: false,
        }];
        assert_eq!(extract_available_profiles(&single), vec![0]);

        let multi = [
            RatbagProfileSlot {
                index: 2,
                is_active: false,
                is_disabled: false,
            },
            RatbagProfileSlot {
                index: 0,
                is_active: true,
                is_disabled: false,
            },
            RatbagProfileSlot {
                index: 1,
                is_active: false,
                is_disabled: true,
            },
        ];
        assert_eq!(extract_available_profiles(&multi), vec![0, 2]);

        let all_disabled_with_active = [
            RatbagProfileSlot {
                index: 0,
                is_active: true,
                is_disabled: true,
            },
            RatbagProfileSlot {
                index: 1,
                is_active: false,
                is_disabled: true,
            },
        ];
        assert_eq!(
            extract_available_profiles(&all_disabled_with_active),
            vec![0]
        );
    }

    #[test]
    fn resolve_onboard_profile_validates_slots_and_skips_active_noop() {
        assert!(matches!(
            resolve_onboard_profile_action(0, &[]),
            Err(LogiHubError::Unsupported(_))
        ));

        let g403_single = [RatbagProfileSlot {
            index: 0,
            is_active: true,
            is_disabled: false,
        }];
        assert_eq!(
            resolve_onboard_profile_action(0, &g403_single).unwrap(),
            ProfileSwitchAction::NoOpAlreadyActive
        );
        let err_slot2 = resolve_onboard_profile_action(1, &g403_single).unwrap_err();
        assert!(matches!(err_slot2, LogiHubError::Unsupported(_)));
        assert!(err_slot2.to_string().contains("Slot 2"));

        let g403_multi = [
            RatbagProfileSlot {
                index: 0,
                is_active: true,
                is_disabled: false,
            },
            RatbagProfileSlot {
                index: 1,
                is_active: false,
                is_disabled: false,
            },
            RatbagProfileSlot {
                index: 2,
                is_active: false,
                is_disabled: true,
            },
        ];
        assert_eq!(
            resolve_onboard_profile_action(1, &g403_multi).unwrap(),
            ProfileSwitchAction::SwitchTo(1)
        );
        assert!(matches!(
            resolve_onboard_profile_action(2, &g403_multi),
            Err(LogiHubError::Unsupported(_))
        ));
    }

    #[test]
    fn eeprom_commit_guard_paces_and_limits_bursts() {
        let mut guard =
            EepromCommitGuard::new(Duration::from_millis(350), Duration::from_secs(10), 6);
        let base = Instant::now();

        assert_eq!(guard.evaluate_commit(base), CommitDecision::Allow);
        guard.record_commit(base);
        guard.record_noop();
        assert_eq!(guard.stats(), (1, 1));

        // Within min_interval -> Delay
        assert_eq!(
            guard.evaluate_commit(base + Duration::from_millis(100)),
            CommitDecision::Delay(Duration::from_millis(250))
        );

        // Fill up to max_commits_per_window (6)
        for i in 1u64..6 {
            let t = base + Duration::from_millis(i * 400);
            assert_eq!(guard.evaluate_commit(t), CommitDecision::Allow);
            guard.record_commit(t);
        }

        // 7th commit inside 10s window -> RateLimited
        let burst_t = base + Duration::from_secs(3);
        assert!(matches!(
            guard.evaluate_commit(burst_t),
            CommitDecision::RateLimited { .. }
        ));

        // After burst_window expires, commits are allowed again
        assert_eq!(
            guard.evaluate_commit(base + Duration::from_secs(11)),
            CommitDecision::Allow
        );
    }

    #[test]
    fn led_diff_and_active_dpi_plan_skip_redundant_writes() {
        let current_led = LedZoneState {
            mode: 1,
            color: Some((0, 184, 252)),
            brightness: Some(255),
            duration_ms: Some(6000),
        };
        let noop = compute_led_diff(&current_led, 1, (0, 184, 252), 255, 6000);
        assert!(!noop.any_change());

        // Fixed mode ignores duration changes
        let noop_fixed_dur = compute_led_diff(&current_led, 1, (0, 184, 252), 255, 2000);
        assert!(!noop_fixed_dur.any_change());

        // Color change only writes color
        let color_only = compute_led_diff(&current_led, 1, (255, 0, 0), 255, 6000);
        assert!(color_only.any_change());
        assert!(!color_only.write_mode);
        assert!(color_only.write_color);
        assert!(!color_only.write_brightness);
        assert!(!color_only.write_duration);

        // Off mode skips color/brightness/duration
        let off_diff = compute_led_diff(&current_led, 0, (0, 0, 0), 0, 6000);
        assert!(off_diff.write_mode);
        assert!(!off_diff.write_color);
        assert!(!off_diff.write_brightness);
        assert!(!off_diff.write_duration);

        let stages = [(Some(400), false), (Some(800), true), (Some(1600), false)];
        assert_eq!(
            plan_active_dpi_change(&stages, 800).unwrap(),
            ActiveDpiPlan::NoOp
        );
        assert_eq!(
            plan_active_dpi_change(&stages, 1600).unwrap(),
            ActiveDpiPlan::ActivateStage(2)
        );
        assert_eq!(
            plan_active_dpi_change(&stages, 1200).unwrap(),
            ActiveDpiPlan::UpdateAndActivate {
                stage_index: 1,
                write_resolution: true,
                activate: false,
            }
        );
    }

    type MockResponseQueue = Arc<std::sync::Mutex<VecDeque<Result<[u8; 20], LogiHubError>>>>;
    type MockCallLog = Arc<std::sync::Mutex<Vec<(u8, u8, Vec<u8>)>>>;

    #[derive(Clone)]
    struct MockHidppMouseTransport {
        responses: MockResponseQueue,
        calls: MockCallLog,
    }

    impl MockHidppMouseTransport {
        fn new() -> Self {
            Self {
                responses: Arc::new(std::sync::Mutex::new(VecDeque::new())),
                calls: Arc::new(std::sync::Mutex::new(Vec::new())),
            }
        }

        fn push_ok(&self, feat_idx: u8, fn_sw: u8, payload: &[u8]) {
            let mut f = [0u8; 20];
            f[0] = 0x11;
            f[1] = 0xff;
            f[2] = feat_idx;
            f[3] = fn_sw;
            let len = payload.len().min(16);
            f[4..4 + len].copy_from_slice(&payload[..len]);
            self.responses.lock().unwrap().push_back(Ok(f));
        }

        fn push_err(&self, err: LogiHubError) {
            self.responses.lock().unwrap().push_back(Err(err));
        }

        fn call_count(&self) -> usize {
            self.calls.lock().unwrap().len()
        }
    }

    impl HidppAsyncTransport for MockHidppMouseTransport {
        fn exchange<'a>(
            &'a self,
            _target: HidppTarget,
            feature_idx: u8,
            fn_sw: u8,
            params: &'a [u8],
        ) -> BoxFuture<'a, Result<[u8; 20], LogiHubError>> {
            Box::pin(async move {
                self.calls
                    .lock()
                    .unwrap()
                    .push((feature_idx, fn_sw, params.to_vec()));
                self.responses
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or_else(|| Err(LogiHubError::DeviceNotFound("mock offline".into())))
            })
        }
    }

    struct MockFallback {
        read_calls: std::sync::atomic::AtomicUsize,
        dpi_calls: std::sync::Mutex<Vec<u16>>,
        dpi_stages_calls: std::sync::Mutex<Vec<Vec<u16>>>,
        button_calls: std::sync::Mutex<Vec<(u8, String)>>,
        state_override: std::sync::Mutex<Option<G403State>>,
    }

    impl Default for MockFallback {
        fn default() -> Self {
            Self {
                read_calls: std::sync::atomic::AtomicUsize::new(0),
                dpi_calls: std::sync::Mutex::new(Vec::new()),
                dpi_stages_calls: std::sync::Mutex::new(Vec::new()),
                button_calls: std::sync::Mutex::new(Vec::new()),
                state_override: std::sync::Mutex::new(None),
            }
        }
    }

    impl MockFallback {
        fn with_state(state: G403State) -> Self {
            Self {
                state_override: std::sync::Mutex::new(Some(state)),
                ..Self::default()
            }
        }
    }

    impl G403FallbackBackend for MockFallback {
        fn read_state(&self) -> BoxFuture<'_, Result<G403State, LogiHubError>> {
            Box::pin(async move {
                self.read_calls.fetch_add(1, Ordering::Relaxed);
                if let Some(state) = self.state_override.lock().unwrap().clone() {
                    return Ok(state);
                }
                Ok(G403State {
                    connected: true,
                    dpi_stages: vec![800],
                    active_dpi: Some(800),
                    polling_rate_hz: Some(1000),
                    active_profile: Some(0),
                    available_profiles: vec![0],
                    ..G403State::default()
                })
            })
        }

        fn set_active_dpi(&self, dpi: u16) -> BoxFuture<'_, Result<(), LogiHubError>> {
            Box::pin(async move {
                self.dpi_calls.lock().unwrap().push(dpi);
                Ok(())
            })
        }

        fn set_dpi_stages<'a>(
            &'a self,
            stages: &'a [u16],
        ) -> BoxFuture<'a, Result<(), LogiHubError>> {
            Box::pin(async move {
                self.dpi_stages_calls.lock().unwrap().push(stages.to_vec());
                Ok(())
            })
        }

        fn set_polling_rate(&self, _rate_hz: u16) -> BoxFuture<'_, Result<(), LogiHubError>> {
            Box::pin(async move { Ok(()) })
        }

        fn set_onboard_profile(&self, _index: u8) -> BoxFuture<'_, Result<(), LogiHubError>> {
            Box::pin(async move { Ok(()) })
        }

        fn set_leds<'a>(
            &'a self,
            _config: &'a RgbConfig,
        ) -> BoxFuture<'a, Result<(), LogiHubError>> {
            Box::pin(async move { Ok(()) })
        }

        fn set_button_mapping<'a>(
            &'a self,
            index: u8,
            action: &'a str,
        ) -> BoxFuture<'a, Result<(), LogiHubError>> {
            Box::pin(async move {
                self.button_calls
                    .lock()
                    .unwrap()
                    .push((index, action.to_string()));
                Ok(())
            })
        }

        fn apply_mouse_profile<'a>(
            &'a self,
            _mouse: &'a MouseSettings,
        ) -> BoxFuture<'a, Vec<String>> {
            Box::pin(async move { Vec::new() })
        }
    }

    #[tokio::test]
    async fn native_hidpp_g403_reads_state_and_skips_noop_dpi() {
        let transport = MockHidppMouseTransport::new();
        // read_state: resolve 0x2201 -> 0x03, get_dpi -> 1600
        transport.push_ok(0x00, 0x0a, &[0x03, 0, 1]);
        transport.push_ok(0x03, 0x2a, &[0x00, 0x06, 0x40, 0x03, 0x20]);
        // resolve 0x8060 -> 0x05, get_report_rate -> 1ms (1000Hz)
        transport.push_ok(0x00, 0x0a, &[0x05, 0, 0]);
        transport.push_ok(0x05, 0x1a, &[0x01]);
        // resolve 0x8100 -> 0x08, desc(2 profiles, 6 buttons, 256B), active(0x0002), dir
        transport.push_ok(0x00, 0x0a, &[0x08, 0, 0]);
        transport.push_ok(0x08, 0x0a, &[1, 1, 1, 2, 1, 6, 4, 0x01, 0x00, 0, 2]);
        transport.push_ok(0x08, 0x4a, &[0x00, 0x02]);
        transport.push_ok(
            0x08,
            0x5a,
            &[0x00, 0x01, 0x01, 0, 0x00, 0x02, 0x01, 0, 0xFF, 0xFF, 0, 0],
        );

        let fallback = MockFallback::default();
        let guard = Arc::new(Mutex::new(EepromCommitGuard::default()));
        let native = NativeHidppG403Backend::with_eeprom_guard(transport.clone(), guard.clone());
        let hybrid = G403HybridBackend::with_backends(Some(native), fallback);

        let state = hybrid.read_state().await.unwrap();
        assert!(state.connected);
        assert_eq!(state.active_dpi, Some(1600));
        assert_eq!(state.dpi_stages, vec![800, 1600]);
        assert_eq!(state.polling_rate_hz, Some(1000));
        assert_eq!(state.active_profile, Some(1));
        assert_eq!(state.available_profiles, vec![0, 1]);

        // set_active_dpi(1600) is a hardware no-op -> reads DPI, skips write, records noop
        let calls_before = transport.call_count();
        transport.push_ok(0x00, 0x0a, &[0x03, 0, 1]);
        transport.push_ok(0x03, 0x2a, &[0x00, 0x06, 0x40, 0x03, 0x20]);
        hybrid.set_active_dpi(1600).await.unwrap();
        assert_eq!(transport.call_count(), calls_before + 2);
        assert_eq!(guard.lock().await.stats(), (0, 1));
    }

    #[tokio::test]
    async fn hybrid_backend_respects_eeprom_guard_and_falls_back_on_hidraw_failure() {
        // Part 1: EepromCommitGuard rate-limit must NOT trigger ratbagd fallback
        let transport = MockHidppMouseTransport::new();
        let guard = Arc::new(Mutex::new(EepromCommitGuard::new(
            Duration::from_millis(0),
            Duration::from_secs(10),
            1,
        )));
        // 1st LED write succeeds (resolves 0x8071 -> 0x09, getInfo, setControl, setCluster)
        transport.push_ok(0x00, 0x0a, &[0x09, 0, 0]);
        transport.push_ok(0x09, 0x0a, &[0xFF, 0x00, 0x01]);
        transport.push_ok(0x09, 0x5a, &[]);
        transport.push_ok(0x09, 0x1a, &[]);

        let fallback = MockFallback::default();
        let native = NativeHidppG403Backend::with_eeprom_guard(transport.clone(), guard.clone());
        let hybrid = G403HybridBackend::with_backends(Some(native), fallback);

        hybrid.set_leds(&RgbConfig::default()).await.unwrap();
        assert_eq!(guard.lock().await.stats(), (1, 0));

        // 2nd distinct LED write hits burst limit (1/10s) and returns Unsupported directly
        let second_cfg = RgbConfig {
            color_hex: "#FF0000".into(),
            ..RgbConfig::default()
        };
        let err = hybrid.set_leds(&second_cfg).await.unwrap_err();
        assert!(is_eeprom_rate_limited_error(&err));

        // Part 2: When native HID++ fails with DeviceNotFound, hybrid falls back to ratbagd
        let offline_transport = MockHidppMouseTransport::new();
        let fallback2 = MockFallback::default();
        let native2 = NativeHidppG403Backend::with_eeprom_guard(
            offline_transport,
            Arc::new(Mutex::new(EepromCommitGuard::default())),
        );
        let hybrid2 = G403HybridBackend::with_backends(Some(native2), fallback2);

        let fallback_state = hybrid2.read_state().await.unwrap();
        assert_eq!(fallback_state.active_dpi, Some(800));
        hybrid2.set_active_dpi(2400).await.unwrap();
        hybrid2.set_button_mapping(4, "dpi_cycle_up").await.unwrap();
        assert_eq!(hybrid2.fallback.read_calls.load(Ordering::Relaxed), 1);
        assert_eq!(*hybrid2.fallback.dpi_calls.lock().unwrap(), vec![2400]);
        assert_eq!(
            *hybrid2.fallback.button_calls.lock().unwrap(),
            vec![(4, "dpi_cycle_up".to_string())]
        );
    }

    fn build_g403_sector(bindings: &[[u8; 4]]) -> Vec<u8> {
        use crate::hidpp20::{ONBOARD_BUTTON_ENTRY_SIZE, ONBOARD_BUTTON_TABLE_OFFSET, crc16_ccitt};
        let mut sector = vec![0u8; 64];
        for (i, b) in bindings.iter().enumerate() {
            let off = ONBOARD_BUTTON_TABLE_OFFSET + i * ONBOARD_BUTTON_ENTRY_SIZE;
            sector[off..off + 4].copy_from_slice(b);
        }
        let crc_off = sector.len() - 2;
        let [hi, lo] = crc16_ccitt(&sector[..crc_off]).to_be_bytes();
        sector[crc_off] = hi;
        sector[crc_off + 1] = lo;
        sector
    }

    #[tokio::test]
    async fn hybrid_button_remap_prefers_native_skips_noop_and_respects_eeprom_guard() {
        let sector = build_g403_sector(&[
            [0x80, 0x01, 0x00, 0x01],
            [0x80, 0x01, 0x00, 0x02],
            [0x80, 0x01, 0x00, 0x04],
            [0x80, 0x01, 0x00, 0x08],
            [0x80, 0x01, 0x00, 0x10],
            [0x90, 0x05, 0x00, 0x00],
        ]);

        let transport = MockHidppMouseTransport::new();
        let guard = Arc::new(Mutex::new(EepromCommitGuard::new(
            Duration::from_millis(0),
            Duration::from_secs(10),
            1,
        )));

        // 1) No-op remap (button 5 is already dpi_cycle_up) -> no EEPROM commit, no fallback
        transport.push_ok(0x00, 0x0a, &[0x08, 0, 0]); // resolve 0x8100 -> 0x08
        transport.push_ok(0x08, 0x0a, &[1, 1, 1, 3, 1, 6, 4, 0x00, 64, 0, 2]);
        transport.push_ok(0x08, 0x4a, &[0x00, 0x01]);
        for chunk in sector.chunks(16) {
            transport.push_ok(0x08, 0x5a, chunk);
        }

        let fallback = MockFallback::default();
        let native = NativeHidppG403Backend::with_eeprom_guard(transport.clone(), guard.clone());
        let hybrid = G403HybridBackend::with_backends(Some(native), fallback);

        // Invalid button action is rejected before touching native or fallback
        assert!(hybrid.set_button_mapping(4, "button 9").await.is_err());
        assert_eq!(transport.call_count(), 0);
        assert!(hybrid.fallback.button_calls.lock().unwrap().is_empty());

        hybrid.set_button_mapping(5, "dpi_cycle_up").await.unwrap();
        assert_eq!(guard.lock().await.stats(), (0, 1));
        assert!(hybrid.fallback.button_calls.lock().unwrap().is_empty());

        // 2) Real remap -> commits once via 0x8100 fn6..fn8
        transport.push_ok(0x00, 0x0a, &[0x08, 0, 0]);
        transport.push_ok(0x08, 0x0a, &[1, 1, 1, 3, 1, 6, 4, 0x00, 64, 0, 2]);
        transport.push_ok(0x08, 0x4a, &[0x00, 0x01]);
        for chunk in sector.chunks(16) {
            transport.push_ok(0x08, 0x5a, chunk);
        }
        transport.push_ok(0x08, 0x6a, &[]);
        for _ in 0..4 {
            transport.push_ok(0x08, 0x7a, &[]);
        }
        transport.push_ok(0x08, 0x8a, &[]);

        hybrid
            .set_button_mapping(4, "dpi_cycle_down")
            .await
            .unwrap();
        assert_eq!(guard.lock().await.stats(), (1, 1));
        assert!(hybrid.fallback.button_calls.lock().unwrap().is_empty());

        // 3) 2nd write hits EepromCommitGuard burst limit (1/10s) and must NOT fall back to ratbagd
        transport.push_ok(0x00, 0x0a, &[0x08, 0, 0]);
        transport.push_ok(0x08, 0x0a, &[1, 1, 1, 3, 1, 6, 4, 0x00, 64, 0, 2]);
        transport.push_ok(0x08, 0x4a, &[0x00, 0x01]);
        for chunk in sector.chunks(16) {
            transport.push_ok(0x08, 0x5a, chunk);
        }
        let err = hybrid.set_button_mapping(4, "disabled").await.unwrap_err();
        assert!(is_eeprom_rate_limited_error(&err));
        assert!(hybrid.fallback.button_calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn hybrid_apply_mouse_profile_batches_buttons_natively_and_falls_back_when_offline() {
        let sector = build_g403_sector(&[
            [0x80, 0x01, 0x00, 0x01],
            [0x80, 0x01, 0x00, 0x02],
            [0x80, 0x01, 0x00, 0x04],
            [0x80, 0x01, 0x00, 0x08],
            [0x80, 0x01, 0x00, 0x10],
            [0x90, 0x05, 0x00, 0x00],
        ]);
        let transport = MockHidppMouseTransport::new();
        let guard = Arc::new(Mutex::new(EepromCommitGuard::new(
            Duration::from_millis(0),
            Duration::from_secs(10),
            6,
        )));

        // DPI matches (800), polling matches (1000), RGB writes once, buttons batch-write once
        transport.push_ok(0x00, 0x0a, &[0x03, 0, 1]); // 0x2201
        transport.push_ok(0x03, 0x2a, &[0x00, 0x03, 0x20, 0x03, 0x20]); // 800 DPI
        transport.push_ok(0x00, 0x0a, &[0x05, 0, 0]); // 0x8060
        transport.push_ok(0x05, 0x1a, &[0x01]); // 1000 Hz
        transport.push_ok(0x00, 0x0a, &[0x09, 0, 0]); // 0x8071
        transport.push_ok(0x09, 0x0a, &[0xFF, 0x00, 0x01]);
        transport.push_ok(0x09, 0x5a, &[]);
        transport.push_ok(0x09, 0x1a, &[]);
        // batch buttons: resolve 0x8100 -> 0x08, desc, active, 4 chunks, fn6, 4x fn7, fn8
        transport.push_ok(0x00, 0x0a, &[0x08, 0, 0]);
        transport.push_ok(0x08, 0x0a, &[1, 1, 1, 3, 1, 6, 4, 0x00, 64, 0, 2]);
        transport.push_ok(0x08, 0x4a, &[0x00, 0x01]);
        for chunk in sector.chunks(16) {
            transport.push_ok(0x08, 0x5a, chunk);
        }
        transport.push_ok(0x08, 0x6a, &[]);
        for _ in 0..4 {
            transport.push_ok(0x08, 0x7a, &[]);
        }
        transport.push_ok(0x08, 0x8a, &[]);

        let mouse = MouseSettings {
            active_dpi: 800,
            polling_rate_hz: 1000,
            buttons: vec![
                ButtonMapping {
                    index: 3,
                    action: "dpi_cycle_down".into(),
                },
                ButtonMapping {
                    index: 4,
                    action: "disabled".into(),
                },
            ],
            ..MouseSettings::default()
        };

        let hybrid = G403HybridBackend::with_backends(
            Some(NativeHidppG403Backend::with_eeprom_guard(
                transport.clone(),
                guard.clone(),
            )),
            MockFallback::default(),
        );
        let warnings = hybrid.apply_mouse_profile(&mouse).await;
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        // 1 commit for RGB + 1 batched commit for both buttons; 2 no-ops (DPI + polling)
        assert_eq!(guard.lock().await.stats(), (2, 2));
        assert!(hybrid.fallback.button_calls.lock().unwrap().is_empty());
    }

    fn sample_g403_buttons() -> Vec<ButtonMapping> {
        vec![
            ButtonMapping {
                index: 0,
                action: "button 1".into(),
            },
            ButtonMapping {
                index: 1,
                action: "button 2".into(),
            },
            ButtonMapping {
                index: 2,
                action: "button 3".into(),
            },
            ButtonMapping {
                index: 3,
                action: "button 4".into(),
            },
            ButtonMapping {
                index: 4,
                action: "button 5".into(),
            },
            ButtonMapping {
                index: 5,
                action: "dpi_cycle_up".into(),
            },
        ]
    }

    fn push_native_host_mode_read(transport: &MockHidppMouseTransport) {
        // 0x2201 -> current=800, default=800 (produces dpi_stages=[800])
        transport.push_ok(0x00, 0x0a, &[0x03, 0, 1]);
        transport.push_ok(0x03, 0x2a, &[0x00, 0x03, 0x20, 0x03, 0x20]);
        // 0x8060 -> 1ms (1000 Hz)
        transport.push_ok(0x00, 0x0a, &[0x05, 0, 0]);
        transport.push_ok(0x05, 0x1a, &[0x01]);
        // 0x8100 -> Host mode (active_sector=0x0000): list_onboard_slots + read_onboard_buttons
        transport.push_ok(0x00, 0x0a, &[0x08, 0, 0]);
        transport.push_ok(0x08, 0x0a, &[1, 1, 1, 3, 1, 6, 4, 0x00, 64, 0, 2]);
        transport.push_ok(0x08, 0x4a, &[0x00, 0x00]);
        transport.push_ok(
            0x08,
            0x5a,
            &[0x00, 0x01, 0x01, 0, 0xFF, 0xFF, 0, 0, 0xFF, 0xFF, 0, 0],
        );
        // read_onboard_buttons: desc + active_sector=0x0000 -> Unsupported(host mode) -> buttons=[]
        transport.push_ok(0x08, 0x0a, &[1, 1, 1, 3, 1, 6, 4, 0x00, 64, 0, 2]);
        transport.push_ok(0x08, 0x4a, &[0x00, 0x00]);
    }

    #[tokio::test]
    async fn hybrid_enriches_empty_buttons_and_single_stage_from_ratbagd_with_cache() {
        let transport = MockHidppMouseTransport::new();
        push_native_host_mode_read(&transport);
        push_native_host_mode_read(&transport);

        let fallback = MockFallback::with_state(G403State {
            connected: true,
            dpi_stages: vec![400, 800, 1600, 3200, 6000],
            active_dpi: Some(1600),
            polling_rate_hz: Some(500),
            active_profile: Some(0),
            available_profiles: vec![0, 1],
            rgb: RgbConfig {
                color_hex: "#FF0000".into(),
                ..RgbConfig::default()
            },
            buttons: sample_g403_buttons(),
        });

        let guard = Arc::new(Mutex::new(EepromCommitGuard::default()));
        let native = NativeHidppG403Backend::with_eeprom_guard(transport, guard);
        let hybrid = G403HybridBackend::with_backends(Some(native), fallback);

        let state = hybrid.read_state().await.unwrap();
        assert_eq!(state.dpi_stages, vec![400, 800, 1600, 3200, 6000]);
        assert_eq!(state.buttons, sample_g403_buttons());
        // Native live sensor / RGB values are preserved rather than overwritten by ratbagd
        assert_eq!(state.active_dpi, Some(800));
        assert_eq!(state.polling_rate_hz, Some(1000));
        assert_eq!(state.rgb.color_hex, "#FF0000");
        assert_eq!(state.active_profile, Some(0));
        assert_eq!(state.available_profiles, vec![0]);
        assert_eq!(hybrid.fallback.read_calls.load(Ordering::Relaxed), 1);

        // Second poll reuses cached ratbagd enrichment without querying D-Bus again
        let state2 = hybrid.read_state().await.unwrap();
        assert_eq!(state2.dpi_stages, vec![400, 800, 1600, 3200, 6000]);
        assert_eq!(state2.buttons.len(), 6);
        assert_eq!(hybrid.fallback.read_calls.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn hybrid_preserves_complete_native_state_without_querying_ratbagd() {
        let sector = build_g403_sector(&[
            [0x80, 0x01, 0x00, 0x01],
            [0x80, 0x01, 0x00, 0x02],
            [0x80, 0x01, 0x00, 0x04],
            [0x80, 0x01, 0x00, 0x08],
            [0x80, 0x01, 0x00, 0x10],
            [0x90, 0x05, 0x00, 0x00],
        ]);
        let transport = MockHidppMouseTransport::new();
        // 0x2201 -> current=1600, default=800 (2 distinct stages)
        transport.push_ok(0x00, 0x0a, &[0x03, 0, 1]);
        transport.push_ok(0x03, 0x2a, &[0x00, 0x06, 0x40, 0x03, 0x20]);
        // 0x8060 -> 1000 Hz
        transport.push_ok(0x00, 0x0a, &[0x05, 0, 0]);
        transport.push_ok(0x05, 0x1a, &[0x01]);
        // 0x8100 -> 2 onboard profiles + 6 buttons read natively
        transport.push_ok(0x00, 0x0a, &[0x08, 0, 0]);
        transport.push_ok(0x08, 0x0a, &[1, 1, 1, 2, 1, 6, 4, 0x00, 64, 0, 2]);
        transport.push_ok(0x08, 0x4a, &[0x00, 0x01]);
        transport.push_ok(
            0x08,
            0x5a,
            &[0x00, 0x01, 0x01, 0, 0x00, 0x02, 0x01, 0, 0xFF, 0xFF, 0, 0],
        );
        transport.push_ok(0x08, 0x0a, &[1, 1, 1, 2, 1, 6, 4, 0x00, 64, 0, 2]);
        transport.push_ok(0x08, 0x4a, &[0x00, 0x01]);
        for chunk in sector.chunks(16) {
            transport.push_ok(0x08, 0x5a, chunk);
        }

        let fallback = MockFallback::with_state(G403State {
            connected: true,
            dpi_stages: vec![400, 800, 1600, 3200, 6000],
            active_dpi: Some(400),
            polling_rate_hz: Some(250),
            active_profile: Some(0),
            available_profiles: vec![0],
            rgb: RgbConfig::default(),
            buttons: vec![ButtonMapping {
                index: 0,
                action: "disabled".into(),
            }],
        });

        let guard = Arc::new(Mutex::new(EepromCommitGuard::default()));
        let native = NativeHidppG403Backend::with_eeprom_guard(transport, guard);
        let hybrid = G403HybridBackend::with_backends(Some(native), fallback);

        let state = hybrid.read_state().await.unwrap();
        assert_eq!(state.dpi_stages, vec![400, 800, 1600, 3200, 6000]);
        assert_eq!(state.buttons, sample_g403_buttons());
        assert_eq!(state.available_profiles, vec![0, 1]);
        assert_eq!(hybrid.fallback.read_calls.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn hybrid_button_and_dpi_stages_fall_back_on_host_mode_and_respect_rate_limit() {
        // 1) Host mode (active_sector = 0x0000) -> native 0x8100 fails cleanly -> ratbagd fallback
        let transport = MockHidppMouseTransport::new();
        transport.push_ok(0x00, 0x0a, &[0x08, 0, 0]);
        transport.push_ok(0x08, 0x0a, &[1, 1, 1, 3, 1, 6, 4, 0x00, 64, 0, 2]);
        transport.push_ok(0x08, 0x4a, &[0x00, 0x00]);

        let guard = Arc::new(Mutex::new(EepromCommitGuard::new(
            Duration::from_millis(0),
            Duration::from_secs(10),
            1,
        )));
        let native = NativeHidppG403Backend::with_eeprom_guard(transport.clone(), guard.clone());
        let hybrid = G403HybridBackend::with_backends(Some(native), MockFallback::default());

        hybrid
            .set_button_mapping(4, "dpi_cycle_down")
            .await
            .unwrap();
        assert_eq!(
            *hybrid.fallback.button_calls.lock().unwrap(),
            vec![(4, "dpi_cycle_down".to_string())]
        );
        // Native failed before committing, so native EEPROM guard budget was not consumed
        assert_eq!(guard.lock().await.stats(), (0, 0));

        // 2) Multi-stage DPI list delegates cleanly to ratbagd even when active DPI is in the list
        let stages = vec![400, 800, 1600, 3200, 6000];
        hybrid.set_dpi_stages(&stages).await.unwrap();
        assert_eq!(
            *hybrid.fallback.dpi_stages_calls.lock().unwrap(),
            vec![stages]
        );

        // 3) Once EepromCommitGuard is RateLimited, set_button_mapping MUST NOT fall back to ratbagd
        let sector = build_g403_sector(&[
            [0x80, 0x01, 0x00, 0x01],
            [0x80, 0x01, 0x00, 0x02],
            [0x80, 0x01, 0x00, 0x04],
            [0x80, 0x01, 0x00, 0x08],
            [0x80, 0x01, 0x00, 0x10],
            [0x90, 0x05, 0x00, 0x00],
        ]);
        guard.lock().await.record_commit(Instant::now());
        transport.push_ok(0x00, 0x0a, &[0x08, 0, 0]);
        transport.push_ok(0x08, 0x0a, &[1, 1, 1, 3, 1, 6, 4, 0x00, 64, 0, 2]);
        transport.push_ok(0x08, 0x4a, &[0x00, 0x01]);
        for chunk in sector.chunks(16) {
            transport.push_ok(0x08, 0x5a, chunk);
        }
        let err = hybrid.set_button_mapping(4, "disabled").await.unwrap_err();
        assert!(is_eeprom_rate_limited_error(&err));
        assert_eq!(hybrid.fallback.button_calls.lock().unwrap().len(), 1);

        // 4) Hardware/transport error on native 0x8100 falls back cleanly to ratbagd
        let err_transport = MockHidppMouseTransport::new();
        err_transport.push_err(LogiHubError::Unsupported(
            "HID++ 0x8100 unsupported in current mode".into(),
        ));
        let hybrid_err = G403HybridBackend::with_backends(
            Some(NativeHidppG403Backend::with_eeprom_guard(
                err_transport,
                Arc::new(Mutex::new(EepromCommitGuard::default())),
            )),
            MockFallback::default(),
        );
        hybrid_err.set_button_mapping(3, "button 4").await.unwrap();
        assert_eq!(
            *hybrid_err.fallback.button_calls.lock().unwrap(),
            vec![(3, "button 4".to_string())]
        );
    }
}
