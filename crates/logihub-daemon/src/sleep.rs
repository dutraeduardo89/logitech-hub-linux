//! `systemd-logind` `PrepareForSleep` D-Bus monitor and sleep/resume state machine.

use std::future::Future;
use std::time::Duration;

use futures_util::StreamExt;
use tokio::sync::{mpsc, watch};
use tokio::time::sleep;
use tracing::{debug, info, warn};
use zbus::{Connection, MatchRule, MessageStream};

/// Post-resume stabilization wait before re-probing USB/HID++ and D-Bus devices.
pub const RESUME_STABILIZATION_DELAY: Duration = Duration::from_millis(750);

/// State transition produced by `PrepareForSleep(bool)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepTransition {
    /// System is entering suspend; pause polling and close persistent HID handles.
    EnteringSleep,
    /// System has resumed from suspend; stabilize, re-probe devices, and resync state.
    Resuming,
    /// Redundant signal that does not change sleep state.
    NoOp,
}

/// Sleep lifecycle signal emitted by `systemd-logind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepEvent {
    /// `org.freedesktop.login1.Manager.PrepareForSleep(start)`.
    PrepareForSleep(bool),
}

/// Pure deterministic state machine tracking suspend/resume transitions.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SleepStateMachine {
    sleeping: bool,
}

impl SleepStateMachine {
    /// Creates an awake (`sleeping = false`) state machine.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `true` while the system is between `PrepareForSleep(true)` and `(false)`.
    #[allow(dead_code)]
    pub fn is_sleeping(&self) -> bool {
        self.sleeping
    }

    /// Advances the state machine on a `PrepareForSleep(start)` signal.
    pub fn on_prepare_for_sleep(&mut self, start: bool) -> SleepTransition {
        match (start, self.sleeping) {
            (true, false) => {
                self.sleeping = true;
                SleepTransition::EnteringSleep
            }
            (true, true) => SleepTransition::NoOp,
            (false, true) => {
                self.sleeping = false;
                SleepTransition::Resuming
            }
            (false, false) => SleepTransition::NoOp,
        }
    }
}

/// Side-effect hooks executed by `run_sleep_coordinator` on sleep/resume transitions.
pub trait SleepLifecycleActions: Send + Sync {
    /// Pauses hardware polling and closes open `/dev/hidraw` handles cleanly.
    fn enter_sleep(&self) -> impl Future<Output = ()> + Send;
    /// Re-initializes hardware handles, reapplies profile state, and publishes status.
    fn resume_from_sleep(&self) -> impl Future<Output = ()> + Send;
}

/// Subscribes to `org.freedesktop.login1.Manager.PrepareForSleep` on the system bus.
///
/// Degrades gracefully with a `warn!` if the system bus or `logind` is unavailable (e.g. CI).
pub async fn run_sleep_monitor(tx: mpsc::Sender<SleepEvent>, mut shutdown: watch::Receiver<bool>) {
    let conn = match Connection::system().await {
        Ok(c) => c,
        Err(err) => {
            warn!(error = %err, "system D-Bus unavailable; logind PrepareForSleep monitor disabled");
            return;
        }
    };

    let rule = match MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.freedesktop.login1.Manager")
        .and_then(|b| b.member("PrepareForSleep"))
        .and_then(|b| b.path("/org/freedesktop/login1"))
    {
        Ok(r) => r.build(),
        Err(err) => {
            warn!(error = %err, "failed to build logind PrepareForSleep match rule");
            return;
        }
    };

    let mut stream = match MessageStream::for_match_rule(rule, &conn, Some(8)).await {
        Ok(s) => s,
        Err(err) => {
            warn!(error = %err, "failed to subscribe to logind PrepareForSleep; monitor disabled");
            return;
        }
    };

    info!("listening for systemd-logind PrepareForSleep signals");

    loop {
        tokio::select! {
            biased;
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
            msg = stream.next() => {
                let Some(msg) = msg else {
                    debug!("logind PrepareForSleep D-Bus stream ended");
                    break;
                };
                let Ok(msg) = msg else {
                    debug!("logind D-Bus stream error");
                    continue;
                };
                let Ok(start) = msg.body().deserialize::<bool>() else {
                    debug!("failed to deserialize PrepareForSleep payload");
                    continue;
                };
                debug!(start, "received logind PrepareForSleep signal");
                if tx.send(SleepEvent::PrepareForSleep(start)).await.is_err() {
                    break;
                }
            }
        }
    }
}

