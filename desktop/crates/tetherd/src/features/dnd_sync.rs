// SPDX-License-Identifier: GPL-3.0-or-later
//! Do-not-disturb sync between the desktop and the phones (`DndSync`).
//!
//! The rule: a change made on one side while the phone is connected is
//! copied to the other side. Nothing is copied at connect, when the two
//! sides may differ and neither is known to be the newer one. The desktop's
//! switch is on or off; on the phone, `priority`, `alarms` and `none` all
//! count as on, and the desktop turns the phone's on as `priority`.
//!
//! No protocol message is needed: the phone already pushes `DndState` and
//! takes `SetDnd`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tether_proto::v1::{self as pb};
use tokio::sync::{mpsc, watch};
use tracing::{debug, info, warn};

use super::{lock, DeviceState, Features};
use crate::dbus::short_id;
use crate::desktop_dnd::DesktopDnd;

/// A `DndState` that arrives this soon after our `SetDnd` with the same
/// value is the answer to it, not a change made on the phone.
const ECHO_WINDOW: Duration = Duration::from_secs(10);

/// Pause before looking again for a desktop we can use, or after the watch
/// on its switch broke.
const RETRY: Duration = Duration::from_secs(30);

/// `DndFilter` as on or off; `None` when the phone does not know.
pub fn filter_is_on(filter: i32) -> Option<bool> {
    match pb::DndFilter::try_from(filter) {
        Ok(pb::DndFilter::All) => Some(false),
        Ok(pb::DndFilter::Priority | pb::DndFilter::Alarms | pb::DndFilter::None) => Some(true),
        _ => None,
    }
}

#[derive(Default)]
struct Phone {
    /// Last state the phone reported on this connection.
    on: Option<bool>,
    /// What we asked of it lately.
    sent: Vec<(bool, Instant)>,
}

/// What each side last said. Decides what is a change and what is an echo
/// of our own doing.
#[derive(Default)]
pub struct SyncState {
    desktop: Option<bool>,
    phones: HashMap<String, Phone>,
}

impl SyncState {
    /// A phone reported its state. Returns the state the desktop has to
    /// take, if the report is a change made on the phone and `apply` is set.
    pub fn phone_reported(
        &mut self,
        id: &str,
        on: bool,
        now: Instant,
        apply: bool,
    ) -> Option<bool> {
        let phone = self.phones.entry(id.to_string()).or_default();
        let prev = phone.on.replace(on);
        phone
            .sent
            .retain(|(_, at)| now.duration_since(*at) < ECHO_WINDOW);
        let echo = match phone.sent.iter().position(|(value, _)| *value == on) {
            Some(i) => {
                // Older requests were overtaken by this one.
                phone.sent.drain(..=i);
                true
            }
            None => false,
        };
        // The first report of a connection is where the phone stands, not a
        // change; a repeated report is what a phone sends that refused us.
        if !apply || echo || prev.is_none() || prev == Some(on) || self.desktop == Some(on) {
            return None;
        }
        // Recorded now, so that the desktop's own report of it is no change.
        self.desktop = Some(on);
        Some(on)
    }

    /// The desktop reported its state. True if this is a change to copy to
    /// the phones (the first report only says where the desktop stands).
    pub fn desktop_reported(&mut self, on: bool) -> bool {
        let prev = self.desktop.replace(on);
        prev.is_some() && prev != Some(on)
    }

    /// What we believe the desktop's state is.
    pub fn set_desktop(&mut self, on: Option<bool>) {
        self.desktop = on;
    }

    /// Of `candidates`, the phones that are not at `on` and not on their
    /// way to it; remembers that each is being asked.
    pub fn phones_to_set(&mut self, on: bool, candidates: &[String], now: Instant) -> Vec<String> {
        let mut out = Vec::new();
        for id in candidates {
            let Some(phone) = self.phones.get_mut(id) else {
                continue;
            };
            phone
                .sent
                .retain(|(_, at)| now.duration_since(*at) < ECHO_WINDOW);
            // Where the phone will be once it has done what we last asked.
            let heading = phone.sent.last().map(|(value, _)| *value).or(phone.on);
            if heading.is_some_and(|p| p != on) {
                phone.sent.push((on, now));
                out.push(id.clone());
            }
        }
        out
    }

    /// The phone disconnected: its next report is a first one again.
    pub fn forget_phone(&mut self, id: &str) {
        self.phones.remove(id);
    }
}

/// The sync's state in [`Features`].
pub struct DndSync {
    desktop: DesktopDnd,
    state: Mutex<SyncState>,
    enabled: watch::Sender<bool>,
}

impl DndSync {
    /// `conn` is the session bus; `enabled` the `dnd_sync` setting.
    pub fn new(conn: zbus::Connection, enabled: bool) -> Self {
        Self {
            desktop: DesktopDnd::new(conn),
            state: Mutex::new(SyncState::default()),
            enabled: watch::channel(enabled).0,
        }
    }
}

