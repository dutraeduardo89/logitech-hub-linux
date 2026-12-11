//! Persistent `/dev/hidraw` (`hidapi`) hardware actor running on a dedicated OS thread.
//!
//! Serializes all synchronous HID++ 2.0 I/O off Tokio's `current_thread` runtime and keeps
//! device handles open across polls/commands until disconnected, invalidated, or suspended.

use std::sync::mpsc as std_mpsc;
use std::thread;
use std::time::Duration;

use logihub_core::error::LogiHubError;
use logihub_core::models::{BatteryState, RgbConfig};
use tokio::sync::{mpsc, oneshot};
use tracing::{debug, info};

use crate::g733::{G733AsyncEvent, G733Backend, G733RawBattery, HidapiG733Backend};
use crate::hidpp20::HidapiRawTransport;

/// Target descriptor for generic HID++ 2.0 devices (G403 HERO, future mice/keyboards).
///
/// Keyed by `(vendor_id, product_id, usage_page, device_index)` inside `HidapiRawTransport` so
/// each physical interface owns a single persistent `/dev/hidraw` handle on the actor thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HidppTarget {
    /// USB vendor ID (e.g. `0x046d` for Logitech).
    pub vendor_id: u16,
    /// USB product ID.
    pub product_id: u16,
    /// Preferred HID usage page when multiple interfaces exist.
    pub usage_page: Option<u16>,
    /// HID++ device index (`0xff` for direct/receiver, `0x01..=0x06` for paired devices).
    pub device_index: u8,
}

/// Combined telemetry snapshot read from a persistent G733 handle in one actor turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct G733PollSnapshot {
    /// Raw battery voltage/percentage and charging status.
    pub battery: G733RawBattery,
    /// Current sidetone level (`0..=100`) if readable.
    pub sidetone: Option<u8>,
    /// Current auto-power-off timeout in minutes if readable.
    pub inactive_timeout_min: Option<u8>,
}

/// Persistent G733 HID++ transport managed exclusively by the actor thread.
pub trait G733ActorTransport: G733Backend + Send + 'static {
    /// Reads the current sidetone level (`0..=100`).
    fn get_sidetone(&mut self) -> Result<u8, LogiHubError>;
    /// Sets the sidetone level (`0..=100`).
    fn set_sidetone(&mut self, level: u8) -> Result<(), LogiHubError>;
    /// Reads the inactivity auto-power-off timeout in minutes.
    fn get_inactive_timeout(&mut self) -> Result<u8, LogiHubError>;
    /// Sets the inactivity auto-power-off timeout in minutes (`0` disables).
    fn set_inactive_timeout(&mut self, minutes: u8) -> Result<(), LogiHubError>;
    /// Applies LIGHTSYNC RGB lighting across G733 zones.
    fn set_rgb(
        &mut self,
        config: &RgbConfig,
        battery: Option<&BatteryState>,
    ) -> Result<(), LogiHubError>;
    /// Probes wired USB-C (`046d:0ab6`) battery telemetry.
    fn poll_wired_battery(&mut self) -> Option<G733RawBattery>;
    /// Drains any pending spontaneous asynchronous HID++ reports without blocking.
    fn drain_async_events(&mut self) -> Vec<G733AsyncEvent> {
        Vec::new()
    }
    /// Drops any open `/dev/hidraw` handle and clears cached HID++ feature indices.
    fn invalidate(&mut self);
    /// Returns `true` when a persistent device handle is currently open.
    #[allow(dead_code)]
    fn is_connected(&self) -> bool;
}

/// Spontaneous asynchronous HID++ 2.0 event emitted by a Logitech mouse (e.g. G403 HERO).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum G403AsyncEvent {
    /// Physical DPI button switched the onboard DPI stage index (`0..=4`).
    DpiStageChanged(u8),
}

