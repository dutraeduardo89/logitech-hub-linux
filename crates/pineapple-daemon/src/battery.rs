//! Smart Battery Engine: voltage smoothing, Li-Po percentage curve, and drain estimation.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use pineapple_core::models::{BatteryState, ChargingState};

use crate::g733::G733RawBattery;

const SMOOTHING_WINDOW: usize = 5;
const MIN_VALID_MV: u16 = 2800;
const MAX_VALID_MV: u16 = 4500;
const MIN_ESTIMATE_SPAN: Duration = Duration::from_secs(300);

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

/// Stateful battery telemetry processor handling transient glitches and drain estimation.
#[derive(Debug)]
pub struct BatteryEngine {
    voltages: VecDeque<u16>,
    drain_history: VecDeque<(Instant, u8)>,
    last_valid: BatteryState,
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
        }
    }

    /// Processes a raw battery reading at timestamp `now` and returns the updated state.
    ///
    /// Out-of-range readings (including the G733 power-on `0 mV` quirk) are ignored so the
    /// last valid battery state is preserved until valid telemetry resumes.
    pub fn record_reading(&mut self, raw: G733RawBattery, now: Instant) -> BatteryState {
        if !(MIN_VALID_MV..=MAX_VALID_MV).contains(&raw.voltage_mv) {
            return self.last_valid.clone();
        }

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
            // Cap history to 240 samples (~1 hour at 15s intervals).
            if self.drain_history.len() > 240 {
                self.drain_history.pop_front();
            }
            self.estimate_remaining_minutes(now, percentage)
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
        self.last_valid.clone()
    }

    /// Clears discharge history on disconnect while preserving the last known battery state.
    pub fn on_disconnect(&mut self) -> BatteryState {
        self.drain_history.clear();
        self.last_valid.clone()
    }

    fn estimate_remaining_minutes(&self, now: Instant, current_pct: u8) -> Option<u32> {
        let (first_time, first_pct) = *self.drain_history.front()?;
        let elapsed = now.checked_duration_since(first_time)?;
        if elapsed < MIN_ESTIMATE_SPAN || first_pct <= current_pct {
            return None;
        }

        let dropped = u64::from(first_pct - current_pct);
        let elapsed_mins = elapsed.as_secs() / 60;
        if elapsed_mins == 0 {
            return None;
        }

        let remaining = (u64::from(current_pct) * elapsed_mins) / dropped;
        Some(remaining as u32)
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
    fn moving_average_smooths_voltage() {
        let mut engine = BatteryEngine::new();
        let t0 = Instant::now();

        let s1 = engine.record_reading(raw(3900, ChargingState::Discharging), t0);
        assert_eq!(s1.voltage_mv, Some(3900));

        let s2 = engine.record_reading(
            raw(4000, ChargingState::Discharging),
            t0 + Duration::from_secs(15),
        );
        assert_eq!(s2.voltage_mv, Some(3950));
    }

    #[test]
    fn rejects_zero_and_out_of_range_voltages_and_recovers() {
        let mut engine = BatteryEngine::new();
        let t0 = Instant::now();

        let valid = engine.record_reading(raw(3920, ChargingState::Discharging), t0);
        assert_eq!(valid.voltage_mv, Some(3920));
        assert_eq!(valid.percentage, Some(70));

        // G733 power-on 0 mV quirk must preserve last valid reading.
        let after_zero = engine.record_reading(
            raw(0, ChargingState::Discharging),
            t0 + Duration::from_secs(15),
        );
        assert_eq!(after_zero, valid);

        let after_high = engine.record_reading(
            raw(6000, ChargingState::Discharging),
            t0 + Duration::from_secs(30),
        );
        assert_eq!(after_high, valid);

        // Recovers when valid readings resume.
        let recovered = engine.record_reading(
            raw(3920, ChargingState::Discharging),
            t0 + Duration::from_secs(45),
        );
        assert_eq!(recovered.voltage_mv, Some(3920));
    }

    #[test]
    fn drain_estimate_requires_sufficient_span_and_resets_on_charge_or_disconnect() {
        let mut engine = BatteryEngine::new();
        let t0 = Instant::now();

        let s1 = engine.record_reading(raw(3990, ChargingState::Discharging), t0);
        assert_eq!(s1.percentage, Some(80));
        assert_eq!(s1.estimated_minutes, None);

        // 10 minutes later, dropped from 80% (3990 mV) to 70% (3850..3920 smoothed).
        // Feed 5 readings of 3920 mV at t0 + 600s so window averages to 3920 mV (70%).
        let mut last = s1;
        for i in 1..=5 {
            last = engine.record_reading(
                raw(3920, ChargingState::Discharging),
                t0 + Duration::from_secs(600 + i),
            );
        }
        assert_eq!(last.percentage, Some(70));
        // 10% drop in 10 min -> 70% remaining => ~70 minutes.
        assert_eq!(last.estimated_minutes, Some(70));

        // Charging clears drain history.
        let charging = engine.record_reading(
            raw(3950, ChargingState::Charging),
            t0 + Duration::from_secs(620),
        );
        assert_eq!(charging.estimated_minutes, None);

        // Disconnect clears drain history while preserving last valid state.
        let disconnected = engine.on_disconnect();
        assert_eq!(disconnected.voltage_mv, charging.voltage_mv);
        assert_eq!(disconnected.estimated_minutes, None);
    }
}
