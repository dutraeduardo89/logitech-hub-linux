//! Smart Battery Engine: voltage smoothing, Li-Po percentage curve, and drain estimation.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use logihub_core::models::{BatteryState, ChargingState};

use crate::g733::G733RawBattery;

/// Exponential moving average smoothing factor for Li-Po voltage telemetry.
/// Absorbs +/-20 mV transient ADC spikes without introducing permanent percentage offset.
const EMA_ALPHA: f32 = 0.40;
/// Maximum deviation (%) for adopting a persisted battery seed on brief reconnects.
const SEED_MAX_DIFF_PCT: u8 = 12;
/// Consecutive failed HID++ probes or invalid frames required before marking the headset offline.
pub const OFFLINE_FAILURE_THRESHOLD: u8 = 3;
const MIN_VALID_MV: u16 = 2800;
const MAX_VALID_MV: u16 = 4500;
const CONNECT_DEBOUNCE: Duration = Duration::from_secs(2);
const MIN_ESTIMATE_SPAN: Duration = Duration::from_secs(300);
const FULL_WEIGHT_SPAN_SECS: u64 = 1800;
const RATED_MINS_LEDS_ON: u32 = 1200; // ~20h
const RATED_MINS_LEDS_OFF: u32 = 1740; // ~29h

/// G733 Li-Po voltage-to-percentage anchor points `(millivolts, percentage)`.
const LIPO_CURVE: &[(u16, u8)] = &[
    (3500, 0),
    (3600, 10),
    (3680, 20),
    (3730, 30),
    (3770, 40),
    (3810, 50),
    (3860, 60),
    (3920, 70),
    (3990, 80),
    (4070, 90),
    (4180, 100),
];

/// Converts a smoothed Li-Po voltage in millivolts into a 0-100 percentage.
pub fn voltage_to_percentage(mv: u16) -> u8 {
    if mv <= LIPO_CURVE[0].0 {
        return 0;
    }
    let last = LIPO_CURVE[LIPO_CURVE.len() - 1];
    if mv >= last.0 {
        return 100;
    }

    for pair in LIPO_CURVE.windows(2) {
        let (v0, p0) = pair[0];
        let (v1, p1) = pair[1];
        if mv >= v0 && mv <= v1 {
            let dv = u32::from(v1 - v0);
            let dp = u32::from(p1 - p0);
            let offset = u32::from(mv - v0);
            return (u32::from(p0) + (offset * dp) / dv) as u8;
        }
    }

    0
}

/// Converts a 0-100 percentage back to its nominal Li-Po voltage anchor in millivolts.
pub fn percentage_to_voltage(pct: u8) -> u16 {
    let clamped = pct.min(100);
    if clamped == 0 {
        return LIPO_CURVE[0].0;
    }
    if clamped == 100 {
        return LIPO_CURVE[LIPO_CURVE.len() - 1].0;
    }
    for pair in LIPO_CURVE.windows(2) {
        let (v0, p0) = pair[0];
        let (v1, p1) = pair[1];
        if clamped >= p0 && clamped <= p1 {
            let dv = u32::from(v1 - v0);
            let dp = u32::from(p1 - p0);
            let offset = u32::from(clamped - p0);
            return (u32::from(v0) + (offset * dv) / dp) as u16;
        }
    }
    LIPO_CURVE[0].0
}

/// Compensates raw USB-C charging voltage for Li-Po CC/CV internal-resistance overpotential.
///
/// Plugging in USB-C raises terminal voltage by ~110 mV during constant-current charging,
/// tapering linearly to 0 mV as constant-voltage current tapers near 4200 mV.
pub fn compensate_charging_mv(raw_mv: u16) -> u16 {
    const CC_OFFSET_MV: u32 = 110;
    const CV_TAPER_START_MV: u32 = 4050;
    const CV_FULL_MV: u32 = 4200;

    let mv = u32::from(raw_mv);
    let offset = if mv <= CV_TAPER_START_MV {
        CC_OFFSET_MV
    } else if mv >= CV_FULL_MV {
        0
    } else {
        (CC_OFFSET_MV * (CV_FULL_MV - mv)) / (CV_FULL_MV - CV_TAPER_START_MV)
    };
    raw_mv.saturating_sub(offset as u16)
}