/// Generic HID++ 2.0 frame transport owned exclusively by the dedicated actor OS thread.
///
/// Implementations keep `/dev/hidraw` file descriptors open across requests and drop/reopen them
/// on `Hardware`/`DeviceNotFound` errors, `udev` topology changes, or `PrepareForSleep` events.
pub trait HidppRawTransport: Send + 'static {
    /// Exchanges a single HID++ 2.0 request/response frame with `target`.
    fn exchange(
        &mut self,
        target: HidppTarget,
        feature_idx: u8,
        fn_sw: u8,
        params: &[u8],
    ) -> Result<[u8; 20], LogiHubError>;
    /// Drains pending spontaneous mouse HID++ events without blocking.
    fn drain_async_events(&mut self) -> Vec<G403AsyncEvent> {
        Vec::new()
    }
    /// Invalidates cached handle(s) for `target` (or all targets when `None`).
    fn invalidate(&mut self, target: Option<HidppTarget>);
}

/// Placeholder raw HID++ transport kept for unit tests and diagnostics.
#[derive(Debug, Default, Clone, Copy)]
#[allow(dead_code)]
pub struct UnimplementedHidppTransport;

impl HidppRawTransport for UnimplementedHidppTransport {
    fn exchange(
        &mut self,
        _target: HidppTarget,
        _feature_idx: u8,
        _fn_sw: u8,
        _params: &[u8],
    ) -> Result<[u8; 20], LogiHubError> {
        Err(LogiHubError::Unsupported(
            "HID++ raw mouse transport not yet enabled".into(),
        ))
    }

    fn invalidate(&mut self, _target: Option<HidppTarget>) {}
}

enum ActorCmd {
    PollG733(oneshot::Sender<Result<G733PollSnapshot, LogiHubError>>),
    PollG733Battery(oneshot::Sender<Result<G733RawBattery, LogiHubError>>),
    PollG733Wired(oneshot::Sender<Option<G733RawBattery>>),
    SetG733Sidetone(u8, oneshot::Sender<Result<(), LogiHubError>>),
    SetG733InactiveTimeout(u8, oneshot::Sender<Result<(), LogiHubError>>),
    SetG733Rgb(
        RgbConfig,
        Option<BatteryState>,
        oneshot::Sender<Result<(), LogiHubError>>,
    ),
    ApplyG733Profile(
        u8,
        u8,
        RgbConfig,
        Option<BatteryState>,
        oneshot::Sender<Vec<String>>,
    ),
    ExchangeHidpp(
        HidppTarget,
        u8,
        u8,
        Vec<u8>,
        oneshot::Sender<Result<[u8; 20], LogiHubError>>,
    ),
    InvalidateAll(oneshot::Sender<()>),
    SetSuspended(bool, oneshot::Sender<()>),
    Shutdown(oneshot::Sender<()>),
}

/// Clonable async handle to the dedicated persistent `/dev/hidraw` actor thread.
#[derive(Clone)]
pub struct HidActorHandle {
    tx: std_mpsc::Sender<ActorCmd>,
}

impl std::fmt::Debug for HidActorHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HidActorHandle").finish_non_exhaustive()
    }
}

impl HidActorHandle {
    /// Spawns the persistent `/dev/hidraw` actor backed by `hidapi`.
    #[allow(dead_code)]
    pub fn spawn() -> Self {
        Self::spawn_with_events().0
    }

    /// Spawns the persistent `/dev/hidraw` actor and returns a receiver for spontaneous G733 HID++ events.
    #[allow(dead_code)]
    pub fn spawn_with_events() -> (Self, mpsc::Receiver<G733AsyncEvent>) {
        let (handle, g733_rx, _) = Self::spawn_with_all_events();
        (handle, g733_rx)
    }

    /// Spawns the persistent `/dev/hidraw` actor with spontaneous event receivers for both G733 and G403.
    pub fn spawn_with_all_events() -> (
        Self,
        mpsc::Receiver<G733AsyncEvent>,
        mpsc::Receiver<G403AsyncEvent>,
    ) {
        Self::spawn_with_transport_and_all_events(
            HidapiG733Backend::new(),
            HidapiRawTransport::new(),
        )
    }

