// SPDX-License-Identifier: GPL-3.0-or-later
//! Call windows and their lifecycle (Milestone 3): the incoming-call
//! [`IncomingCallBanner`], the per-device [`InCallWindow`] and the
//! Bluetooth pairing dialog, kept in step with the device's `Calls` list.
//!
//! Windows are looked up by device id, never held across a daemon restart:
//! `DaemonUnavailable` closes everything and the new `DeviceObject`s get
//! fresh windows.

mod banner;
mod in_call;
pub mod x11;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use adw::prelude::*;
use gtk::glib;
use gtk::glib::WeakRef;

pub use banner::IncomingCallBanner;
pub use in_call::InCallWindow;

use crate::application::TetherApplication;
use crate::backend::calls::{format_call_timer, in_call, primary_call, ringing_call};
use crate::backend::{BtPairingStage, Call, CallDirection, CallStatus};
use crate::dialogs::BtPairingDialog;
use crate::i18n::{gettext, gettext_f};
use crate::models::DeviceObject;
use crate::util;
use tracing::debug;

/// How long after `Dial` a new outgoing call opens the in-call window.
const DIAL_WINDOW_MS: u64 = 20_000;

type CallKey = (String, String);

/// Owned by the application.
#[derive(Default)]
pub struct CallUi {
    banners: RefCell<HashMap<CallKey, IncomingCallBanner>>,
    in_call: RefCell<HashMap<String, InCallWindow>>,
    /// Ringing calls a banner was shown for (never re-shown after hiding).
    shown_ringing: RefCell<HashSet<CallKey>>,
    /// Calls seen in the device's `Calls` list at least once. `IncomingCall`
    /// may arrive before the list update; a banner is only closed for a
    /// missing call once that call had been listed.
    listed: RefCell<HashSet<CallKey>>,
    /// Calls that open the in-call window once they connect.
    open_on_connect: RefCell<HashSet<CallKey>>,
    /// Device id → deadline (ms) for a `Dial` from this app.
    pending_dial: RefCell<HashMap<String, u64>>,
    /// Outgoing calls already seen (so a dial opens the window only once).
    seen_outgoing: RefCell<HashSet<CallKey>>,
    pairing: RefCell<HashMap<String, WeakRef<BtPairingDialog>>>,
}

impl CallUi {
    /// `IncomingCall`: show the banner.
    pub fn incoming(&self, app: &TetherApplication, dev: &DeviceObject, call: &Call) {
        if !dev.call_caps().calls || call.status != CallStatus::Ringing {
            return;
        }
        self.show_banner(app, dev, call);
    }

    fn show_banner(&self, app: &TetherApplication, dev: &DeviceObject, call: &Call) {
        let key = (dev.id(), call.id.clone());
        if let Some(b) = self.banners.borrow().get(&key) {
            b.set_call(call);
            b.present();
            return;
        }
        if !self.shown_ringing.borrow_mut().insert(key.clone()) {
            return;
        }
        self.open_on_connect.borrow_mut().insert(key.clone());
        debug!(device = %key.0, call = %key.1, "showing incoming-call banner");
        let banner = IncomingCallBanner::new(app, dev, call);
        let app2 = app.clone();
        let key2 = key.clone();
        banner.connect_close_request(move |_| {
            debug!(call = %key2.1, "banner closed");
            app2.call_ui().banners.borrow_mut().remove(&key2);
            glib::Propagation::Proceed
        });
        self.banners.borrow_mut().insert(key, banner.clone());
        banner.present();
        app.update_tray();
    }

    /// Re-show the banner for the device's ringing call (after hiding it).
    pub fn present_banner(&self, app: &TetherApplication, dev: &DeviceObject) {
        let calls = dev.calls();
        let Some(call) = ringing_call(&calls) else {
            return;
        };
        self.shown_ringing
            .borrow_mut()
            .remove(&(dev.id(), call.id.clone()));
        self.show_banner(app, dev, call);
    }