impl Features {
    /// Watches the desktop's switch while `DndSync` is on.
    pub fn spawn_dnd_sync(self: &Arc<Self>) {
        let me = self.clone();
        tokio::spawn(async move {
            let mut enabled = me.dnd_sync.enabled.subscribe();
            loop {
                if !*enabled.borrow_and_update() {
                    lock(&me.dnd_sync.state).set_desktop(None);
                    if enabled.changed().await.is_err() {
                        return;
                    }
                    continue;
                }
                let Some(desktop) = me.dnd_sync.desktop.detect().await else {
                    debug!("DND sync: no desktop with a switch we know; looking again later");
                    tokio::select! {
                        () = tokio::time::sleep(RETRY) => {}
                        r = enabled.changed() => if r.is_err() { return },
                    }
                    continue;
                };
                info!("DND sync with the {} desktop", desktop.as_str());
                let (tx, mut rx) = mpsc::unbounded_channel();
                let watch = me.dnd_sync.desktop.watch(desktop, tx);
                tokio::pin!(watch);
                let broken = loop {
                    tokio::select! {
                        r = &mut watch => {
                            if let Err(e) = r {
                                debug!("DND sync: watch on the desktop ended: {e:#}");
                            }
                            break true;
                        }
                        Some(on) = rx.recv() => me.dnd_sync_desktop_reported(on).await,
                        r = enabled.changed() => {
                            if r.is_err() {
                                return;
                            }
                            if !*enabled.borrow() {
                                break false;
                            }
                        }
                    }
                };
                lock(&me.dnd_sync.state).set_desktop(None);
                if broken {
                    tokio::select! {
                        () = tokio::time::sleep(RETRY) => {}
                        r = enabled.changed() => if r.is_err() { return },
                    }
                }
            }
        });
    }

    /// `DndSync` was switched.
    pub fn dnd_sync_set_enabled(&self, on: bool) {
        self.dnd_sync.enabled.send_replace(on);
    }

