//! Native Linux desktop notifications over D-Bus (`org.freedesktop.Notifications`).

use std::collections::HashMap;

use pineapple_core::error::PineappleError;
use pineapple_core::models::{BatteryState, ChargingState};
use zbus::Connection;
use zbus::zvariant::Value;

const NOTIFY_BUS: &str = "org.freedesktop.Notifications";
const NOTIFY_PATH: &str = "/org/freedesktop/Notifications";
const NOTIFY_IFACE: &str = "org.freedesktop.Notifications";

/// Battery threshold alert to present to the desktop user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryAlert {
    /// Battery at or below 20%.
    Low(u8),
    /// Battery at or below 10%.
    Critical(u8),
    /// Battery reached 100% / full charge.
    Full,
}

/// Hysteresis state machine preventing repeated notifications in the same threshold band.
#[derive(Debug, Default)]
pub struct NotificationTracker {
    sent_low: bool,
    sent_critical: bool,
    sent_full: bool,
}

impl NotificationTracker {
    /// Creates a new tracker with all alert latches cleared.
    pub fn new() -> Self {
        Self::default()
    }

    /// Evaluates `battery` and returns a `BatteryAlert` only when crossing a threshold.
    pub fn evaluate(&mut self, battery: &BatteryState) -> Option<BatteryAlert> {
        let pct = battery.percentage?;

        match battery.charging {
            ChargingState::Full => {
                self.sent_low = false;
                self.sent_critical = false;
                if !self.sent_full {
                    self.sent_full = true;
                    return Some(BatteryAlert::Full);
                }
                None
            }
            ChargingState::Charging => {
                self.sent_low = false;
                self.sent_critical = false;
                if pct >= 100 && !self.sent_full {
                    self.sent_full = true;
                    return Some(BatteryAlert::Full);
                }
                if pct < 98 {
                    self.sent_full = false;
                }
                None
            }
            ChargingState::Discharging => {
                self.sent_full = false;
                if pct > 25 {
                    self.sent_low = false;
                }
                if pct > 15 {
                    self.sent_critical = false;
                }

                if pct <= 10 && !self.sent_critical {
                    self.sent_critical = true;
                    self.sent_low = true;
                    return Some(BatteryAlert::Critical(pct));
                }
                if pct <= 20 && !self.sent_low {
                    self.sent_low = true;
                    return Some(BatteryAlert::Low(pct));
                }
                None
            }
            ChargingState::Unknown => None,
        }
    }
}

/// Sends a desktop notification for `alert` using `org.freedesktop.Notifications.Notify`.
pub async fn send_desktop_notification(alert: &BatteryAlert) -> Result<(), PineappleError> {
    let conn = Connection::session()
        .await
        .map_err(|err| PineappleError::Hardware(format!("session D-Bus unavailable: {err}")))?;

    let (summary, body, urgency, icon) = match alert {
        BatteryAlert::Critical(pct) => (
            "Logitech G733 Critical Battery",
            format!("Headset battery is critically low ({pct}%). Connect USB-C charger."),
            2u8,
            "battery-caution",
        ),
        BatteryAlert::Low(pct) => (
            "Logitech G733 Low Battery",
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
            "Pineapple Hub",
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
    fn low_and_critical_alerts_suppress_repeats_and_respect_hysteresis() {
        let mut tracker = NotificationTracker::new();

        assert_eq!(
            tracker.evaluate(&state(20, ChargingState::Discharging)),
            Some(BatteryAlert::Low(20))
        );
        // Same band must not spam.
        assert_eq!(
            tracker.evaluate(&state(18, ChargingState::Discharging)),
            None
        );
        // Escalation to critical <= 10%.
        assert_eq!(
            tracker.evaluate(&state(10, ChargingState::Discharging)),
            Some(BatteryAlert::Critical(10))
        );
        assert_eq!(
            tracker.evaluate(&state(9, ChargingState::Discharging)),
            None
        );

        // Rising slightly to 14% does not clear critical latch (hysteresis > 15%).
        assert_eq!(
            tracker.evaluate(&state(14, ChargingState::Discharging)),
            None
        );
        // Rising above 25% clears both latches.
        assert_eq!(
            tracker.evaluate(&state(30, ChargingState::Discharging)),
            None
        );
        assert_eq!(
            tracker.evaluate(&state(19, ChargingState::Discharging)),
            Some(BatteryAlert::Low(19))
        );
    }

    #[test]
    fn full_charge_triggers_once_until_discharging() {
        let mut tracker = NotificationTracker::new();

        assert_eq!(
            tracker.evaluate(&state(100, ChargingState::Full)),
            Some(BatteryAlert::Full)
        );
        assert_eq!(tracker.evaluate(&state(100, ChargingState::Full)), None);

        // Discharging resets full latch.
        assert_eq!(
            tracker.evaluate(&state(95, ChargingState::Discharging)),
            None
        );
        assert_eq!(
            tracker.evaluate(&state(100, ChargingState::Charging)),
            Some(BatteryAlert::Full)
        );
    }
}