    /// Spawns the actor with injectable transports for deterministic unit testing.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn spawn_with_transport<T: G733ActorTransport, R: HidppRawTransport>(
        g733: T,
        raw: R,
    ) -> Self {
        Self::spawn_with_transport_and_all_events(g733, raw).0
    }

    /// Spawns the actor with injectable transports and a spontaneous G733 event receiver.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn spawn_with_transport_and_events<T: G733ActorTransport, R: HidppRawTransport>(
        g733: T,
        raw: R,
    ) -> (Self, mpsc::Receiver<G733AsyncEvent>) {
        let (handle, g733_rx, _) = Self::spawn_with_transport_and_all_events(g733, raw);
        (handle, g733_rx)
    }

    /// Spawns the actor with injectable transports and spontaneous G733 + G403 event receivers.
    pub fn spawn_with_transport_and_all_events<T: G733ActorTransport, R: HidppRawTransport>(
        g733: T,
        raw: R,
    ) -> (
        Self,
        mpsc::Receiver<G733AsyncEvent>,
        mpsc::Receiver<G403AsyncEvent>,
    ) {
        let (tx, rx) = std_mpsc::channel();
        let (g733_tx, g733_rx) = mpsc::channel(32);
        let (g403_tx, g403_rx) = mpsc::channel(32);

        thread::Builder::new()
            .name("logihub-hid-actor".into())
            .spawn(move || actor_thread(g733, raw, rx, g733_tx, g403_tx))
            .expect("failed to spawn hid actor thread");

        (Self { tx }, g733_rx, g403_rx)
    }

    /// Polls G733 battery, sidetone, and inactivity timeout on the persistent handle.
    pub async fn poll_g733(&self) -> Result<G733PollSnapshot, LogiHubError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(ActorCmd::PollG733(tx))
            .map_err(|_| LogiHubError::Ipc("HID actor channel closed".into()))?;
        rx.await
            .map_err(|_| LogiHubError::Ipc("HID actor reply dropped".into()))?
    }

    /// Polls only G733 battery telemetry on the persistent handle.
    pub async fn poll_g733_battery(&self) -> Result<G733RawBattery, LogiHubError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(ActorCmd::PollG733Battery(tx))
            .map_err(|_| LogiHubError::Ipc("HID actor channel closed".into()))?;
        rx.await
            .map_err(|_| LogiHubError::Ipc("HID actor reply dropped".into()))?
    }

    /// Probes wired G733 (`046d:0ab6`) battery telemetry via the actor thread.
    pub async fn poll_g733_wired(&self) -> Option<G733RawBattery> {
        let (tx, rx) = oneshot::channel();
        if self.tx.send(ActorCmd::PollG733Wired(tx)).is_err() {
            return None;
        }
        rx.await.ok().flatten()
    }

    /// Sets G733 sidetone level (`0..=100`) on the persistent handle.
    pub async fn set_g733_sidetone(&self, level: u8) -> Result<(), LogiHubError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(ActorCmd::SetG733Sidetone(level, tx))
            .map_err(|_| LogiHubError::Ipc("HID actor channel closed".into()))?;
        rx.await
            .map_err(|_| LogiHubError::Ipc("HID actor reply dropped".into()))?
    }

    /// Sets G733 inactivity auto-power-off timeout in minutes on the persistent handle.
    pub async fn set_g733_inactive_timeout(&self, minutes: u8) -> Result<(), LogiHubError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(ActorCmd::SetG733InactiveTimeout(minutes, tx))
            .map_err(|_| LogiHubError::Ipc("HID actor channel closed".into()))?;
        rx.await
            .map_err(|_| LogiHubError::Ipc("HID actor reply dropped".into()))?
    }

    /// Applies G733 LIGHTSYNC RGB settings on the persistent handle.
    pub async fn set_g733_rgb(
        &self,
        config: RgbConfig,
        battery: Option<BatteryState>,
    ) -> Result<(), LogiHubError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(ActorCmd::SetG733Rgb(config, battery, tx))
            .map_err(|_| LogiHubError::Ipc("HID actor channel closed".into()))?;
        rx.await
            .map_err(|_| LogiHubError::Ipc("HID actor reply dropped".into()))?
    }

    /// Applies sidetone, inactivity timeout, and RGB settings in a single serialized actor turn.
    pub async fn apply_g733_profile(
        &self,
        sidetone: u8,
        inactive_timeout_min: u8,
        rgb: RgbConfig,
        battery: Option<BatteryState>,
    ) -> Vec<String> {
        let (tx, rx) = oneshot::channel();
        if self
            .tx
            .send(ActorCmd::ApplyG733Profile(
                sidetone,
                inactive_timeout_min,
                rgb,
                battery,
                tx,
            ))
            .is_err()
        {
            return vec!["HID actor channel closed".into()];
        }
        rx.await
            .unwrap_or_else(|_| vec!["HID actor reply dropped".into()])
    }

    /// Sends a raw HID++ 2.0 frame for a generic device target.
    pub async fn exchange_hidpp(
        &self,
        target: HidppTarget,
        feature_idx: u8,
        fn_sw: u8,
        params: &[u8],
    ) -> Result<[u8; 20], LogiHubError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(ActorCmd::ExchangeHidpp(
                target,
                feature_idx,
                fn_sw,
                params.to_vec(),
                tx,
            ))
            .map_err(|_| LogiHubError::Ipc("HID actor channel closed".into()))?;
        rx.await
            .map_err(|_| LogiHubError::Ipc("HID actor reply dropped".into()))?
    }

    /// Invalidates all open `/dev/hidraw` handles (called on `udev` topology changes).
    pub async fn invalidate_all(&self) {
        let (tx, rx) = oneshot::channel();
        if self.tx.send(ActorCmd::InvalidateAll(tx)).is_ok() {
            let _ = rx.await;
        }
    }

    /// Marks the system as suspending (`true`) or resumed (`false`), closing handles on sleep.
    pub async fn set_suspended(&self, suspended: bool) {
        let (tx, rx) = oneshot::channel();
        if self.tx.send(ActorCmd::SetSuspended(suspended, tx)).is_ok() {
            let _ = rx.await;
        }
    }

    /// Invalidates open handles and terminates the actor thread cleanly.
    pub async fn shutdown(&self) {
        let (tx, rx) = oneshot::channel();
        if self.tx.send(ActorCmd::Shutdown(tx)).is_ok() {
            let _ = rx.await;
        }
    }
}

