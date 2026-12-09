//! Logitech G403 HERO control over `ratbagd` D-Bus (`org.freedesktop.ratbag1`).

use std::collections::{HashMap, VecDeque};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use logihub_core::error::LogiHubError;
use logihub_core::models::{ButtonMapping, G403State, MouseSettings, RgbConfig, RgbEffect};
use tokio::sync::Mutex;
use tracing::{debug, warn};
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

        Ok(G403State {
            connected: true,
            dpi_stages,
            active_dpi,
            polling_rate_hz,
            active_profile,
            available_profiles,
            rgb: Default::default(),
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

        let led_paths = get_object_paths(&profile_props, "Leds");
        match apply_leds_diff(&conn, &led_paths, &mouse.rgb).await {
            Ok(changed) => any_changed |= changed,
            Err(err) => warnings.push(format!("G403 LEDs: {err}")),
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
pub fn encode_button_mapping(action: &str) -> Result<(u32, u32), LogiHubError> {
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
            Err(LogiHubError::Unsupported(format!(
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

async fn commit_device_guarded(
    conn: &Connection,
    device_path: &OwnedObjectPath,
) -> Result<(), LogiHubError> {
    loop {
        let decision = {
            let mut guard = eeprom_guard().lock().await;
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

    commit_device(conn, device_path).await?;
    let mut guard = eeprom_guard().lock().await;
    guard.record_commit(Instant::now());
    Ok(())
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
}
