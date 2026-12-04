//! Native Linux desktop notifications over D-Bus (`org.freedesktop.Notifications`).

use std::collections::{HashMap, HashSet};

use pineapple_core::error::PineappleError;
use pineapple_core::models::{BatteryState, ChargingState, NotificationSettings};
use zbus::Connection;
use zbus::zvariant::Value;

const NOTIFY_BUS: &str = "org.freedesktop.Notifications";
const NOTIFY_PATH: &str = "/org/freedesktop/Notifications";
const NOTIFY_IFACE: &str = "org.freedesktop.Notifications";
const HYSTERESIS_PCT: u8 = 5;

/// Battery threshold or power-state alert to present to the desktop user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryAlert {
    /// Discharging battery crossed a configured percentage milestone (e.g. 75, 50, 25, 10, 5).
    Milestone(u8),
    /// Battery reached 100% / full charge.
    Full,
    /// USB-C charger was plugged in or unplugged.
    PowerStateChanged {
        /// `true` when charging started, `false` when unplugged.
        charging: bool,
    },
}

/// Hysteresis state machine preventing repeated notifications in the same threshold band.
#[derive(Debug, Default)]
pub struct NotificationTracker {
    triggered_milestones: HashSet<u8>,
    sent_full: bool,
    last_charging: Option<ChargingState>,
}

impl NotificationTracker {
    /// Creates a new tracker with all alert latches cleared.
    pub fn new() -> Self {
        Self::default()
    }

    /// Evaluates `battery` against `settings` and returns any alerts to display.
    pub fn evaluate(
        &mut self,
        battery: &BatteryState,
        settings: &NotificationSettings,
    ) -> Vec<BatteryAlert> {
        if !settings.enabled {
            return Vec::new();
        }

        let mut alerts = Vec::new();
        let Some(pct) = battery.percentage else {
            return alerts;
        };

        // Detect charger plug / unplug transitions.
        if let Some(prev) = self.last_charging
            && prev != battery.charging
            && settings.notify_power_events
        {
            match (prev, battery.charging) {
                (ChargingState::Discharging, ChargingState::Charging | ChargingState::Full) => {
                    alerts.push(BatteryAlert::PowerStateChanged { charging: true });
                }
                (ChargingState::Charging | ChargingState::Full, ChargingState::Discharging) => {
                    alerts.push(BatteryAlert::PowerStateChanged { charging: false });
                }
                _ => {}
            }
        }
        if battery.charging != ChargingState::Unknown {
            self.last_charging = Some(battery.charging);
        }

        match battery.charging {
            ChargingState::Full => {
                self.triggered_milestones.clear();
                if settings.notify_full && !self.sent_full {
                    self.sent_full = true;
                    alerts.push(BatteryAlert::Full);
                }
            }
            ChargingState::Charging => {
                self.triggered_milestones.clear();
                if settings.notify_full && pct >= 100 && !self.sent_full {
                    self.sent_full = true;
                    alerts.push(BatteryAlert::Full);
                } else if pct < 98 {
                    self.sent_full = false;
                }
            }
            ChargingState::Discharging => {
                self.sent_full = false;
                // Clear latches for milestones once battery is >= threshold + 5%.
                self.triggered_milestones
                    .retain(|&m| pct <= m.saturating_add(HYSTERESIS_PCT));

                // Pick the lowest crossed, un-triggered milestone so a jump from 100% -> 10%
                // emits one alert rather than spamming every higher threshold at once.
                let mut crossed: Vec<u8> = settings
                    .thresholds
                    .iter()
                    .copied()
                    .filter(|&m| pct <= m && !self.triggered_milestones.contains(&m))
                    .collect();
                crossed.sort_unstable();

                if let Some(&lowest) = crossed.first() {
                    for m in crossed {
                        self.triggered_milestones.insert(m);
                    }
                    alerts.push(BatteryAlert::Milestone(lowest));
                }
            }
            ChargingState::Unknown => {}
        }

        alerts
    }
}