    /// The device's call list changed: close/open windows accordingly.
    pub fn calls_changed(&self, app: &TetherApplication, dev: &DeviceObject) {
        let id = dev.id();
        let calls = dev.calls();
        if !dev.call_caps().calls {
            self.close_device(&id);
            return;
        }

        // Banners: close when the call left `ringing`; remember to open the
        // in-call window when it connected (answered here, on the phone or
        // from the daemon's notification).
        let mut open_window = false;
        let banners: Vec<(CallKey, IncomingCallBanner)> = self
            .banners
            .borrow()
            .iter()
            .filter(|((d, _), _)| *d == id)
            .map(|(k, b)| (k.clone(), b.clone()))
            .collect();
        for c in &calls {
            self.listed.borrow_mut().insert((id.clone(), c.id.clone()));
        }
        for (key, banner) in banners {
            match calls.iter().find(|c| c.id == key.1) {
                Some(c) if c.status == CallStatus::Ringing => banner.set_call(c),
                None if !self.listed.borrow().contains(&key) => {}
                other => {
                    debug!(call = %key.1, status = ?other.map(|c| c.status), "call left ringing: closing banner");
                    self.banners.borrow_mut().remove(&key);
                    banner.close();
                }
            }
        }
        for c in &calls {
            let key = (id.clone(), c.id.clone());
            match c.status {
                // A ringing call without an `IncomingCall` signal (e.g. the
                // app started mid-ring) still gets its banner.
                CallStatus::Ringing => {
                    if !self.shown_ringing.borrow().contains(&key) {
                        self.show_banner(app, dev, c);
                    }
                }
                CallStatus::Active | CallStatus::Holding => {
                    if self.open_on_connect.borrow_mut().remove(&key) {
                        open_window = true;
                    }
                }
                CallStatus::Dialing => {}
                CallStatus::Ended => {
                    self.open_on_connect.borrow_mut().remove(&key);
                }
            }
            if c.direction == CallDirection::Outgoing
                && c.status.is_live()
                && self.seen_outgoing.borrow_mut().insert(key)
            {
                let deadline = self.pending_dial.borrow().get(&id).copied();
                if deadline.is_some_and(|d| util::now_ms() <= d) {
                    self.pending_dial.borrow_mut().remove(&id);
                    open_window = true;
                }
            }
        }
        // Forget calls that are gone.
        let live: HashSet<&str> = calls.iter().map(|c| c.id.as_str()).collect();
        let with_banner: HashSet<CallKey> = self.banners.borrow().keys().cloned().collect();
        let keep =
            |k: &CallKey| k.0 != id || live.contains(k.1.as_str()) || with_banner.contains(k);
        self.shown_ringing.borrow_mut().retain(|k| keep(k));
        self.listed.borrow_mut().retain(|k| keep(k));
        self.seen_outgoing
            .borrow_mut()
            .retain(|(d, c)| *d != id || live.contains(c.as_str()));

        if open_window {
            self.open_in_call(app, dev);
        }
        let window = self.in_call.borrow().get(&id).cloned();
        if let Some(w) = window {
            w.refresh();
        }
        app.update_tray();
    }

    /// Present (creating if needed) the in-call window for a device.
    pub fn open_in_call(&self, app: &TetherApplication, dev: &DeviceObject) {
        let id = dev.id();
        let existing = self.in_call.borrow().get(&id).cloned();
        if let Some(w) = existing {
            if w.device() == *dev {
                w.present();
                return;
            }
            // Bound to a stale object (daemon restarted).
            self.in_call.borrow_mut().remove(&id);
            w.close();
        }
        if !dev.calls().iter().any(|c| c.status.is_live()) {
            app.toast(&gettext("There is no call in progress"));
            return;
        }
        let w = InCallWindow::new(app, dev);
        let app2 = app.clone();
        let id2 = id.clone();
        let weak = w.downgrade();
        w.connect_close_request(move |_| {
            let mut map = app2.call_ui().in_call.borrow_mut();
            // Only forget the entry if it is still this window.
            if map
                .get(&id2)
                .is_some_and(|cur| weak.upgrade().is_some_and(|me| me == *cur))
            {
                map.remove(&id2);
            }
            glib::Propagation::Proceed
        });
        self.in_call.borrow_mut().insert(id, w.clone());
        w.present();
    }

    /// A `Dial` from this app succeeded: open the window when the call shows up.
    pub fn dial_started(&self, app: &TetherApplication, dev: &DeviceObject) {
        self.pending_dial
            .borrow_mut()
            .insert(dev.id(), util::now_ms() + DIAL_WINDOW_MS);
        // The call may already be in the list.
        self.calls_changed(app, dev);
    }

    /// The user answered from the banner (or elsewhere in this app).
    pub fn answered_here(&self, dev: &DeviceObject, call_id: &str) {
        self.open_on_connect
            .borrow_mut()
            .insert((dev.id(), call_id.to_owned()));
    }

    /// `BluetoothPairing`: forward to the open dialog, or open one at `confirm`.
    pub fn bluetooth_pairing(
        &self,
        app: &TetherApplication,
        dev: &DeviceObject,
        stage: BtPairingStage,
        detail: &str,
    ) {
        if self.pairing_dialog(dev).is_some() {
            // The dialog follows the device signal itself.
            return;
        }
        if stage == BtPairingStage::Confirm || stage == BtPairingStage::Failed {
            let dialog = self.present_pairing(app, dev);
            dialog.set_stage(stage, detail);
        }
    }

    fn pairing_dialog(&self, dev: &DeviceObject) -> Option<BtPairingDialog> {
        self.pairing
            .borrow()
            .get(&dev.id())
            .and_then(|w| w.upgrade())
    }