/// Explicit per-device connection lifecycle state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DeviceLifecycle {
    /// Device is offline, powered off, or unplugged.
    #[default]
    Disconnected,
    /// USB/HID++ activity detected; waiting 2s debounce before full sync.
    Connecting {
        /// Timestamp when connection attempt began.
        since: Instant,
    },
    /// Ready to run HID++ feature discovery and reapply active profile.
    Syncing,
    /// Device is online and synchronized with daemon/profile state.
    Online,
}

impl DeviceLifecycle {
    /// Advances the lifecycle on a valid hardware response or hotplug event.
    ///
    /// Returns `true` on the transition into `Syncing` so callers know to reapply the profile.
    pub fn on_activity(&mut self, now: Instant) -> bool {
        match *self {
            Self::Disconnected => {
                *self = Self::Connecting { since: now };
                false
            }
            Self::Connecting { since } => {
                if now.saturating_duration_since(since) >= CONNECT_DEBOUNCE {
                    *self = Self::Syncing;
                    true
                } else {
                    false
                }
            }
            Self::Syncing => {
                *self = Self::Online;
                false
            }
            Self::Online => false,
        }
    }

    /// Marks the lifecycle `Online` once profile sync completes.
    pub fn mark_synced(&mut self) {
        if *self == Self::Syncing {
            *self = Self::Online;
        }
    }

    /// Transitions immediately to `Disconnected`.
    pub fn on_disconnect(&mut self) {
        *self = Self::Disconnected;
    }
}

/// Stateful battery telemetry processor handling power transitions, glitches, and drain estimation.
#[derive(Debug)]
pub struct BatteryEngine {
    ema_mv: Option<f32>,
    seed_pct: Option<u8>,
    drain_history: VecDeque<(Instant, u8)>,
    charge_history: VecDeque<(Instant, u8)>,
    drain_rate_ema: Option<f64>,
    charge_rate_ema: Option<f64>,
    last_rate_pct: Option<(Instant, u8)>,
    last_valid: BatteryState,
    last_charging: ChargingState,
    consecutive_invalid: u8,
}

impl Default for BatteryEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl BatteryEngine {
    /// Creates an empty `BatteryEngine` with no prior readings.
    pub fn new() -> Self {
        Self {
            ema_mv: None,
            seed_pct: None,
            drain_history: VecDeque::new(),
            charge_history: VecDeque::new(),
            drain_rate_ema: None,
            charge_rate_ema: None,
            last_rate_pct: None,
            last_valid: BatteryState::default(),
            last_charging: ChargingState::Unknown,
            consecutive_invalid: 0,
        }
    }

    /// Seeds a baseline battery `%` (retained for deterministic tests; live daemon reads hardware directly).
    #[allow(dead_code)]
    pub fn seed_persisted_percentage(&mut self, pct: u8) {
        self.seed_pct = Some(pct.min(100));
    }

    /// Returns the number of consecutive failed probes currently accumulated (`0..3`).
    pub fn pending_failures(&self) -> u8 {
        self.consecutive_invalid
    }

    /// Processes a raw battery reading at `now` and returns `(is_connected, BatteryState)`.
    ///
    /// - Flushes the smoothing buffer immediately when power state transitions (`charging` <-> `discharging`).
    /// - Debounces transient out-of-range/0 mV glitches for up to 2s; consecutive invalid readings
    ///   mark the headset offline (`is_connected = false`) and clear stale telemetry.
    /// - Provides an immediate baseline remaining-time estimate blended with live discharge rate.
    #[allow(dead_code)]
    pub fn record_reading(
        &mut self,
        raw: G733RawBattery,
        now: Instant,
        leds_enabled: bool,
    ) -> (bool, BatteryState) {
        self.record_reading_with_calibration(raw, now, leds_enabled, None)
    }