    /// `DndSyncDesktop`: the desktop whose switch the sync uses, or "".
    pub async fn dnd_sync_desktop(&self) -> &'static str {
        self.dnd_sync
            .desktop
            .detect()
            .await
            .map_or("", |d| d.as_str())
    }

    /// The desktop's switch reported `on`.
    async fn dnd_sync_desktop_reported(&self, on: bool) {
        if lock(&self.dnd_sync.state).desktop_reported(on) {
            self.dnd_sync_push(on);
        }
    }

    /// Asks every connected phone that differs from `on` to follow.
    fn dnd_sync_push(&self, on: bool) {
        let candidates: Vec<String> = self
            .ctx
            .core
            .devices()
            .into_iter()
            .filter(|d| d.paired && d.connected && d.capabilities.iter().any(|c| c == "dnd"))
            .map(|d| d.id)
            .filter(|id| {
                let can_change = self
                    .device_if_open(id)
                    .is_some_and(|d| lock(&d.misc).dnd.as_ref().is_some_and(|s| s.can_change));
                if !can_change {
                    debug!(
                        "DND sync: {} has not granted notification-policy access",
                        short_id(id)
                    );
                }
                can_change
            })
            .collect();
        let targets = lock(&self.dnd_sync.state).phones_to_set(on, &candidates, Instant::now());
        let filter = if on {
            pb::DndFilter::Priority
        } else {
            pb::DndFilter::All
        };
        for id in targets {
            match self.ctx.core.set_dnd(&id, filter) {
                Ok(()) => info!(
                    "DND sync: desktop is {}, told {}",
                    if on { "on" } else { "off" },
                    short_id(&id)
                ),
                Err(e) => debug!("DND sync: SetDnd to {}: {e}", short_id(&id)),
            }
        }
    }

    /// A phone's `DndState`.
    pub async fn dnd_sync_phone_reported(&self, dev: &DeviceState, state: &pb::DndState) {
        let Some(on) = filter_is_on(state.filter) else {
            return;
        };
        let apply = self.ctx.config.get().dnd_sync;
        let target = lock(&self.dnd_sync.state).phone_reported(&dev.id, on, Instant::now(), apply);
        let Some(on) = target else {
            return;
        };
        let sync = &self.dnd_sync;
        let Some(desktop) = sync.desktop.detect().await else {
            lock(&sync.state).set_desktop(None);
            return;
        };
        match sync.desktop.set(desktop, on).await {
            Ok(()) => {
                info!(
                    "DND sync: {} is {}, set the desktop",
                    short_id(&dev.id),
                    if on { "on" } else { "off" }
                );
                // Other connected phones follow the desktop.
                self.dnd_sync_push(on);
            }
            Err(e) => {
                warn!("DND sync: cannot set the desktop: {e:#}");
                let actual = sync.desktop.get(desktop).await.ok();
                lock(&sync.state).set_desktop(actual);
            }
        }
    }

    /// A phone disconnected.
    pub fn dnd_sync_forget(&self, id: &str) {
        lock(&self.dnd_sync.state).forget_phone(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "phone-a";
    const B: &str = "phone-b";

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn filters_other_than_all_count_as_on() {
        assert_eq!(filter_is_on(pb::DndFilter::All as i32), Some(false));
        assert_eq!(filter_is_on(pb::DndFilter::Priority as i32), Some(true));
        assert_eq!(filter_is_on(pb::DndFilter::Alarms as i32), Some(true));
        assert_eq!(filter_is_on(pb::DndFilter::None as i32), Some(true));
        assert_eq!(filter_is_on(pb::DndFilter::Unspecified as i32), None);
        assert_eq!(filter_is_on(99), None);
    }

    #[test]
    fn nothing_is_copied_at_connect() {
        let mut s = SyncState::default();
        let now = Instant::now();
        // The desktop is off, the phone connects with DND on.
        assert!(!s.desktop_reported(false));
        assert_eq!(s.phone_reported(A, true, now, true), None);
        // And the other way round.
        let mut s = SyncState::default();
        assert!(!s.desktop_reported(true));
        assert_eq!(s.phone_reported(A, false, now, true), None);
    }

    #[test]
    fn a_change_on_the_phone_sets_the_desktop_once() {
        let mut s = SyncState::default();
        let now = Instant::now();
        s.desktop_reported(false);
        s.phone_reported(A, false, now, true);
        assert_eq!(s.phone_reported(A, true, now, true), Some(true));
        // The desktop reports what we just did to it: not a change.
        assert!(!s.desktop_reported(true));
        // The phone goes from priority to alarms: still on.
        assert_eq!(s.phone_reported(A, true, now, true), None);
        assert_eq!(s.phone_reported(A, false, now, true), Some(false));
    }

    #[test]
    fn a_change_on_the_desktop_goes_to_phones_that_differ() {
        let mut s = SyncState::default();
        let now = Instant::now();
        s.desktop_reported(false);
        s.phone_reported(A, false, now, true);
        s.phone_reported(B, true, now, true);
        assert!(s.desktop_reported(true));
        // B is on already; an unknown phone is left alone.
        assert_eq!(
            s.phones_to_set(true, &ids(&[A, B, "unknown"]), now),
            ids(&[A])
        );
        // A's answer is an echo and does not come back to the desktop.
        assert_eq!(s.phone_reported(A, true, now, true), None);
    }

    #[test]
    fn a_late_echo_does_not_undo_a_newer_desktop_change() {
        let mut s = SyncState::default();
        let t0 = Instant::now();
        s.desktop_reported(false);
        s.phone_reported(A, false, t0, true);
        // On, then off again before the phone answered.
        assert!(s.desktop_reported(true));
        assert_eq!(s.phones_to_set(true, &ids(&[A]), t0), ids(&[A]));
        assert!(s.desktop_reported(false));
        // The phone's last report reads off, but it is on its way to on.
        assert_eq!(s.phones_to_set(false, &ids(&[A]), t0), ids(&[A]));
        // Its two answers must not turn the desktop on and off again.
        assert_eq!(s.phone_reported(A, true, t0, true), None);
        assert_eq!(s.phone_reported(A, false, t0, true), None);
        // After that, a change on the phone counts again.
        assert_eq!(s.phone_reported(A, true, t0, true), Some(true));
    }

    #[test]
    fn the_same_value_after_the_echo_window_is_a_change() {
        let mut s = SyncState::default();
        let t0 = Instant::now();
        s.desktop_reported(false);
        s.phone_reported(A, false, t0, true);
        s.desktop_reported(true);
        s.phones_to_set(true, &ids(&[A]), t0);
        // The phone refused (no access) and repeated its state.
        assert_eq!(s.phone_reported(A, false, t0, true), None);
        // The user turned the desktop off; much later the phone goes on.
        s.desktop_reported(false);
        let later = t0 + ECHO_WINDOW + Duration::from_secs(1);
        assert_eq!(s.phone_reported(A, true, later, true), Some(true));
    }

    #[test]
    fn a_phone_that_refuses_changes_nothing() {
        let mut s = SyncState::default();
        let now = Instant::now();
        s.desktop_reported(false);
        s.phone_reported(A, false, now, true);
        assert!(s.desktop_reported(true));
        s.phones_to_set(true, &ids(&[A]), now);
        // It repeats "off": the desktop stays on.
        assert_eq!(s.phone_reported(A, false, now, true), None);
    }

    #[test]
    fn reports_are_recorded_but_not_applied_while_the_sync_is_off() {
        let mut s = SyncState::default();
        let now = Instant::now();
        s.phone_reported(A, false, now, false);
        assert_eq!(s.phone_reported(A, true, now, false), None);
        // Switched on: the next change counts.
        s.desktop_reported(true);
        assert_eq!(s.phone_reported(A, false, now, true), Some(false));
    }

    #[test]
    fn a_reconnect_starts_over() {
        let mut s = SyncState::default();
        let now = Instant::now();
        s.desktop_reported(false);
        s.phone_reported(A, false, now, true);
        s.forget_phone(A);
        // DND was switched on while the phone was away.
        assert_eq!(s.phone_reported(A, true, now, true), None);
        assert_eq!(s.phone_reported(A, false, now, true), None);
        assert_eq!(s.phone_reported(A, true, now, true), Some(true));
    }
}