    /// Present the pairing dialog (on the main window) without starting it.
    pub fn present_pairing(&self, app: &TetherApplication, dev: &DeviceObject) -> BtPairingDialog {
        let win = app.present_window();
        if let Some(d) = self.pairing_dialog(dev) {
            d.present(Some(&win));
            return d;
        }
        let dialog = BtPairingDialog::new(dev);
        self.pairing
            .borrow_mut()
            .insert(dev.id(), dialog.downgrade());
        dialog.present(Some(&win));
        dialog
    }

    /// Close every window bound to a device.
    pub fn close_device(&self, device_id: &str) {
        let banners: Vec<IncomingCallBanner> = {
            let mut map = self.banners.borrow_mut();
            let keys: Vec<CallKey> = map
                .keys()
                .filter(|(d, _)| d == device_id)
                .cloned()
                .collect();
            keys.iter().filter_map(|k| map.remove(k)).collect()
        };
        for b in banners {
            b.close();
        }
        let window = self.in_call.borrow_mut().remove(device_id);
        if let Some(w) = window {
            w.close();
        }
        if let Some(d) = self
            .pairing
            .borrow_mut()
            .remove(device_id)
            .and_then(|w| w.upgrade())
        {
            d.force_close();
        }
        self.pending_dial.borrow_mut().remove(device_id);
        self.open_on_connect
            .borrow_mut()
            .retain(|(d, _)| d != device_id);
    }

    /// Daemon gone: close everything.
    pub fn close_all(&self) {
        let ids: HashSet<String> = self
            .banners
            .borrow()
            .keys()
            .map(|(d, _)| d.clone())
            .chain(self.in_call.borrow().keys().cloned())
            .chain(self.pairing.borrow().keys().cloned())
            .collect();
        for id in ids {
            self.close_device(&id);
        }
        self.shown_ringing.borrow_mut().clear();
        self.seen_outgoing.borrow_mut().clear();
        self.listed.borrow_mut().clear();
    }
}

/// One line for the tray / device page: "Incoming call from Ada",
/// "On a call with Ada · 3:21", "Calling Ada…". `None` when idle.
pub fn call_summary(calls: &[Call], with_timer: bool) -> Option<String> {
    if let Some(r) = ringing_call(calls) {
        if !in_call(calls) {
            // Translators: {caller} is a contact name or a phone number.
            return Some(gettext_f(
                "Incoming call from {caller}",
                &[("caller", &r.title())],
            ));
        }
    }
    let c = primary_call(calls)?;
    Some(match c.status {
        // Translators: {caller} is a contact name or a phone number.
        CallStatus::Dialing => gettext_f("Calling {caller}…", &[("caller", &c.title())]),
        // Translators: {caller} is a contact name or a phone number.
        CallStatus::Holding => gettext_f("{caller} is on hold", &[("caller", &c.title())]),
        // Translators: {caller} is a contact name or a phone number.
        CallStatus::Ringing => gettext_f("Incoming call from {caller}", &[("caller", &c.title())]),
        // Translators: {caller} is a contact name or a phone number, {time}
        // the duration of the call so far, such as "3:21".
        CallStatus::Active | CallStatus::Ended if with_timer && c.connected_ms > 0 => gettext_f(
            "On a call with {caller} · {time}",
            &[
                ("caller", &c.title()),
                ("time", &format_call_timer(c.elapsed_ms(util::now_ms()))),
            ],
        ),
        // Translators: {caller} is a contact name or a phone number.
        CallStatus::Active | CallStatus::Ended => {
            gettext_f("On a call with {caller}", &[("caller", &c.title())])
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(id: &str, status: CallStatus, name: &str) -> Call {
        Call {
            id: id.into(),
            status,
            display_name: name.into(),
            ..Default::default()
        }
    }

    #[test]
    fn summaries() {
        assert_eq!(call_summary(&[], false), None);
        assert_eq!(
            call_summary(&[call("1", CallStatus::Ringing, "Ada")], false).as_deref(),
            Some("Incoming call from Ada")
        );
        assert_eq!(
            call_summary(&[call("1", CallStatus::Dialing, "Ada")], false).as_deref(),
            Some("Calling Ada…")
        );
        // Call waiting: the active call wins.
        assert_eq!(
            call_summary(
                &[
                    call("1", CallStatus::Active, "Ada"),
                    call("2", CallStatus::Ringing, "Bob")
                ],
                false
            )
            .as_deref(),
            Some("On a call with Ada")
        );
        let mut c = call("1", CallStatus::Active, "Ada");
        c.connected_ms = util::now_ms() - 65_000;
        let s = call_summary(&[c], true).unwrap();
        assert!(s.starts_with("On a call with Ada · 1:0"), "{s}");
    }
}