    /// Like `record_reading`, but uses `calibrated_rated_mins` (when available) as the baseline.
    pub fn record_reading_with_calibration(
        &mut self,
        raw: G733RawBattery,
        now: Instant,
        leds_enabled: bool,
        calibrated_rated_mins: Option<u32>,
    ) -> (bool, BatteryState) {
        if !(MIN_VALID_MV..=MAX_VALID_MV).contains(&raw.voltage_mv) {
            return self.record_probe_failure();
        }

        self.consecutive_invalid = 0;

        // Preserve previous known charging state on transient `Unknown` status frames
        // so brief HID++ glitches do not flush EMA or trigger false state flips.
        let mut effective_charging = if raw.charging == ChargingState::Unknown
            && self.last_charging != ChargingState::Unknown
        {
            self.last_charging
        } else {
            raw.charging
        };

        if let Some(pct) = raw.reported_pct {
            if effective_charging == ChargingState::Charging && pct >= 100 {
                effective_charging = ChargingState::Full;
            }
        } else if effective_charging == ChargingState::Charging && raw.voltage_mv >= 4195 {
            effective_charging = ChargingState::Full;
        }

        // Flush EMA and rate history on charger plug/unplug transitions,
        // while preserving last_valid.percentage for smooth continuity without artificial jumps.
        if self.last_charging != ChargingState::Unknown && effective_charging != self.last_charging
        {
            self.ema_mv = None;
            self.drain_history.clear();
            self.charge_history.clear();
            self.drain_rate_ema = None;
            self.charge_rate_ema = None;
            self.last_rate_pct = None;
            self.seed_pct = None;
        }
        self.last_charging = effective_charging;

        let (percentage, stored_voltage_mv) = if let Some(pct) = raw.reported_pct {
            let candidate_pct = if effective_charging == ChargingState::Full {
                100
            } else {
                pct.min(100)
            };
            let ema = f32::from(percentage_to_voltage(candidate_pct));
            self.ema_mv = Some(ema);

            let percentage = match self.last_valid.percentage {
                None => candidate_pct,
                Some(prev_pct) => {
                    if effective_charging == ChargingState::Full {
                        100
                    } else if effective_charging == ChargingState::Charging {
                        candidate_pct.max(prev_pct)
                    } else {
                        let next_down = prev_pct.saturating_sub(1);
                        let down_threshold_mv = f32::from(percentage_to_voltage(next_down));
                        if candidate_pct < prev_pct && ema <= down_threshold_mv + 0.5 {
                            next_down
                        } else {
                            prev_pct
                        }
                    }
                }
            };
            (percentage, None)
        } else {
            let is_charging_or_full = matches!(
                effective_charging,
                ChargingState::Charging | ChargingState::Full
            );
            let effective_mv = if effective_charging == ChargingState::Charging {
                compensate_charging_mv(raw.voltage_mv)
            } else {
                raw.voltage_mv
            };

            // Adopt explicit seed once without double-applying EMA.
            let mut seeded_now = false;
            if self.ema_mv.is_none()
                && !is_charging_or_full
                && let Some(seed) = self.seed_pct.take()
            {
                let raw_pct = voltage_to_percentage(effective_mv);
                if raw_pct.abs_diff(seed) <= SEED_MAX_DIFF_PCT {
                    let seed_mv = f32::from(percentage_to_voltage(seed));
                    self.ema_mv =
                        Some(seed_mv * (1.0 - EMA_ALPHA) + f32::from(effective_mv) * EMA_ALPHA);
                    self.last_valid.percentage = Some(seed);
                    seeded_now = true;
                }
            }

            let ema = if seeded_now {
                self.ema_mv.unwrap_or_else(|| f32::from(effective_mv))
            } else {
                match self.ema_mv {
                    Some(prev) => prev * (1.0 - EMA_ALPHA) + f32::from(effective_mv) * EMA_ALPHA,
                    None => f32::from(effective_mv),
                }
            };
            self.ema_mv = Some(ema);

            let smoothed_mv = ema.round() as u16;
            let candidate_pct = if effective_charging == ChargingState::Full
                || (effective_charging == ChargingState::Charging && raw.voltage_mv >= 4195)
            {
                100
            } else {
                voltage_to_percentage(smoothed_mv)
            };

            // Threshold deadband + 1%-per-step rate limiter + strict monotonic discharging.
            let percentage = match self.last_valid.percentage {
                None => candidate_pct,
                Some(prev_pct) => {
                    if effective_charging == ChargingState::Full {
                        100
                    } else if effective_charging == ChargingState::Charging {
                        let next_up = (prev_pct + 1).min(100);
                        let up_threshold_mv = f32::from(percentage_to_voltage(next_up));
                        if (candidate_pct == 100 && raw.voltage_mv >= 4195)
                            || (candidate_pct > prev_pct && ema >= up_threshold_mv)
                        {
                            next_up
                        } else {
                            prev_pct
                        }
                    } else {
                        let next_down = prev_pct.saturating_sub(1);
                        let down_threshold_mv = f32::from(percentage_to_voltage(next_down));
                        if candidate_pct < prev_pct && ema <= down_threshold_mv + 0.5 {
                            next_down
                        } else {
                            prev_pct
                        }
                    }
                }
            };
            (percentage, Some(raw.voltage_mv))
        };

        // Update in-memory session EMA of observed charge/discharge rate (minutes per 1%)
        // whenever percentage moves in the expected direction across >= 60s.
        match self.last_rate_pct {
            None => {
                self.last_rate_pct = Some((now, percentage));
            }
            Some((prev_t, prev_p)) => {
                let step_mins = now.saturating_duration_since(prev_t).as_secs_f64() / 60.0;
                if effective_charging == ChargingState::Charging
                    && percentage > prev_p
                    && step_mins >= 0.5
                {
                    let rate = (step_mins / f64::from(percentage - prev_p)).clamp(0.4, 15.0);
                    self.charge_rate_ema = Some(match self.charge_rate_ema {
                        Some(old) => old * 0.7 + rate * 0.3,
                        None => rate,
                    });
                    self.last_rate_pct = Some((now, percentage));
                } else if matches!(
                    effective_charging,
                    ChargingState::Discharging | ChargingState::Unknown
                ) && prev_p > percentage
                    && step_mins >= 1.0
                {
                    let rate = (step_mins / f64::from(prev_p - percentage)).clamp(3.0, 45.0);
                    self.drain_rate_ema = Some(match self.drain_rate_ema {
                        Some(old) => old * 0.7 + rate * 0.3,
                        None => rate,
                    });
                    self.last_rate_pct = Some((now, percentage));
                }
            }
        }

        let (estimated_minutes, estimated_charge_minutes) = match effective_charging {
            ChargingState::Full => {
                self.drain_history.clear();
                self.charge_history.clear();
                (None, None)
            }
            ChargingState::Charging => {
                self.drain_history.clear();
                if percentage >= 100 {
                    (None, None)
                } else {
                    self.charge_history.push_back((now, percentage));
                    if self.charge_history.len() > 240 {
                        self.charge_history.pop_front();
                    }
                    let eta = self.estimate_minutes_to_full(now, percentage);
                    (Some(eta), Some(eta))
                }
            }
            ChargingState::Discharging | ChargingState::Unknown => {
                self.charge_history.clear();
                self.drain_history.push_back((now, percentage));
                if self.drain_history.len() > 240 {
                    self.drain_history.pop_front();
                }
                let rem = self.estimate_remaining_minutes(
                    now,
                    percentage,
                    leds_enabled,
                    calibrated_rated_mins,
                );
                (Some(rem), None)
            }
        };

        self.last_valid = BatteryState {
            voltage_mv: stored_voltage_mv,
            percentage: Some(percentage),
            charging: effective_charging,
            estimated_minutes,
            estimated_charge_minutes,
        };
        (true, self.last_valid.clone())
    }

