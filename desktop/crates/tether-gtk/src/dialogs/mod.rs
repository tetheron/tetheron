// SPDX-License-Identifier: GPL-3.0-or-later
//! Dialogs: pairing QR, add-by-address, preferences, per-app notification settings.

mod add_address;
mod app_settings;
mod preferences;
mod qr;

pub use add_address::AddAddressDialog;
pub use app_settings::AppSettingsDialog;
pub use preferences::PreferencesDialog;
pub use qr::QrDialog;
