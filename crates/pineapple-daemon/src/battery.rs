//! Smart Battery Engine: voltage smoothing, Li-Po percentage curve, and drain estimation.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use pineapple_core::models::{BatteryState, ChargingState};

use crate::g733::G733RawBattery;

/// Exponential moving average smoothing factor for Li-Po voltage telemetry.
/// Absorbs +/-20 mV transient ADC spikes without introducing permanent percentage offset.
const EMA_ALPHA: f32 = 0.15;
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
            last_valid: BatteryState::default(),
            last_charging: ChargingState::Unknown,
            consecutive_invalid: 0,
        }
    }

    /// Seeds the last persisted stable battery `%` so brief reconnects do not jump wildly.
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

        // Flush EMA and monotonic floor immediately on charger plug/unplug transitions.
        if self.last_charging != ChargingState::Unknown && raw.charging != self.last_charging {
            self.ema_mv = None;
            self.drain_history.clear();
            self.last_valid.percentage = None;
            self.seed_pct = None;
        }
        self.last_charging = raw.charging;

        let is_charging_or_full =
            matches!(raw.charging, ChargingState::Charging | ChargingState::Full);

        // Adopt persisted seed on first reading after brief reconnect if within sane range.
        if self.ema_mv.is_none()
            && !is_charging_or_full
            && let Some(seed) = self.seed_pct.take()
        {
            let raw_pct = voltage_to_percentage(raw.voltage_mv);
            if raw_pct.abs_diff(seed) <= SEED_MAX_DIFF_PCT {
                let seed_mv = f32::from(percentage_to_voltage(seed));
                self.ema_mv =
                    Some(seed_mv * (1.0 - EMA_ALPHA) + f32::from(raw.voltage_mv) * EMA_ALPHA);
                self.last_valid.percentage = Some(seed);
            }
        }

        let ema = match self.ema_mv {
            Some(prev) => prev * (1.0 - EMA_ALPHA) + f32::from(raw.voltage_mv) * EMA_ALPHA,
            None => f32::from(raw.voltage_mv),
        };
        self.ema_mv = Some(ema);

        let smoothed_mv = ema.round() as u16;
        let candidate_pct = if raw.charging == ChargingState::Full {
            100
        } else {
            voltage_to_percentage(smoothed_mv)
        };

        // Threshold deadband + 1%-per-step rate limiter + strict monotonic discharging.
        let percentage = match self.last_valid.percentage {
            None => candidate_pct,
            Some(prev_pct) => {
                if raw.charging == ChargingState::Full {
                    if smoothed_mv >= 4150 || prev_pct >= 99 {
                        100
                    } else {
                        (prev_pct + 1).min(100)
                    }
                } else if raw.charging == ChargingState::Charging {
                    let next_up = (prev_pct + 1).min(100);
                    let up_threshold_mv = f32::from(percentage_to_voltage(next_up));
                    if candidate_pct > prev_pct && ema >= up_threshold_mv {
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

        let estimated_minutes = if !is_charging_or_full {
            self.drain_history.push_back((now, percentage));
            if self.drain_history.len() > 240 {
                self.drain_history.pop_front();
            }
            Some(self.estimate_remaining_minutes(
                now,
                percentage,
                leds_enabled,
                calibrated_rated_mins,
            ))
        } else {
            self.drain_history.clear();
            None
        };

        self.last_valid = BatteryState {
            voltage_mv: Some(smoothed_mv),
            percentage: Some(percentage),
            charging: raw.charging,
            estimated_minutes,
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
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(voltage_mv: u16, charging: ChargingState) -> G733RawBattery {
        G733RawBattery {
            voltage_mv,
            charging,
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

        let (conn, chg) = engine.record_reading(raw(4150, ChargingState::Charging), t0, true);
        assert!(conn);
        assert_eq!(chg.voltage_mv, Some(4150));
        assert_eq!(chg.estimated_minutes, None);

        // Unplugging must flush 4150 mV immediately so 3920 mV is reported without lag.
        let (conn2, dis) = engine.record_reading(
            raw(3920, ChargingState::Discharging),
            t0 + Duration::from_secs(15),
            true,
        );
        assert!(conn2);
        assert_eq!(dis.voltage_mv, Some(3920));
        assert_eq!(dis.percentage, Some(70));
        assert_eq!(dis.estimated_minutes, Some(840)); // 70% of 1200m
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

        // Switching to Charging flushes monotonic cap and allows percentage to rise.
        let (_, s3) = engine.record_reading(
            raw(4070, ChargingState::Charging),
            t0 + Duration::from_secs(30),
            true,
        );
        assert_eq!(s3.percentage, Some(90));
        assert_eq!(s3.estimated_minutes, None);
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
}