    /// Records a failed HID++ probe or invalid reading.
    ///
    /// Requires `OFFLINE_FAILURE_THRESHOLD` (3) consecutive failures before marking the headset offline.
    pub fn record_probe_failure(&mut self) -> (bool, BatteryState) {
        self.consecutive_invalid = self.consecutive_invalid.saturating_add(1);
        if self.consecutive_invalid >= OFFLINE_FAILURE_THRESHOLD {
            let cleared = self.on_disconnect();
            return (false, cleared);
        }
        (
            self.last_valid.percentage.is_some(),
            self.last_valid.clone(),
        )
    }

    /// Clears all cached telemetry and smoothing buffers when the headset powers off or disconnects.
    pub fn on_disconnect(&mut self) -> BatteryState {
        self.ema_mv = None;
        self.drain_history.clear();
        self.charge_history.clear();
        self.drain_rate_ema = None;
        self.charge_rate_ema = None;
        self.last_rate_pct = None;
        self.last_valid = BatteryState::default();
        self.last_charging = ChargingState::Unknown;
        self.consecutive_invalid = 0;
        BatteryState::default()
    }

    /// Returns observed `minutes_per_percent` over the current discharge window if >= 5 min & >= 1%.
    pub fn observed_minutes_per_percent(&self, now: Instant) -> Option<f32> {
        let (first_time, first_pct) = self.drain_history.front().copied()?;
        let current_pct = self.last_valid.percentage?;
        let elapsed = now.checked_duration_since(first_time)?;
        if elapsed < MIN_ESTIMATE_SPAN || first_pct <= current_pct {
            return None;
        }
        let dropped = f32::from(first_pct - current_pct);
        let mins = elapsed.as_secs_f32() / 60.0;
        Some(mins / dropped)
    }

