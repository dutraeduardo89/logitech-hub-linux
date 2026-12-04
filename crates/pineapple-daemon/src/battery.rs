//! Smart Battery Engine: voltage smoothing, Li-Po percentage curve, and drain estimation.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use pineapple_core::models::{BatteryState, ChargingState};

use crate::g733::G733RawBattery;

const SMOOTHING_WINDOW: usize = 5;
const MIN_VALID_MV: u16 = 2800;
const MAX_VALID_MV: u16 = 4500;
const INVALID_DEBOUNCE: Duration = Duration::from_secs(2);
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
    voltages: VecDeque<u16>,
    drain_history: VecDeque<(Instant, u8)>,
    last_valid: BatteryState,
    last_charging: ChargingState,
    consecutive_invalid: u8,
    first_invalid_at: Option<Instant>,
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
            voltages: VecDeque::with_capacity(SMOOTHING_WINDOW),
            drain_history: VecDeque::new(),
            last_valid: BatteryState::default(),
            last_charging: ChargingState::Unknown,
            consecutive_invalid: 0,
            first_invalid_at: None,
        }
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
            self.consecutive_invalid = self.consecutive_invalid.saturating_add(1);
            let first = *self.first_invalid_at.get_or_insert(now);
            if self.consecutive_invalid >= 2
                || now.saturating_duration_since(first) > INVALID_DEBOUNCE
            {
                let cleared = self.on_disconnect();
                return (false, cleared);
            }
            return (
                self.last_valid.percentage.is_some(),
                self.last_valid.clone(),
            );
        }

        self.consecutive_invalid = 0;
        self.first_invalid_at = None;

        // Flush voltage moving average immediately on charger plug/unplug transitions.
        if self.last_charging != ChargingState::Unknown && raw.charging != self.last_charging {
            self.voltages.clear();
            self.drain_history.clear();
        }
        self.last_charging = raw.charging;

        if self.voltages.len() == SMOOTHING_WINDOW {
            self.voltages.pop_front();
        }
        self.voltages.push_back(raw.voltage_mv);

        let sum: u32 = self.voltages.iter().map(|&v| u32::from(v)).sum();
        let smoothed_mv = (sum / self.voltages.len() as u32) as u16;
        let percentage = if raw.charging == ChargingState::Full {
            100
        } else {
            voltage_to_percentage(smoothed_mv)
        };

        let estimated_minutes = if raw.charging == ChargingState::Discharging {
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

    /// Clears all cached telemetry and smoothing buffers when the headset powers off or disconnects.
    pub fn on_disconnect(&mut self) -> BatteryState {
        self.voltages.clear();
        self.drain_history.clear();
        self.last_valid = BatteryState::default();
        self.last_charging = ChargingState::Unknown;
        self.consecutive_invalid = 0;
        self.first_invalid_at = None;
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

        // Single 0 mV within 2s preserves last valid reading.
        let (conn_glitch, after_one) = engine.record_reading(
            raw(0, ChargingState::Discharging),
            t0 + Duration::from_secs(1),
            true,
        );
        assert!(conn_glitch);
        assert_eq!(after_one, valid);

        // Consecutive 0 mV marks headset offline and clears stale state.
        let (conn_off, cleared) = engine.record_reading(
            raw(0, ChargingState::Discharging),
            t0 + Duration::from_secs(16),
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

        // 30 minutes later at 70%: measured = 70 * 30 / 10 = 210m, full weight (1.0) at 30 min.
        let mut last = s1;
        for i in 1..=5 {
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
