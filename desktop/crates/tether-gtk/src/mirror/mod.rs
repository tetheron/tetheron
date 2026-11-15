// SPDX-License-Identifier: GPL-3.0-or-later
//! Phone-screen mirroring (Milestone 4.1, ADR-0018): the [`MirrorWindow`],
//! its connection handling and the pure pieces under it.
//!
//! * [`framing`]: the MIRROR record framing of `shell.proto` (parse, encode,
//!   codec-config merging, Annex-B splitting).
//! * [`input`]: letterbox coordinate mapping, key tables, shortcuts, input
//!   event builders.
//! * [`session`]: the connection's reader and writer threads.
//! * `pipeline` (cargo feature `mirror`): GStreamer decode into a GTK
//!   paintable, decoder selection and fallback.
//! * `clips`: two embedded H.264 test clips for the mock phone and the tests.
//!
//! [`MirrorUi`] owns the windows, one per device, looked up by device id and
//! never kept across a daemon restart (like the call windows).

#[cfg(any(feature = "mock", all(test, feature = "mirror")))]
#[cfg_attr(not(feature = "mock"), allow(dead_code))]
pub mod clips;
// The mock phone's half (Annex-B splitting, meta/input codecs) and the
// decoder's half (config merging) are each unused without their feature.
#[cfg_attr(not(all(feature = "mirror", feature = "mock")), allow(dead_code))]
pub mod framing;
pub mod input;
#[cfg(feature = "mirror")]
pub mod pipeline;
pub mod session;
mod window;

use std::cell::RefCell;
use std::collections::HashMap;

use adw::prelude::*;
use gtk::glib;

pub use window::{MirrorTarget, MirrorWindow};

use crate::application::TetherApplication;
use crate::models::DeviceObject;

/// `(device id, package)`; the package is empty for the phone's own screen.
type WindowKey = (String, String);

/// Owned by the application.
#[derive(Default)]
pub struct MirrorUi {
    windows: RefCell<HashMap<WindowKey, MirrorWindow>>,
}

impl MirrorUi {
    /// Present the device's window for `target` (the phone screen, or one
    /// app), opening and starting it if needed. `screen_off` applies to a
    /// newly started mirror of the phone screen.
    pub fn open(
        &self,
        app: &TetherApplication,
        dev: &DeviceObject,
        target: MirrorTarget,
        screen_off: bool,
    ) {
        let key: WindowKey = (dev.id(), target.package().unwrap_or_default().to_owned());
        let existing = self.windows.borrow().get(&key).cloned();
        if let Some(w) = existing {
            if w.device() == *dev {
                w.present();
                if w.mirror_id().is_none() {
                    w.start();
                }
                return;
            }
            // Bound to a stale object (daemon restarted).
            self.windows.borrow_mut().remove(&key);
            w.close();
        }
        let window = MirrorWindow::new(app, dev, target, screen_off);
        let app2 = app.clone();
        let key2 = key.clone();
        window.connect_close_request(move |w| {
            let ui = app2.mirror_ui();
            let same = ui.windows.borrow().get(&key2).is_some_and(|x| x == w);
            if same {
                ui.windows.borrow_mut().remove(&key2);
            }
            glib::Propagation::Proceed
        });
        self.windows.borrow_mut().insert(key, window.clone());
        window.present();
        window.start();
    }

    fn of_device(&self, device_id: &str) -> Vec<MirrorWindow> {
        self.windows
            .borrow()
            .iter()
            .filter(|((d, _), _)| d == device_id)
            .map(|(_, w)| w.clone())
            .collect()
    }

    /// `MirrorEnded(id, reason)` for a device: the window that owns that
    /// mirror reacts.
    pub fn mirror_ended(&self, device_id: &str, mirror_id: &str, reason: &str) {
        for w in self.of_device(device_id) {
            w.mirror_ended(mirror_id, reason);
        }
    }

    /// The device is gone.
    pub fn close_device(&self, device_id: &str) {
        let windows = self.of_device(device_id);
        self.windows.borrow_mut().retain(|(d, _), _| d != device_id);
        for w in windows {
            w.close();
        }
    }

    /// The daemon is gone: every window is bound to stale objects.
    pub fn close_all(&self) {
        let windows: Vec<MirrorWindow> =
            self.windows.borrow_mut().drain().map(|(_, w)| w).collect();
        for w in windows {
            w.close();
        }
    }
}