    fn estimate_remaining_minutes(
        &self,
        now: Instant,
        current_pct: u8,
        leds_enabled: bool,
        calibrated_rated_mins: Option<u32>,
    ) -> u32 {
        let rated = calibrated_rated_mins.unwrap_or(if leds_enabled {
            RATED_MINS_LEDS_ON
        } else {
            RATED_MINS_LEDS_OFF
        });
        let baseline = (rated * u32::from(current_pct)) / 100;

        let Some((first_time, first_pct)) = self.drain_history.front().copied() else {
            return baseline;
        };
        let Some(elapsed) = now.checked_duration_since(first_time) else {
            return baseline;
        };
        if elapsed < MIN_ESTIMATE_SPAN || first_pct <= current_pct {
            return baseline;
        }

        let dropped = u64::from(first_pct - current_pct);
        let elapsed_mins = elapsed.as_secs() / 60;
        if elapsed_mins == 0 {
            return baseline;
        }

        let measured = ((u64::from(current_pct) * elapsed_mins) / dropped) as u32;
        let span_secs = elapsed
            .as_secs()
            .clamp(MIN_ESTIMATE_SPAN.as_secs(), FULL_WEIGHT_SPAN_SECS);
        let ramp = (span_secs - MIN_ESTIMATE_SPAN.as_secs()) as f64
            / (FULL_WEIGHT_SPAN_SECS - MIN_ESTIMATE_SPAN.as_secs()) as f64;
        let weight = 0.25 + 0.75 * ramp;
        ((f64::from(measured) * weight) + (f64::from(baseline) * (1.0 - weight))).round() as u32
    }

    /// Builds a fallback USB-C charging `BatteryState` when `046d:0ab6` is present on USB
    /// while the headset is switched off and its wired HID++ ADC does not answer directly.
    pub fn fallback_charging_state(&self) -> BatteryState {
        BatteryState {
            voltage_mv: None,
            percentage: None,
            charging: ChargingState::Charging,
            estimated_minutes: None,
            estimated_charge_minutes: None,
        }
    }

    /// Baseline CC/CV minutes-to-full estimate from battery percentage alone.
    pub fn baseline_minutes_to_full(current_pct: u8) -> u32 {
        let pct = current_pct.min(100);
        if pct >= 100 {
            return 0;
        }
        let cc_pct = 80u8.saturating_sub(pct);
        let cv_pct = 100u8.saturating_sub(pct.max(80));
        (f64::from(cc_pct) * 1.5 + f64::from(cv_pct) * 2.2)
            .round()
            .max(2.0) as u32
    }

