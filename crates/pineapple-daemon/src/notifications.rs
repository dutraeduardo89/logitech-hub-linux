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

/// Hysteresis state machine preventing false startup/reconnect alerts and repeated notifications.
#[derive(Debug, Default)]
pub struct NotificationTracker {
    triggered_milestones: HashSet<u8>,
    sent_full: bool,
    last_pct: Option<u8>,
    last_charging: Option<ChargingState>,
}

impl NotificationTracker {
    /// Creates a new tracker with all alert latches cleared.
    pub fn new() -> Self {
        Self::default()
    }

    /// Clears the active session percentage anchor on full disconnect while preserving
    /// milestone/full latches so waking or reconnecting never re-fires prior thresholds.
    pub fn on_disconnect(&mut self) {
        self.last_pct = None;
    }

    /// Evaluates `battery` against `settings` and returns any alerts to display.
    pub fn evaluate(
        &mut self,
        battery: &BatteryState,
        settings: &NotificationSettings,
    ) -> Vec<BatteryAlert> {
        if !settings.enabled || battery.charging == ChargingState::Unknown {
            return Vec::new();
        }

        let mut alerts = Vec::new();
        let prev_charging = self.last_charging;

        // Detect real charger plug / unplug transitions (never fire on initial seed).
        if let Some(prev) = prev_charging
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
        self.last_charging = Some(battery.charging);

        let Some(pct) = battery.percentage else {
            return alerts;
        };

        // Initial percentage seed on daemon startup or reconnect: pre-latch all thresholds
        // already at or above `pct` so we NEVER fire stale milestone notifications on startup.
        let Some(prev_pct) = self.last_pct else {
            self.last_pct = Some(pct);
            for &m in &settings.thresholds {
                if pct <= m {
                    self.triggered_milestones.insert(m);
                }
            }
            if battery.charging == ChargingState::Full
                || (battery.charging == ChargingState::Charging && pct >= 100)
            {
                if prev_charging.is_none() {
                    // Already full at daemon startup: latch silently.
                    self.sent_full = true;
                } else if settings.notify_full && !self.sent_full {
                    self.sent_full = true;
                    alerts.push(BatteryAlert::Full);
                }
            }
            return alerts;
        };

        // Release a latched milestone ONLY when battery has genuinely recovered above
        // `threshold + HYSTERESIS_PCT` (e.g. >= 55% to re-arm 50%), or reached 100% Full.
        if battery.charging == ChargingState::Full || pct >= 100 {
            self.triggered_milestones.clear();
        } else {
            self.triggered_milestones
                .retain(|&m| pct < m.saturating_add(HYSTERESIS_PCT));
        }

        match battery.charging {
            ChargingState::Full => {
                if settings.notify_full && !self.sent_full {
                    self.sent_full = true;
                    alerts.push(BatteryAlert::Full);
                }
            }
            ChargingState::Charging => {
                if settings.notify_full && pct >= 100 && !self.sent_full {
                    self.sent_full = true;
                    alerts.push(BatteryAlert::Full);
                }
            }
            ChargingState::Discharging => {
                if pct <= 95 {
                    self.sent_full = false;
                }

                // Only fire when the smoothed percentage actively crosses `m` downward
                // (`prev_pct > m && pct <= m`) and `m` has not fired in this discharge cycle.
                let mut crossed: Vec<u8> = settings
                    .thresholds
                    .iter()
                    .copied()
                    .filter(|&m| {
                        prev_pct > m && pct <= m && !self.triggered_milestones.contains(&m)
                    })
                    .collect();
                crossed.sort_unstable();

                // Latch every threshold at or above current percentage so out-of-order alerts
                // cannot occur.
                for &m in &settings.thresholds {
                    if pct <= m {
                        self.triggered_milestones.insert(m);
                    }
                }

                if let Some(&lowest) = crossed.first() {
                    alerts.push(BatteryAlert::Milestone(lowest));
                }
            }
            ChargingState::Unknown => {}
        }

        self.last_pct = Some(pct);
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
    fn startup_and_reconnect_never_fire_stale_milestones() {
        let mut tracker = NotificationTracker::new();
        let cfg = NotificationSettings::default(); // [75, 50, 25, 10, 5]

        // Startup at 52% must emit ZERO alerts (pre-latches 75%).
        assert!(
            tracker
                .evaluate(&state(52, ChargingState::Discharging), &cfg)
                .is_empty()
        );
        // Active downward crossing 51% -> 50% fires Milestone(50) exactly once.
        assert!(
            tracker
                .evaluate(&state(51, ChargingState::Discharging), &cfg)
                .is_empty()
        );
        assert_eq!(
            tracker.evaluate(&state(50, ChargingState::Discharging), &cfg),
            vec![BatteryAlert::Milestone(50)]
        );
        assert!(
            tracker
                .evaluate(&state(49, ChargingState::Discharging), &cfg)
                .is_empty()
        );

        // Wireless disconnect + reconnect at 48% must NOT fire 50% or 75%.
        tracker.on_disconnect();
        assert!(
            tracker
                .evaluate(&state(48, ChargingState::Discharging), &cfg)
                .is_empty()
        );
    }

    #[test]
    fn milestone_alerts_suppress_repeats_and_respect_hysteresis() {
        let mut tracker = NotificationTracker::new();
        let cfg = NotificationSettings::default(); // [75, 50, 25, 10, 5]

        // Seed above 75% first, then actively cross downward.
        assert!(
            tracker
                .evaluate(&state(76, ChargingState::Discharging), &cfg)
                .is_empty()
        );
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
        // Brief charge from 50% -> 52% (< 55% hysteresis) and unplug must NOT re-fire 50%.
        assert_eq!(
            tracker.evaluate(&state(52, ChargingState::Charging), &cfg),
            vec![BatteryAlert::PowerStateChanged { charging: true }]
        );
        assert_eq!(
            tracker.evaluate(&state(52, ChargingState::Discharging), &cfg),
            vec![BatteryAlert::PowerStateChanged { charging: false }]
        );
        assert!(
            tracker
                .evaluate(&state(50, ChargingState::Discharging), &cfg)
                .is_empty()
        );

        // Recharging to 55% (50 + 5 hysteresis) re-arms 50%.
        let _ = tracker.evaluate(&state(55, ChargingState::Charging), &cfg);
        let _ = tracker.evaluate(&state(55, ChargingState::Discharging), &cfg);
        assert_eq!(
            tracker.evaluate(&state(50, ChargingState::Discharging), &cfg),
            vec![BatteryAlert::Milestone(50)]
        );

        // Jumping down to 10% emits only the lowest crossed milestone (10), then 5%.
        assert_eq!(
            tracker.evaluate(&state(10, ChargingState::Discharging), &cfg),
            vec![BatteryAlert::Milestone(10)]
        );
        assert_eq!(
            tracker.evaluate(&state(5, ChargingState::Discharging), &cfg),
            vec![BatteryAlert::Milestone(5)]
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
        // Top-off bounce 99% -> 100% while still plugged in must not re-fire Full.
        assert!(
            tracker
                .evaluate(&state(99, ChargingState::Charging), &cfg)
                .is_empty()
        );
        assert!(
            tracker
                .evaluate(&state(100, ChargingState::Full), &cfg)
                .is_empty()
        );
        assert_eq!(
            tracker.evaluate(&state(99, ChargingState::Discharging), &cfg),
            vec![BatteryAlert::PowerStateChanged { charging: false }]
        );
        // Re-plugging above 95% still suppresses duplicate Full; discharging <= 95% re-arms it.
        assert_eq!(
            tracker.evaluate(&state(94, ChargingState::Discharging), &cfg),
            vec![]
        );
        assert_eq!(
            tracker.evaluate(&state(94, ChargingState::Charging), &cfg),
            vec![BatteryAlert::PowerStateChanged { charging: true }]
        );
        assert_eq!(
            tracker.evaluate(&state(100, ChargingState::Full), &cfg),
            vec![BatteryAlert::Full]
        );
    }
}
