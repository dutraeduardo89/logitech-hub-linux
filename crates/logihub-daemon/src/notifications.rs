//! Native Linux desktop notifications over D-Bus (`org.freedesktop.Notifications`).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use logihub_core::error::LogiHubError;
use logihub_core::models::{BatteryState, ChargingState, NotificationSettings};
use zbus::Connection;
use zbus::zvariant::Value;

const NOTIFY_BUS: &str = "org.freedesktop.Notifications";
const NOTIFY_PATH: &str = "/org/freedesktop/Notifications";
const NOTIFY_IFACE: &str = "org.freedesktop.Notifications";
const HYSTERESIS_PCT: u8 = 5;
static DPI_NOTIFICATION_ID: AtomicU32 = AtomicU32::new(0);
static DPI_NOTIFICATION_TS_MS: AtomicU64 = AtomicU64::new(0);
static POLLING_RATE_NOTIFICATION_ID: AtomicU32 = AtomicU32::new(0);
static POLLING_RATE_NOTIFICATION_TS_MS: AtomicU64 = AtomicU64::new(0);

const REPLACE_WINDOW_MS: u64 = 1800;

fn fallback_notify_send(summary: &str, body: &str, icon: &str) {
    let _ = std::process::Command::new("notify-send")
        .args([
            "-a",
            "Logitech Hub Linux",
            "-u",
            "normal",
            "-t",
            "2200",
            "-i",
            icon,
            summary,
            body,
        ])
        .spawn();
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn active_replaces_id(id_slot: &AtomicU32, ts_slot: &AtomicU64) -> u32 {
    let last_ts = ts_slot.load(Ordering::Relaxed);
    if now_epoch_ms().saturating_sub(last_ts) < REPLACE_WINDOW_MS {
        id_slot.load(Ordering::Relaxed)
    } else {
        0
    }
}

/// Battery threshold or power-state alert to present to the desktop user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryAlert {
    /// Discharging battery crossed a configured percentage milestone (e.g. 90..=10, 5).
    Milestone(u8),
    /// Battery reached 100% / full charge.
    Full,
    /// USB-C charger was plugged in or unplugged.
    PowerStateChanged {
        /// `true` when charging started, `false` when unplugged.
        charging: bool,
        /// Battery percentage observed on transition, if known.
        percentage: Option<u8>,
        /// Estimated minutes to full (when charging) or remaining runtime (when unplugged).
        estimated_minutes: Option<u32>,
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
                    alerts.push(BatteryAlert::PowerStateChanged {
                        charging: true,
                        percentage: battery.percentage,
                        estimated_minutes: battery
                            .estimated_charge_minutes
                            .or(battery.estimated_minutes),
                    });
                }
                (ChargingState::Charging | ChargingState::Full, ChargingState::Discharging) => {
                    alerts.push(BatteryAlert::PowerStateChanged {
                        charging: false,
                        percentage: battery.percentage,
                        estimated_minutes: battery.estimated_minutes,
                    });
                }
                _ => {}
            }
        }
        self.last_charging = Some(battery.charging);

        let Some(pct) = battery.percentage else {
            if battery.charging == ChargingState::Charging {
                self.sent_full = false;
            }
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

fn format_eta_compact(minutes: u32) -> String {
    let h = minutes / 60;
    let m = minutes % 60;
    if h > 0 {
        format!("~{h}h {m}m")
    } else {
        format!("~{m}m")
    }
}

/// Maps a `BatteryAlert` into `(summary, body, urgency, icon_name)`.
pub fn notification_payload(alert: &BatteryAlert) -> (&'static str, String, u8, &'static str) {
    match alert {
        BatteryAlert::Milestone(pct) if *pct <= 5 => (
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
        BatteryAlert::PowerStateChanged {
            charging: true,
            percentage,
            estimated_minutes,
        } => {
            let body = match (percentage, estimated_minutes) {
                (Some(pct), Some(mins)) => format!(
                    "USB-C charger connected ({pct}% • {} to full).",
                    format_eta_compact(*mins)
                ),
                (Some(pct), None) => format!("USB-C charger connected ({pct}%)."),
                (None, _) => "USB-C charger connected.".to_string(),
            };
            ("Logitech G733 Charging", body, 0u8, "battery-good-charging")
        }
        BatteryAlert::PowerStateChanged {
            charging: false,
            percentage,
            estimated_minutes,
        } => {
            let body = match (percentage, estimated_minutes) {
                (Some(pct), Some(mins)) => format!(
                    "Running on wireless battery ({pct}% • {} left).",
                    format_eta_compact(*mins)
                ),
                (Some(pct), None) => format!("Running on wireless battery ({pct}%)."),
                (None, _) => "Running on wireless battery.".to_string(),
            };
            ("Logitech G733 Unplugged", body, 0u8, "audio-headset")
        }
    }
}

/// Sends a desktop notification for `alert` using `org.freedesktop.Notifications.Notify`.
pub async fn send_desktop_notification(alert: &BatteryAlert) -> Result<(), LogiHubError> {
    let conn = Connection::session()
        .await
        .map_err(|err| LogiHubError::Hardware(format!("session D-Bus unavailable: {err}")))?;

    let (summary, body, urgency, icon) = notification_payload(alert);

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
    .map_err(|err| LogiHubError::Hardware(format!("D-Bus Notify failed: {err}")))?;

    Ok(())
}

/// Sends a transient desktop notification announcing an active DPI change,
/// replacing the previous DPI toast so rapid button presses never stack.
pub async fn send_dpi_notification(
    dpi: u16,
    stage_info: Option<(usize, usize)>,
) -> Result<(), LogiHubError> {
    let summary = format!("G403 HERO · {dpi} DPI");
    let body = match stage_info {
        Some((idx, total)) if total > 0 => format!("Sensitivity stage {idx} of {total}"),
        _ => format!("Mouse sensitivity set to {dpi} DPI"),
    };

    let Ok(conn) = Connection::session().await else {
        fallback_notify_send(&summary, &body, "input-mouse");
        return Ok(());
    };

    let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
    hints.insert("urgency", Value::from(1u8));
    let actions: Vec<&str> = Vec::new();
    let replaces_id = active_replaces_id(&DPI_NOTIFICATION_ID, &DPI_NOTIFICATION_TS_MS);
    let timeout_ms: i32 = 2200;

    let reply = match conn
        .call_method(
            Some(NOTIFY_BUS),
            NOTIFY_PATH,
            Some(NOTIFY_IFACE),
            "Notify",
            &(
                "Logitech Hub Linux",
                replaces_id,
                "input-mouse",
                summary.as_str(),
                body.as_str(),
                actions,
                hints,
                timeout_ms,
            ),
        )
        .await
    {
        Ok(r) => r,
        Err(_) => {
            fallback_notify_send(&summary, &body, "input-mouse");
            return Ok(());
        }
    };

    if let Ok(id) = reply.body().deserialize::<u32>() {
        DPI_NOTIFICATION_ID.store(id, Ordering::Relaxed);
        DPI_NOTIFICATION_TS_MS.store(now_epoch_ms(), Ordering::Relaxed);
    }

    Ok(())
}

/// Sends a desktop notification announcing a G403 report rate change,
/// replacing the previous report-rate toast so rapid clicks never stack.
pub async fn send_polling_rate_notification(rate_hz: u16) -> Result<(), LogiHubError> {
    let summary = format!("G403 HERO · {rate_hz} Hz");
    let interval_ms = if rate_hz > 0 {
        format!("{:.0} ms", 1000.0 / f64::from(rate_hz))
    } else {
        String::new()
    };
    let body = if interval_ms.is_empty() {
        format!("Report rate set to {rate_hz} Hz")
    } else {
        format!("Report rate set to {rate_hz} Hz ({interval_ms})")
    };

    let Ok(conn) = Connection::session().await else {
        fallback_notify_send(&summary, &body, "input-mouse");
        return Ok(());
    };

    let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
    hints.insert("urgency", Value::from(1u8));
    let actions: Vec<&str> = Vec::new();
    let replaces_id = active_replaces_id(
        &POLLING_RATE_NOTIFICATION_ID,
        &POLLING_RATE_NOTIFICATION_TS_MS,
    );
    let timeout_ms: i32 = 2200;

    let reply = match conn
        .call_method(
            Some(NOTIFY_BUS),
            NOTIFY_PATH,
            Some(NOTIFY_IFACE),
            "Notify",
            &(
                "Logitech Hub Linux",
                replaces_id,
                "input-mouse",
                summary.as_str(),
                body.as_str(),
                actions,
                hints,
                timeout_ms,
            ),
        )
        .await
    {
        Ok(r) => r,
        Err(_) => {
            fallback_notify_send(&summary, &body, "input-mouse");
            return Ok(());
        }
    };

    if let Ok(id) = reply.body().deserialize::<u32>() {
        POLLING_RATE_NOTIFICATION_ID.store(id, Ordering::Relaxed);
        POLLING_RATE_NOTIFICATION_TS_MS.store(now_epoch_ms(), Ordering::Relaxed);
    }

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
            estimated_charge_minutes: None,
        }
    }

    #[test]
    fn default_thresholds_90_to_10_plus_5_critical() {
        let cfg = NotificationSettings::default();
        assert_eq!(cfg.thresholds, vec![90, 80, 70, 60, 50, 40, 30, 20, 10, 5]);
    }

    #[test]
    fn startup_and_reconnect_never_fire_stale_milestones() {
        let mut tracker = NotificationTracker::new();
        let cfg = NotificationSettings::default(); // [90, 80, ..., 10, 5]

        // Startup at 52% must emit ZERO alerts (pre-latches 90..=60%).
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

        // Wireless disconnect + reconnect at 48% must NOT fire 50% or higher milestones.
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
        let cfg = NotificationSettings::default(); // [90, 80, ..., 10, 5]

        // Seed above 90% first, then actively cross 90% -> 20% in 10% steps.
        assert!(
            tracker
                .evaluate(&state(92, ChargingState::Discharging), &cfg)
                .is_empty()
        );
        for milestone in [90u8, 80, 70, 60, 50, 40, 30, 20] {
            assert_eq!(
                tracker.evaluate(&state(milestone, ChargingState::Discharging), &cfg),
                vec![BatteryAlert::Milestone(milestone)]
            );
            assert!(
                tracker
                    .evaluate(&state(milestone - 1, ChargingState::Discharging), &cfg)
                    .is_empty()
            );
        }

        // Brief charge from 19% -> 24% (< 25% hysteresis) and unplug must NOT re-fire 20%.
        assert_eq!(
            tracker.evaluate(&state(24, ChargingState::Charging), &cfg),
            vec![BatteryAlert::PowerStateChanged {
                charging: true,
                percentage: Some(24),
                estimated_minutes: None,
            }]
        );
        assert_eq!(
            tracker.evaluate(&state(24, ChargingState::Discharging), &cfg),
            vec![BatteryAlert::PowerStateChanged {
                charging: false,
                percentage: Some(24),
                estimated_minutes: None,
            }]
        );
        assert!(
            tracker
                .evaluate(&state(20, ChargingState::Discharging), &cfg)
                .is_empty()
        );

        // Recharging to 25% (20 + 5 hysteresis) re-arms 20%.
        let _ = tracker.evaluate(&state(25, ChargingState::Charging), &cfg);
        let _ = tracker.evaluate(&state(25, ChargingState::Discharging), &cfg);
        assert_eq!(
            tracker.evaluate(&state(20, ChargingState::Discharging), &cfg),
            vec![BatteryAlert::Milestone(20)]
        );

        // Cross 10%, verify 14% does not re-arm 10%, then 15% re-arms 10%, and finally 5% critical.
        assert_eq!(
            tracker.evaluate(&state(10, ChargingState::Discharging), &cfg),
            vec![BatteryAlert::Milestone(10)]
        );
        let _ = tracker.evaluate(&state(14, ChargingState::Charging), &cfg);
        let _ = tracker.evaluate(&state(14, ChargingState::Discharging), &cfg);
        assert!(
            tracker
                .evaluate(&state(10, ChargingState::Discharging), &cfg)
                .is_empty()
        );
        let _ = tracker.evaluate(&state(15, ChargingState::Charging), &cfg);
        let _ = tracker.evaluate(&state(15, ChargingState::Discharging), &cfg);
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
    fn critical_5_pct_uses_urgency_2_and_10_pct_uses_urgency_1() {
        let (summary_5, _, urgency_5, icon_5) = notification_payload(&BatteryAlert::Milestone(5));
        let (summary_10, _, urgency_10, icon_10) =
            notification_payload(&BatteryAlert::Milestone(10));
        assert_eq!(urgency_5, 2);
        assert_eq!(icon_5, "battery-caution");
        assert!(summary_5.contains("Critical"));
        assert_eq!(urgency_10, 1);
        assert_eq!(icon_10, "battery-low");
        assert!(!summary_10.contains("Critical"));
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
            vec![BatteryAlert::PowerStateChanged {
                charging: true,
                percentage: Some(80),
                estimated_minutes: None,
            }]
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
            vec![BatteryAlert::PowerStateChanged {
                charging: false,
                percentage: Some(99),
                estimated_minutes: None,
            }]
        );
        // Re-plugging above 95% still suppresses duplicate Full; discharging <= 95% re-arms it.
        assert_eq!(
            tracker.evaluate(&state(94, ChargingState::Discharging), &cfg),
            vec![]
        );
        assert_eq!(
            tracker.evaluate(&state(94, ChargingState::Charging), &cfg),
            vec![BatteryAlert::PowerStateChanged {
                charging: true,
                percentage: Some(94),
                estimated_minutes: None,
            }]
        );
        assert_eq!(
            tracker.evaluate(&state(100, ChargingState::Full), &cfg),
            vec![BatteryAlert::Full]
        );
    }

    #[test]
    fn discharging_charging_full_discharging_lifecycle_includes_pct_eta_and_low_thresholds() {
        let mut tracker = NotificationTracker::new();
        let cfg = NotificationSettings {
            enabled: true,
            thresholds: vec![25, 10, 5],
            notify_full: true,
            notify_power_events: true,
        };

        // Seed discharging at 40%
        assert!(
            tracker
                .evaluate(&state(40, ChargingState::Discharging), &cfg)
                .is_empty()
        );

        // Plug in at 40% with 112m to full
        let plug_alerts = tracker.evaluate(
            &BatteryState {
                voltage_mv: Some(3880),
                percentage: Some(40),
                charging: ChargingState::Charging,
                estimated_minutes: Some(112),
                estimated_charge_minutes: Some(112),
            },
            &cfg,
        );
        assert_eq!(plug_alerts.len(), 1);
        let (sum_plug, body_plug, _, _) = notification_payload(&plug_alerts[0]);
        assert_eq!(sum_plug, "Logitech G733 Charging");
        assert!(body_plug.contains("40%") && body_plug.contains("~1h 52m to full"));

        // Reach 100% Full once (repeat 100% must not duplicate)
        assert_eq!(
            tracker.evaluate(&state(100, ChargingState::Full), &cfg),
            vec![BatteryAlert::Full]
        );
        assert!(
            tracker
                .evaluate(&state(100, ChargingState::Full), &cfg)
                .is_empty()
        );

        // Unplug at 100% with 1200m runtime left
        let unplug_alerts = tracker.evaluate(
            &BatteryState {
                voltage_mv: Some(4180),
                percentage: Some(100),
                charging: ChargingState::Discharging,
                estimated_minutes: Some(1200),
                estimated_charge_minutes: None,
            },
            &cfg,
        );
        assert_eq!(unplug_alerts.len(), 1);
        let (sum_unplug, body_unplug, _, _) = notification_payload(&unplug_alerts[0]);
        assert_eq!(sum_unplug, "Logitech G733 Unplugged");
        assert!(body_unplug.contains("100%") && body_unplug.contains("~20h 0m left"));

        // Cross 25%, 10%, 5% thresholds without duplicates
        assert_eq!(
            tracker.evaluate(&state(25, ChargingState::Discharging), &cfg),
            vec![BatteryAlert::Milestone(25)]
        );
        assert!(
            tracker
                .evaluate(&state(25, ChargingState::Discharging), &cfg)
                .is_empty()
        );
        assert_eq!(
            tracker.evaluate(&state(10, ChargingState::Discharging), &cfg),
            vec![BatteryAlert::Milestone(10)]
        );
        assert_eq!(
            tracker.evaluate(&state(5, ChargingState::Discharging), &cfg),
            vec![BatteryAlert::Milestone(5)]
        );
    }
}