    /// Estimates minutes remaining until 100% charge using a two-stage CC/CV baseline
    /// blended with session EMA charging rate and elapsed charge window.
    fn estimate_minutes_to_full(&self, now: Instant, current_pct: u8) -> u32 {
        let pct = current_pct.min(100);
        if pct >= 100 {
            return 0;
        }
        let baseline = Self::baseline_minutes_to_full(pct);
        let remaining_pct = f64::from(100 - pct);

        if let Some(ema_rate) = self.charge_rate_ema {
            let ema_eta = (remaining_pct * ema_rate).max(1.0);
            if let Some((first_time, first_pct)) = self.charge_history.front().copied()
                && let Some(elapsed) = now.checked_duration_since(first_time)
                && elapsed >= MIN_ESTIMATE_SPAN
                && pct > first_pct
            {
                let gained = f64::from(pct - first_pct);
                let elapsed_mins = elapsed.as_secs_f64() / 60.0;
                let window_eta = (remaining_pct * elapsed_mins / gained).max(1.0);
                return ((ema_eta * 0.4) + (window_eta * 0.35) + (f64::from(baseline) * 0.25))
                    .round() as u32;
            }
            return ((ema_eta * 0.55) + (f64::from(baseline) * 0.45)).round() as u32;
        }

        let Some((first_time, first_pct)) = self.charge_history.front().copied() else {
            return baseline;
        };
        let Some(elapsed) = now.checked_duration_since(first_time) else {
            return baseline;
        };
        if elapsed < MIN_ESTIMATE_SPAN || pct <= first_pct {
            return baseline;
        }
        let gained = u64::from(pct - first_pct);
        let elapsed_mins = elapsed.as_secs() / 60;
        if elapsed_mins == 0 {
            return baseline;
        }
        let measured = ((u64::from(100 - pct) * elapsed_mins) / gained).max(1) as u32;
        ((f64::from(measured) * 0.6) + (f64::from(baseline) * 0.4)).round() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(voltage_mv: u16, charging: ChargingState) -> G733RawBattery {
        G733RawBattery {
            voltage_mv,
            charging,
            reported_pct: None,
        }
    }

    #[test]
    fn voltage_curve_anchors_and_interpolation() {
        assert_eq!(voltage_to_percentage(3400), 0);
        assert_eq!(voltage_to_percentage(3500), 0);
        assert_eq!(voltage_to_percentage(3810), 50);
        assert_eq!(voltage_to_percentage(4180), 100);
        assert_eq!(voltage_to_percentage(4300), 100);
        assert_eq!(voltage_to_percentage(3790), 45);
    }

    #[test]
    fn charger_transition_flushes_smoothing_buffer() {
        let mut engine = BatteryEngine::new();
        let t0 = Instant::now();

        // Charging at 4150 mV -> compensated 4113 mV (~93%) and provides time-to-full estimate.
        let (conn, chg) = engine.record_reading(raw(4150, ChargingState::Charging), t0, true);
        assert!(conn);
        assert_eq!(chg.voltage_mv, Some(4150));
        assert!(chg.estimated_minutes.is_some());
        let chg_pct = chg.percentage.unwrap();
        assert!((90..=96).contains(&chg_pct));

        // Unplugging flushes EMA immediately and transitions smoothly without jumping upward.
        let (conn2, dis) = engine.record_reading(
            raw(3920, ChargingState::Discharging),
            t0 + Duration::from_secs(15),
            true,
        );
        assert!(conn2);
        assert_eq!(dis.voltage_mv, Some(3920));
        assert_eq!(dis.percentage, Some(chg_pct - 1));
        assert!(dis.estimated_minutes.is_some());
    }

    #[test]
    fn transient_zero_debounces_then_marks_offline_on_consecutive_invalid() {
        let mut engine = BatteryEngine::new();
        let t0 = Instant::now();

        let (conn, valid) = engine.record_reading(raw(3920, ChargingState::Discharging), t0, true);
        assert!(conn);
        assert_eq!(valid.percentage, Some(70));

        // 1st and 2nd invalid 0 mV readings preserve last valid state (3-failure threshold).
        let (conn_glitch_1, after_one) = engine.record_reading(
            raw(0, ChargingState::Discharging),
            t0 + Duration::from_secs(1),
            true,
        );
        assert!(conn_glitch_1);
        assert_eq!(after_one, valid);

        let (conn_glitch_2, after_two) = engine.record_reading(
            raw(0, ChargingState::Discharging),
            t0 + Duration::from_secs(16),
            true,
        );
        assert!(conn_glitch_2);
        assert_eq!(after_two, valid);

        // 3rd consecutive 0 mV marks headset offline and clears stale state.
        let (conn_off, cleared) = engine.record_reading(
            raw(0, ChargingState::Discharging),
            t0 + Duration::from_secs(31),
            true,
        );
        assert!(!conn_off);
        assert_eq!(cleared, BatteryState::default());

        // Recovers cleanly when valid readings return.
        let (conn_back, back) = engine.record_reading(
            raw(3920, ChargingState::Discharging),
            t0 + Duration::from_secs(30),
            true,
        );
        assert!(conn_back);
        assert_eq!(back.percentage, Some(70));
    }

    #[test]
    fn baseline_and_blended_runtime_estimates() {
        let mut engine = BatteryEngine::new();
        let t0 = Instant::now();

        // LEDs off -> 29h (1740m) * 80% = 1392m.
        let (_, s1) = engine.record_reading(raw(3990, ChargingState::Discharging), t0, false);
        assert_eq!(s1.percentage, Some(80));
        assert_eq!(s1.estimated_minutes, Some(1392));

        // 30 minutes later: feed 3920 mV samples so EMA converges and rate-limiter steps smoothly to 70%.
        let mut last = s1;
        for i in 1..=35u64 {
            let (_, st) = engine.record_reading(
                raw(3920, ChargingState::Discharging),
                t0 + Duration::from_secs(1800 + i),
                false,
            );
            last = st;
        }
        assert_eq!(last.percentage, Some(70));
        assert_eq!(last.estimated_minutes, Some(210));
    }

    #[test]
    fn three_consecutive_probe_failures_required_for_offline() {
        let mut engine = BatteryEngine::new();
        let t0 = Instant::now();

        let (conn, valid) = engine.record_reading(raw(3920, ChargingState::Discharging), t0, true);
        assert!(conn);
        assert_eq!(engine.pending_failures(), 0);

        let (c1, s1) = engine.record_probe_failure();
        assert!(c1);
        assert_eq!(engine.pending_failures(), 1);
        assert_eq!(s1, valid);

        let (c2, s2) = engine.record_probe_failure();
        assert!(c2);
        assert_eq!(engine.pending_failures(), 2);
        assert_eq!(s2, valid);

        // 3rd consecutive failure transitions offline and clears cached telemetry.
        let (c3, s3) = engine.record_probe_failure();
        assert!(!c3);
        assert_eq!(engine.pending_failures(), 0);
        assert_eq!(s3, BatteryState::default());
    }

    #[test]
    fn deadband_rate_limit_and_persisted_seed_stabilize_percentage() {
        let mut engine = BatteryEngine::new();
        let t0 = Instant::now();

        // Seed 70% from recent persisted state; brief reconnect noise at 76% (3962 mV) stays anchored at 70%.
        engine.seed_persisted_percentage(70);
        let (conn, s0) = engine.record_reading(raw(3962, ChargingState::Discharging), t0, true);
        assert!(conn);
        assert_eq!(s0.percentage, Some(70));

        // Minor voltage wobble (< 18 mV deadband) never changes displayed %.
        let (_, s1) = engine.record_reading(
            raw(3908, ChargingState::Discharging),
            t0 + Duration::from_secs(15),
            true,
        );
        assert_eq!(s1.percentage, Some(70));

        // Large drop steps down by AT MOST 1% per update (rate-limited).
        let (_, s2) = engine.record_reading(
            raw(3650, ChargingState::Discharging),
            t0 + Duration::from_secs(30),
            true,
        );
        assert_eq!(s2.percentage, Some(69));
    }

    #[test]
    fn monotonic_discharging_prevents_upward_bounce_and_sets_immediate_runtime() {
        let mut engine = BatteryEngine::new();
        let t0 = Instant::now();

        // First valid reading (even with Unknown charging state) yields immediate baseline runtime.
        let (conn, s1) = engine.record_reading(raw(3920, ChargingState::Unknown), t0, true);
        assert!(conn);
        assert_eq!(s1.percentage, Some(70));
        assert_eq!(s1.estimated_minutes, Some(840)); // 70% of ~20h (1200m)

        // Higher voltage bounce during discharge must NOT increase displayed percentage.
        let (_, s2) = engine.record_reading(
            raw(4050, ChargingState::Discharging),
            t0 + Duration::from_secs(15),
            true,
        );
        assert!(s2.percentage.unwrap() <= 70);

        // Switching to Charging flushes EMA and allows percentage to step upward cleanly with time-to-full.
        let (_, s3) = engine.record_reading(
            raw(4120, ChargingState::Charging),
            t0 + Duration::from_secs(30),
            true,
        );
        assert_eq!(s3.percentage, Some(71));
        assert!(s3.estimated_minutes.is_some());
    }

    #[test]
    fn charging_voltage_compensation_prevents_plug_in_jump_and_estimates_time_to_full() {
        // CC phase subtracts 110 mV; CV phase tapers smoothly to 0 mV at 4200 mV.
        assert_eq!(compensate_charging_mv(3930), 3820);
        assert_eq!(compensate_charging_mv(4050), 3940);
        assert_eq!(compensate_charging_mv(4200), 4200);

        let mut engine = BatteryEngine::new();
        let t0 = Instant::now();

        // Discharging at 3826 mV (~53%).
        let (_, dis) = engine.record_reading(raw(3826, ChargingState::Discharging), t0, true);
        assert_eq!(dis.percentage, Some(53));

        // Plugging USB-C jumps raw mV by +110 mV (to 3936 mV); compensation keeps % stable at 53%!
        let (_, chg) = engine.record_reading(
            raw(3936, ChargingState::Charging),
            t0 + Duration::from_secs(15),
            true,
        );
        assert_eq!(chg.percentage, Some(53));
        assert!(chg.estimated_minutes.is_some());

        // Hardware reporting Full snaps reliably to 100% and clears time-to-full.
        let (_, full) = engine.record_reading(
            raw(4190, ChargingState::Full),
            t0 + Duration::from_secs(30),
            true,
        );
        assert_eq!(full.percentage, Some(100));
        assert_eq!(full.estimated_minutes, None);
    }

    #[test]
    fn device_lifecycle_transitions_debounce_then_sync() {
        let mut lc = DeviceLifecycle::default();
        let t0 = Instant::now();
        assert_eq!(lc, DeviceLifecycle::Disconnected);

        assert!(!lc.on_activity(t0));
        assert!(matches!(lc, DeviceLifecycle::Connecting { .. }));

        // Before 2s debounce, stays Connecting.
        assert!(!lc.on_activity(t0 + Duration::from_secs(1)));
        assert!(matches!(lc, DeviceLifecycle::Connecting { .. }));

        // At 2s, transitions to Syncing and requests profile reapply.
        assert!(lc.on_activity(t0 + Duration::from_secs(2)));
        assert_eq!(lc, DeviceLifecycle::Syncing);

        lc.mark_synced();
        assert_eq!(lc, DeviceLifecycle::Online);

        lc.on_disconnect();
        assert_eq!(lc, DeviceLifecycle::Disconnected);
    }

    #[test]
    fn direct_reported_pct_skips_mv_compensation_and_omits_voltage() {
        let mut engine = BatteryEngine::new();
        let t0 = Instant::now();

        let (conn, st) = engine.record_reading(
            G733RawBattery {
                voltage_mv: percentage_to_voltage(50),
                charging: ChargingState::Charging,
                reported_pct: Some(50),
            },
            t0,
            false,
        );
        assert!(conn);
        assert_eq!(st.percentage, Some(50));
        assert_eq!(st.voltage_mv, None);
        assert_eq!(st.charging, ChargingState::Charging);
        assert!(st.estimated_minutes.is_some());
    }

    #[test]
    fn charging_at_4200mv_promotes_to_full_100_percent() {
        let mut engine = BatteryEngine::new();
        let t0 = Instant::now();

        let (conn, st) = engine.record_reading(raw(4200, ChargingState::Charging), t0, true);
        assert!(conn);
        assert_eq!(st.charging, ChargingState::Full);
        assert_eq!(st.percentage, Some(100));
        assert_eq!(st.estimated_minutes, None);
    }

    #[test]
    fn fallback_charging_state_returns_unknown_percentage_without_fake_mv() {
        let engine = BatteryEngine::new();
        let fb = engine.fallback_charging_state();
        assert_eq!(fb.percentage, None);
        assert_eq!(fb.voltage_mv, None);
        assert_eq!(fb.estimated_minutes, None);
        assert_eq!(fb.estimated_charge_minutes, None);
        assert_eq!(fb.charging, ChargingState::Charging);
    }

    #[test]
    fn exposes_charging_and_discharging_etas_with_session_ema() {
        let mut engine = BatteryEngine::new();
        let t0 = Instant::now();

        // Charging at 50% -> exposes estimated_charge_minutes using CC/CV curve
        let (_, c0) = engine.record_reading(
            G733RawBattery {
                voltage_mv: percentage_to_voltage(50),
                charging: ChargingState::Charging,
                reported_pct: Some(50),
            },
            t0,
            true,
        );
        assert!(c0.estimated_charge_minutes.is_some());
        assert_eq!(c0.estimated_charge_minutes, c0.estimated_minutes);

        // Gain +10% in 6 minutes (0.6 min/pct -> faster than 1.5 baseline) pulls ETA down via EMA
        let (_, c1) = engine.record_reading(
            G733RawBattery {
                voltage_mv: percentage_to_voltage(60),
                charging: ChargingState::Charging,
                reported_pct: Some(60),
            },
            t0 + Duration::from_secs(360),
            true,
        );
        assert!(c1.estimated_charge_minutes.unwrap() < c0.estimated_charge_minutes.unwrap());

        // Reaching 100% Full clears both ETAs
        let (_, full) = engine.record_reading(
            G733RawBattery {
                voltage_mv: 4200,
                charging: ChargingState::Full,
                reported_pct: Some(100),
            },
            t0 + Duration::from_secs(900),
            true,
        );
        assert_eq!(full.estimated_charge_minutes, None);
        assert_eq!(full.estimated_minutes, None);

        // Discharging sets estimated_minutes and clears estimated_charge_minutes
        let (_, dis) = engine.record_reading(
            raw(3920, ChargingState::Discharging),
            t0 + Duration::from_secs(920),
            true,
        );
        assert_eq!(dis.estimated_charge_minutes, None);
        assert!(dis.estimated_minutes.is_some());
    }
}