const ASYNC_DRAIN_INTERVAL: Duration = Duration::from_millis(80);

/// Dedicated OS-thread event loop that serializes all synchronous `/dev/hidraw` I/O.
///
/// Invariant: no Tokio `current_thread` task ever performs blocking `hidapi` read/write calls;
/// on `suspended = true` (from `systemd-logind` `PrepareForSleep`), open handles are immediately
/// dropped and subsequent commands fail fast until resume.
fn actor_thread<T: G733ActorTransport, R: HidppRawTransport>(
    mut g733: T,
    mut raw: R,
    rx: std_mpsc::Receiver<ActorCmd>,
    event_tx: mpsc::Sender<G733AsyncEvent>,
    g403_event_tx: mpsc::Sender<G403AsyncEvent>,
) {
    let mut suspended = false;

    loop {
        match rx.recv_timeout(ASYNC_DRAIN_INTERVAL) {
            Ok(cmd) => {
                let mut should_break = false;
                match cmd {
                    ActorCmd::PollG733(reply) => {
                        let result = if suspended {
                            Err(LogiHubError::Hardware("system is suspending".into()))
                        } else {
                            handle_poll_g733(&mut g733)
                        };
                        let _ = reply.send(result);
                    }
                    ActorCmd::PollG733Battery(reply) => {
                        let result = if suspended {
                            Err(LogiHubError::Hardware("system is suspending".into()))
                        } else {
                            run_g733_op(&mut g733, |d| d.poll_battery())
                        };
                        let _ = reply.send(result);
                    }
                    ActorCmd::PollG733Wired(reply) => {
                        let result = if suspended {
                            None
                        } else {
                            g733.poll_wired_battery()
                        };
                        let _ = reply.send(result);
                    }
                    ActorCmd::SetG733Sidetone(level, reply) => {
                        let result = if suspended {
                            Err(LogiHubError::Hardware("system is suspending".into()))
                        } else {
                            run_g733_op(&mut g733, |d| d.set_sidetone(level))
                        };
                        let _ = reply.send(result);
                    }
                    ActorCmd::SetG733InactiveTimeout(minutes, reply) => {
                        let result = if suspended {
                            Err(LogiHubError::Hardware("system is suspending".into()))
                        } else {
                            run_g733_op(&mut g733, |d| d.set_inactive_timeout(minutes))
                        };
                        let _ = reply.send(result);
                    }
                    ActorCmd::SetG733Rgb(config, battery, reply) => {
                        let result = if suspended {
                            Err(LogiHubError::Hardware("system is suspending".into()))
                        } else {
                            run_g733_op(&mut g733, |d| d.set_rgb(&config, battery.as_ref()))
                        };
                        let _ = reply.send(result);
                    }
                    ActorCmd::ApplyG733Profile(sidetone, timeout, rgb, battery, reply) => {
                        let mut warnings = Vec::new();
                        if suspended {
                            warnings.push("system is suspending".into());
                        } else {
                            if let Err(err) = run_g733_op(&mut g733, |d| d.set_sidetone(sidetone)) {
                                warnings.push(format!("G733 sidetone: {err}"));
                            }
                            if let Err(err) =
                                run_g733_op(&mut g733, |d| d.set_inactive_timeout(timeout))
                            {
                                warnings.push(format!("G733 inactive_timeout: {err}"));
                            }
                            if let Err(err) =
                                run_g733_op(&mut g733, |d| d.set_rgb(&rgb, battery.as_ref()))
                            {
                                warnings.push(format!("G733 LEDs: {err}"));
                            }
                        }
                        let _ = reply.send(warnings);
                    }
                    ActorCmd::ExchangeHidpp(target, feature_idx, fn_sw, params, reply) => {
                        let result = if suspended {
                            Err(LogiHubError::Hardware("system is suspending".into()))
                        } else {
                            match raw.exchange(target, feature_idx, fn_sw, &params) {
                                Ok(frame) => Ok(frame),
                                Err(
                                    err @ (LogiHubError::Hardware(_)
                                    | LogiHubError::DeviceNotFound(_)),
                                ) => {
                                    raw.invalidate(Some(target));
                                    Err(err)
                                }
                                Err(err) => Err(err),
                            }
                        };
                        let _ = reply.send(result);
                    }
                    ActorCmd::InvalidateAll(reply) => {
                        debug!("invalidating persistent HID handles");
                        g733.invalidate();
                        raw.invalidate(None);
                        let _ = reply.send(());
                    }
                    ActorCmd::SetSuspended(new_suspended, reply) => {
                        if new_suspended && !suspended {
                            debug!("closing persistent HID handles before system sleep");
                            g733.invalidate();
                            raw.invalidate(None);
                        }
                        suspended = new_suspended;
                        let _ = reply.send(());
                    }
                    ActorCmd::Shutdown(reply) => {
                        g733.invalidate();
                        raw.invalidate(None);
                        let _ = reply.send(());
                        should_break = true;
                    }
                }
                if should_break {
                    break;
                }
            }
            Err(std_mpsc::RecvTimeoutError::Timeout) => {}
            Err(std_mpsc::RecvTimeoutError::Disconnected) => break,
        }

        if !suspended {
            for ev in g733.drain_async_events() {
                let _ = event_tx.try_send(ev);
            }
            for ev in raw.drain_async_events() {
                let _ = g403_event_tx.try_send(ev);
            }
        }
    }

    g733.invalidate();
    raw.invalidate(None);
    info!("HID actor thread stopped cleanly");
}