/// Coordinates suspend/resume transitions using `SleepStateMachine` and `stabilization_delay`.
pub async fn run_sleep_coordinator<A: SleepLifecycleActions>(
    mut rx: mpsc::Receiver<SleepEvent>,
    actions: A,
    stabilization_delay: Duration,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut sm = SleepStateMachine::new();

    loop {
        tokio::select! {
            biased;
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
            event = rx.recv() => {
                let Some(SleepEvent::PrepareForSleep(start)) = event else {
                    break;
                };
                match sm.on_prepare_for_sleep(start) {
                    SleepTransition::EnteringSleep => {
                        info!("system entering sleep; pausing hardware polling");
                        actions.enter_sleep().await;
                    }
                    SleepTransition::Resuming => {
                        info!(delay_ms = stabilization_delay.as_millis(), "system resumed; stabilizing before hardware resync");
                        let mut aborted_to_sleep = false;
                        let wait = sleep(stabilization_delay);
                        tokio::pin!(wait);
                        loop {
                            tokio::select! {
                                biased;
                                changed = shutdown.changed() => {
                                    if changed.is_err() || *shutdown.borrow() {
                                        return;
                                    }
                                }
                                _ = &mut wait => {
                                    break;
                                }
                                next_ev = rx.recv() => {
                                    match next_ev {
                                        Some(SleepEvent::PrepareForSleep(next_start)) => {
                                            if sm.on_prepare_for_sleep(next_start) == SleepTransition::EnteringSleep {
                                                info!("system re-entered sleep during resume stabilization");
                                                actions.enter_sleep().await;
                                                aborted_to_sleep = true;
                                                break;
                                            }
                                        }
                                        None => return,
                                    }
                                }
                            }
                        }
                        if !aborted_to_sleep && !*shutdown.borrow() {
                            actions.resume_from_sleep().await;
                        }
                    }
                    SleepTransition::NoOp => {
                        debug!(start, "ignoring duplicate PrepareForSleep signal");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::time::timeout;

    #[test]
    fn sleep_state_machine_transitions() {
        let mut sm = SleepStateMachine::new();
        assert!(!sm.is_sleeping());

        assert_eq!(
            sm.on_prepare_for_sleep(true),
            SleepTransition::EnteringSleep
        );
        assert!(sm.is_sleeping());

        assert_eq!(sm.on_prepare_for_sleep(true), SleepTransition::NoOp);
        assert!(sm.is_sleeping());

        assert_eq!(sm.on_prepare_for_sleep(false), SleepTransition::Resuming);
        assert!(!sm.is_sleeping());

        assert_eq!(sm.on_prepare_for_sleep(false), SleepTransition::NoOp);
        assert!(!sm.is_sleeping());
    }

    #[derive(Clone)]
    struct MockSleepActions {
        log: Arc<Mutex<Vec<&'static str>>>,
    }

    impl SleepLifecycleActions for MockSleepActions {
        fn enter_sleep(&self) -> impl Future<Output = ()> + Send {
            let log = Arc::clone(&self.log);
            async move {
                log.lock().unwrap().push("enter_sleep");
            }
        }

        fn resume_from_sleep(&self) -> impl Future<Output = ()> + Send {
            let log = Arc::clone(&self.log);
            async move {
                log.lock().unwrap().push("resume_from_sleep");
            }
        }
    }

    #[tokio::test]
    async fn coordinator_pauses_on_sleep_and_resyncs_after_stabilization() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let actions = MockSleepActions {
            log: Arc::clone(&log),
        };
        let (tx, rx) = mpsc::channel(8);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let delay = Duration::from_millis(40);

        let coord = tokio::spawn(run_sleep_coordinator(rx, actions, delay, shutdown_rx));

        tx.send(SleepEvent::PrepareForSleep(true)).await.unwrap();
        tx.send(SleepEvent::PrepareForSleep(true)).await.unwrap();
        sleep(Duration::from_millis(15)).await;
        assert_eq!(log.lock().unwrap().as_slice(), ["enter_sleep"]);

        tx.send(SleepEvent::PrepareForSleep(false)).await.unwrap();
        sleep(Duration::from_millis(10)).await;
        assert_eq!(
            log.lock().unwrap().as_slice(),
            ["enter_sleep"],
            "must wait stabilization delay before resume_from_sleep"
        );

        sleep(Duration::from_millis(60)).await;
        assert_eq!(
            log.lock().unwrap().as_slice(),
            ["enter_sleep", "resume_from_sleep"]
        );

        shutdown_tx.send(true).unwrap();
        timeout(Duration::from_secs(1), coord)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn coordinator_cancels_resume_on_shutdown() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let actions = MockSleepActions {
            log: Arc::clone(&log),
        };
        let (tx, rx) = mpsc::channel(8);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let delay = Duration::from_millis(80);

        let coord = tokio::spawn(run_sleep_coordinator(rx, actions, delay, shutdown_rx));

        tx.send(SleepEvent::PrepareForSleep(true)).await.unwrap();
        sleep(Duration::from_millis(15)).await;
        tx.send(SleepEvent::PrepareForSleep(false)).await.unwrap();
        sleep(Duration::from_millis(15)).await;

        shutdown_tx.send(true).unwrap();
        timeout(Duration::from_secs(1), coord)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(log.lock().unwrap().as_slice(), ["enter_sleep"]);
    }
}