/// Sends a desktop notification for `alert` using `org.freedesktop.Notifications.Notify`.
pub async fn send_desktop_notification(alert: &BatteryAlert) -> Result<(), PineappleError> {
    let conn = Connection::session()
        .await
        .map_err(|err| PineappleError::Hardware(format!("session D-Bus unavailable: {err}")))?;

    let (summary, body, urgency, icon) = match alert {
        BatteryAlert::Milestone(pct) if *pct <= 10 => (
            "Logitech G733 Critical Battery",
            format!("Headset battery is critically low ({pct}%). Connect USB-C charger."),
            2u8,
            "battery-caution",
        ),
        BatteryAlert::Milestone(pct) => (
            "Logitech G733 Battery",
            format!("Headset battery is at {pct}%."),
            1u8,
            "battery-low",
        ),
        BatteryAlert::Full => (
            "Logitech G733 Fully Charged",
            "Headset battery reached 100%.".to_string(),
            1u8,
            "battery-full-charged",
        ),
        BatteryAlert::PowerStateChanged { charging: true } => (
            "Logitech G733 Charging",
            "USB-C charger connected.".to_string(),
            0u8,
            "battery-good-charging",
        ),
        BatteryAlert::PowerStateChanged { charging: false } => (
            "Logitech G733 Unplugged",
            "Running on wireless battery.".to_string(),
            0u8,
            "audio-headset",
        ),
    };

    let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
    hints.insert("urgency", Value::from(urgency));
    let actions: Vec<&str> = Vec::new();
    let timeout_ms: i32 = -1;

    conn.call_method(
        Some(NOTIFY_BUS),
        NOTIFY_PATH,
        Some(NOTIFY_IFACE),
        "Notify",
        &(
            "Logitech Hub Linux",
            0u32,
            icon,
            summary,
            body.as_str(),
            actions,
            hints,
            timeout_ms,
        ),
    )
    .await
    .map_err(|err| PineappleError::Hardware(format!("D-Bus Notify failed: {err}")))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(pct: u8, charging: ChargingState) -> BatteryState {
        BatteryState {
            voltage_mv: Some(3800),
            percentage: Some(pct),
            charging,
            estimated_minutes: None,
        }
    }

    #[test]
    fn milestone_alerts_suppress_repeats_and_respect_hysteresis() {
        let mut tracker = NotificationTracker::new();
        let cfg = NotificationSettings::default(); // [75, 50, 25, 10, 5]

        assert_eq!(
            tracker.evaluate(&state(75, ChargingState::Discharging), &cfg),
            vec![BatteryAlert::Milestone(75)]
        );
        assert!(
            tracker
                .evaluate(&state(74, ChargingState::Discharging), &cfg)
                .is_empty()
        );
        assert_eq!(
            tracker.evaluate(&state(50, ChargingState::Discharging), &cfg),
            vec![BatteryAlert::Milestone(50)]
        );
        assert_eq!(
            tracker.evaluate(&state(10, ChargingState::Discharging), &cfg),
            vec![BatteryAlert::Milestone(10)]
        );
        assert_eq!(
            tracker.evaluate(&state(5, ChargingState::Discharging), &cfg),
            vec![BatteryAlert::Milestone(5)]
        );

        // Rising slightly to 9% does not clear 5% latch (hysteresis +5% => >10%).
        assert!(
            tracker
                .evaluate(&state(9, ChargingState::Discharging), &cfg)
                .is_empty()
        );
        // Rising above 80% clears all latches.
        assert!(
            tracker
                .evaluate(&state(85, ChargingState::Discharging), &cfg)
                .is_empty()
        );
        assert_eq!(
            tracker.evaluate(&state(75, ChargingState::Discharging), &cfg),
            vec![BatteryAlert::Milestone(75)]
        );
    }

    #[test]
    fn power_state_and_full_charge_alerts() {
        let mut tracker = NotificationTracker::new();
        let cfg = NotificationSettings::default();

        assert!(
            tracker
                .evaluate(&state(80, ChargingState::Discharging), &cfg)
                .is_empty()
        );
        assert_eq!(
            tracker.evaluate(&state(80, ChargingState::Charging), &cfg),
            vec![BatteryAlert::PowerStateChanged { charging: true }]
        );
        assert_eq!(
            tracker.evaluate(&state(100, ChargingState::Full), &cfg),
            vec![BatteryAlert::Full]
        );
        assert_eq!(
            tracker.evaluate(&state(99, ChargingState::Discharging), &cfg),
            vec![BatteryAlert::PowerStateChanged { charging: false }]
        );
    }
}
