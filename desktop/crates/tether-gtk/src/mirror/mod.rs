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

pub use window::MirrorWindow;

use crate::application::TetherApplication;
use crate::models::DeviceObject;

/// Owned by the application.
#[derive(Default)]
pub struct MirrorUi {
    windows: RefCell<HashMap<String, MirrorWindow>>,
}

impl MirrorUi {
    /// Present the device's mirror window, opening (and starting) it if
    /// needed. `screen_off` applies to a newly started mirror.
    pub fn open(&self, app: &TetherApplication, dev: &DeviceObject, screen_off: bool) {
        let id = dev.id();
        let existing = self.windows.borrow().get(&id).cloned();
        if let Some(w) = existing {
            if w.device() == *dev {
                w.present();
                if w.mirror_id().is_none() {
                    w.start();
                }
                return;
            }
            // Bound to a stale object (daemon restarted).
            self.windows.borrow_mut().remove(&id);
            w.close();
        }
        let window = MirrorWindow::new(app, dev, screen_off);
        let app2 = app.clone();
        let id2 = id.clone();
        window.connect_close_request(move |w| {
            let ui = app2.mirror_ui();
            let same = ui.windows.borrow().get(&id2).is_some_and(|x| x == w);
            if same {
                ui.windows.borrow_mut().remove(&id2);
            }
            glib::Propagation::Proceed
        });
        self.windows.borrow_mut().insert(id, window.clone());
        window.present();
        window.start();
    }

    /// `MirrorEnded(id, reason)` for a device.
    pub fn mirror_ended(&self, device_id: &str, mirror_id: &str, reason: &str) {
        let window = self.windows.borrow().get(device_id).cloned();
        if let Some(w) = window {
            w.mirror_ended(mirror_id, reason);
        }
    }

    /// The device is gone.
    pub fn close_device(&self, device_id: &str) {
        let window = self.windows.borrow_mut().remove(device_id);
        if let Some(w) = window {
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

    /// Is a mirror window open for this device?
    pub fn is_open(&self, device_id: &str) -> bool {
        self.windows.borrow().contains_key(device_id)
    }
}