fn handle_poll_g733<T: G733ActorTransport>(g733: &mut T) -> Result<G733PollSnapshot, LogiHubError> {
    let battery = run_g733_op(g733, |d| d.poll_battery())?;
    let sidetone = g733.get_sidetone().ok();
    let inactive_timeout_min = g733.get_inactive_timeout().ok();
    Ok(G733PollSnapshot {
        battery,
        sidetone,
        inactive_timeout_min,
    })
}

fn run_g733_op<T: G733ActorTransport, V, F>(g733: &mut T, op: F) -> Result<V, LogiHubError>
where
    F: FnOnce(&mut T) -> Result<V, LogiHubError>,
{
    match op(g733) {
        Ok(val) => Ok(val),
        Err(err @ LogiHubError::Hardware(_)) => {
            // Only real I/O or protocol failures drop the persistent handle;
            // DeviceNotFound (headset offline/standby) leaves the dongle handle open.
            g733.invalidate();
            Err(err)
        }
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use logihub_core::models::ChargingState;
    use tokio::time::timeout;

    #[derive(Default)]
    struct MockG733State {
        connected: bool,
        open_count: u32,
        invalidate_count: u32,
        sidetone: u8,
        inactive_timeout: u8,
        last_rgb: Option<RgbConfig>,
        fail_next_io: Option<&'static str>,
        standby: bool,
        queued_events: Vec<G733AsyncEvent>,
    }

    #[derive(Clone)]
    struct MockG733Transport {
        state: Arc<Mutex<MockG733State>>,
    }

    impl MockG733Transport {
        fn new() -> Self {
            Self {
                state: Arc::new(Mutex::new(MockG733State {
                    sidetone: 35,
                    inactive_timeout: 15,
                    ..Default::default()
                })),
            }
        }

        fn ensure_open(guard: &mut MockG733State) -> Result<(), LogiHubError> {
            if let Some(err) = guard.fail_next_io.take() {
                return Err(LogiHubError::Hardware(err.to_string()));
            }
            if !guard.connected {
                guard.connected = true;
                guard.open_count += 1;
            }
            if guard.standby {
                return Err(LogiHubError::DeviceNotFound(
                    "Logitech G733 headset offline or in standby".into(),
                ));
            }
            Ok(())
        }
    }

    impl G733Backend for MockG733Transport {
        fn poll_battery(&mut self) -> Result<G733RawBattery, LogiHubError> {
            let mut guard = self.state.lock().unwrap();
            Self::ensure_open(&mut guard)?;
            Ok(G733RawBattery {
                voltage_mv: 3920,
                charging: ChargingState::Discharging,
                reported_pct: Some(70),
            })
        }
    }

    impl G733ActorTransport for MockG733Transport {
        fn get_sidetone(&mut self) -> Result<u8, LogiHubError> {
            let mut guard = self.state.lock().unwrap();
            Self::ensure_open(&mut guard)?;
            Ok(guard.sidetone)
        }

        fn set_sidetone(&mut self, level: u8) -> Result<(), LogiHubError> {
            let mut guard = self.state.lock().unwrap();
            Self::ensure_open(&mut guard)?;
            guard.sidetone = level.min(100);
            Ok(())
        }

        fn get_inactive_timeout(&mut self) -> Result<u8, LogiHubError> {
            let mut guard = self.state.lock().unwrap();
            Self::ensure_open(&mut guard)?;
            Ok(guard.inactive_timeout)
        }

        fn set_inactive_timeout(&mut self, minutes: u8) -> Result<(), LogiHubError> {
            let mut guard = self.state.lock().unwrap();
            Self::ensure_open(&mut guard)?;
            guard.inactive_timeout = minutes;
            Ok(())
        }

        fn set_rgb(
            &mut self,
            config: &RgbConfig,
            _battery: Option<&BatteryState>,
        ) -> Result<(), LogiHubError> {
            let mut guard = self.state.lock().unwrap();
            Self::ensure_open(&mut guard)?;
            guard.last_rgb = Some(config.clone());
            Ok(())
        }

        fn poll_wired_battery(&mut self) -> Option<G733RawBattery> {
            None
        }

        fn drain_async_events(&mut self) -> Vec<G733AsyncEvent> {
            let mut guard = self.state.lock().unwrap();
            std::mem::take(&mut guard.queued_events)
        }

        fn invalidate(&mut self) {
            let mut guard = self.state.lock().unwrap();
            guard.connected = false;
            guard.invalidate_count += 1;
        }

        fn is_connected(&self) -> bool {
            self.state.lock().unwrap().connected
        }
    }

    #[derive(Clone, Default)]
    struct MockRawTransport {
        invalidate_count: Arc<Mutex<u32>>,
        fail_next: Arc<Mutex<bool>>,
    }

    impl HidppRawTransport for MockRawTransport {
        fn exchange(
            &mut self,
            target: HidppTarget,
            feature_idx: u8,
            fn_sw: u8,
            _params: &[u8],
        ) -> Result<[u8; 20], LogiHubError> {
            let mut fail = self.fail_next.lock().unwrap();
            if *fail {
                *fail = false;
                return Err(LogiHubError::Hardware("ENODEV".into()));
            }
            let mut frame = [0u8; 20];
            frame[0] = 0x11;
            frame[1] = target.device_index;
            frame[2] = feature_idx;
            frame[3] = fn_sw;
            Ok(frame)
        }

        fn invalidate(&mut self, _target: Option<HidppTarget>) {
            *self.invalidate_count.lock().unwrap() += 1;
        }
    }

    #[tokio::test]
    async fn persistent_handle_reused_across_polls_and_commands() {
        let g733 = MockG733Transport::new();
        let raw = MockRawTransport::default();
        let actor = HidActorHandle::spawn_with_transport(g733.clone(), raw);

        let snap = actor.poll_g733().await.unwrap();
        assert_eq!(snap.battery.voltage_mv, 3920);
        assert_eq!(snap.sidetone, Some(35));
        assert_eq!(snap.inactive_timeout_min, Some(15));

        actor.set_g733_sidetone(60).await.unwrap();
        actor.set_g733_inactive_timeout(30).await.unwrap();
        actor
            .set_g733_rgb(RgbConfig::default(), None)
            .await
            .unwrap();
        let _ = actor.poll_g733_battery().await.unwrap();

        {
            let guard = g733.state.lock().unwrap();
            assert_eq!(guard.open_count, 1, "handle must be opened only once");
            assert_eq!(guard.invalidate_count, 0);
            assert!(guard.connected);
            assert_eq!(guard.sidetone, 60);
            assert_eq!(guard.inactive_timeout, 30);
        }

        actor.shutdown().await;
    }

    #[tokio::test]
    async fn io_error_invalidates_handle_and_reconnects_cleanly() {
        let g733 = MockG733Transport::new();
        let raw = MockRawTransport::default();
        let actor = HidActorHandle::spawn_with_transport(g733.clone(), raw.clone());

        let _ = actor.poll_g733_battery().await.unwrap();
        assert_eq!(g733.state.lock().unwrap().open_count, 1);

        g733.state.lock().unwrap().fail_next_io = Some("EIO: device unplugged");
        let err = actor.set_g733_sidetone(40).await.unwrap_err();
        assert!(matches!(err, LogiHubError::Hardware(_)));

        {
            let guard = g733.state.lock().unwrap();
            assert!(!guard.connected);
            assert_eq!(guard.invalidate_count, 1);
        }

        // Next call re-opens a fresh handle cleanly.
        actor.set_g733_sidetone(40).await.unwrap();
        {
            let guard = g733.state.lock().unwrap();
            assert!(guard.connected);
            assert_eq!(guard.open_count, 2);
            assert_eq!(guard.sidetone, 40);
        }

        // Raw transport errors also invalidate raw handle.
        *raw.fail_next.lock().unwrap() = true;
        let target = HidppTarget {
            vendor_id: 0x046d,
            product_id: 0xc08f,
            usage_page: Some(0xff00),
            device_index: 0xff,
        };
        assert!(actor.exchange_hidpp(target, 0x00, 0x0a, &[]).await.is_err());
        assert_eq!(*raw.invalidate_count.lock().unwrap(), 1);
        assert!(actor.exchange_hidpp(target, 0x00, 0x0a, &[]).await.is_ok());

        actor.shutdown().await;
    }

    #[tokio::test]
    async fn suspend_invalidates_handles_and_pauses_operations_until_resume() {
        let g733 = MockG733Transport::new();
        let raw = MockRawTransport::default();
        let actor = HidActorHandle::spawn_with_transport(g733.clone(), raw.clone());

        let _ = actor.poll_g733_battery().await.unwrap();
        assert!(g733.state.lock().unwrap().connected);

        actor.set_suspended(true).await;
        assert!(!g733.state.lock().unwrap().connected);
        assert_eq!(g733.state.lock().unwrap().invalidate_count, 1);
        assert_eq!(*raw.invalidate_count.lock().unwrap(), 1);

        let err = actor.poll_g733_battery().await.unwrap_err();
        assert!(matches!(err, LogiHubError::Hardware(_)));
        let warnings = actor
            .apply_g733_profile(50, 10, RgbConfig::default(), None)
            .await;
        assert_eq!(warnings, vec!["system is suspending".to_string()]);

        actor.set_suspended(false).await;
        assert!(actor.poll_g733_battery().await.is_ok());
        assert_eq!(g733.state.lock().unwrap().open_count, 2);

        actor.shutdown().await;
    }

    #[tokio::test]
    async fn shutdown_completes_without_deadlock_and_invalidates() {
        let g733 = MockG733Transport::new();
        let raw = MockRawTransport::default();
        let actor = HidActorHandle::spawn_with_transport(g733.clone(), raw.clone());

        let _ = actor.poll_g733_battery().await.unwrap();
        timeout(Duration::from_secs(2), actor.shutdown())
            .await
            .expect("actor shutdown must not deadlock");

        assert!(!g733.state.lock().unwrap().connected);
        assert!(g733.state.lock().unwrap().invalidate_count >= 1);
        assert!(*raw.invalidate_count.lock().unwrap() >= 1);
    }

    #[tokio::test]
    async fn standby_keeps_dongle_handle_open_and_forwards_async_events() {
        let g733 = MockG733Transport::new();
        let raw = MockRawTransport::default();
        let (actor, mut events_rx) =
            HidActorHandle::spawn_with_transport_and_events(g733.clone(), raw);

        // Initial poll opens the dongle handle once.
        let _ = actor.poll_g733_battery().await.unwrap();
        assert_eq!(g733.state.lock().unwrap().open_count, 1);
        assert_eq!(g733.state.lock().unwrap().invalidate_count, 0);

        // Repeated standby responses (DeviceNotFound) must NOT drop or reset the open handle.
        g733.state.lock().unwrap().standby = true;
        for _ in 0..4 {
            let err = actor.poll_g733_battery().await.unwrap_err();
            assert!(matches!(err, LogiHubError::DeviceNotFound(_)));
        }
        assert_eq!(g733.state.lock().unwrap().open_count, 1);
        assert_eq!(g733.state.lock().unwrap().invalidate_count, 0);
        assert!(g733.state.lock().unwrap().connected);

        // Spontaneous async event queued on the open handle is pushed without extra polling.
        g733.state
            .lock()
            .unwrap()
            .queued_events
            .push(G733AsyncEvent::Battery(G733RawBattery {
                voltage_mv: 4050,
                charging: ChargingState::Charging,
                reported_pct: Some(88),
            }));
        let ev = timeout(Duration::from_secs(1), events_rx.recv())
            .await
            .expect("expected async G733 event")
            .expect("event channel open");
        assert_eq!(
            ev,
            G733AsyncEvent::Battery(G733RawBattery {
                voltage_mv: 4050,
                charging: ChargingState::Charging,
                reported_pct: Some(88),
            })
        );

        actor.shutdown().await;
    }
}
