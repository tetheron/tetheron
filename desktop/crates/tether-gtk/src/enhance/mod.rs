// SPDX-License-Identifier: GPL-3.0-or-later
//! Enhanced tier UI (Milestone 4.1): the "Phone screen" status row on the
//! device page and the set-up wizard (what it grants, preparing the phone,
//! pairing by QR or code or over USB, permissions, done).
//!
//! [`EnhanceUi`] keeps one wizard per device and routes the daemon-wide
//! `AdbPairingChanged` signal to the wizard that started the pairing.

mod status_row;
mod wizard;

use std::cell::RefCell;
use std::collections::HashMap;

use adw::prelude::*;
use gtk::glib::WeakRef;

pub use status_row::EnhancedStatusRow;
pub use wizard::{EnhancedWizard, WizardStart};

use crate::application::TetherApplication;
use crate::backend::AdbPairingStage;
use crate::models::DeviceObject;

/// Owned by the application.
#[derive(Default)]
pub struct EnhanceUi {
    wizards: RefCell<HashMap<String, WeakRef<EnhancedWizard>>>,
}

impl EnhanceUi {
    fn wizard(&self, device_id: &str) -> Option<EnhancedWizard> {
        self.wizards
            .borrow()
            .get(device_id)
            .and_then(|w| w.upgrade())
    }

    /// Present the wizard for a device (one at a time per device).
    pub fn present(&self, app: &TetherApplication, dev: &DeviceObject, start: WizardStart) {
        let win = app.present_window();
        if let Some(existing) = self.wizard(&dev.id()) {
            if existing.device() == *dev {
                existing.present(Some(&win));
                return;
            }
            existing.close_now();
        }
        let wizard = EnhancedWizard::new(dev, start);
        self.wizards
            .borrow_mut()
            .insert(dev.id(), wizard.downgrade());
        wizard.present(Some(&win));
    }

    /// `AdbPairingChanged(stage, detail)`.
    pub fn pairing_changed(&self, stage: AdbPairingStage, detail: &str) {
        let wizards: Vec<EnhancedWizard> = self
            .wizards
            .borrow()
            .values()
            .filter_map(|w| w.upgrade())
            .collect();
        for w in wizards {
            w.pairing_changed(stage, detail);
        }
        self.wizards
            .borrow_mut()
            .retain(|_, w| w.upgrade().is_some());
    }

    /// The daemon's properties changed (adb installed meanwhile?).
    pub fn daemon_changed(&self) {
        let wizards: Vec<EnhancedWizard> = self
            .wizards
            .borrow()
            .values()
            .filter_map(|w| w.upgrade())
            .collect();
        for w in wizards {
            w.daemon_changed();
        }
    }

    pub fn close_device(&self, device_id: &str) {
        let wizard = self.wizards.borrow_mut().remove(device_id);
        if let Some(w) = wizard.and_then(|w| w.upgrade()) {
            w.close_now();
        }
    }

    pub fn close_all(&self) {
        let wizards: Vec<WeakRef<EnhancedWizard>> =
            self.wizards.borrow_mut().drain().map(|(_, w)| w).collect();
        for w in wizards.into_iter().filter_map(|w| w.upgrade()) {
            w.close_now();
        }
    }
}
