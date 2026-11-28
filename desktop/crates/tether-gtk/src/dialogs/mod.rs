// SPDX-License-Identifier: GPL-3.0-or-later
//! Dialogs: pairing QR, add-by-address, preferences, per-app notification
//! settings, incoming file offers, image viewer, Bluetooth call-audio pairing.

mod add_address;
mod app_settings;
mod bt_pairing;
mod file_offer;
pub mod image_viewer;
mod preferences;
mod qr;
mod webcam_setup;

pub use add_address::AddAddressDialog;
pub use app_settings::AppSettingsDialog;
pub use bt_pairing::BtPairingDialog;
pub use file_offer::FileOfferDialog;
pub use image_viewer::ImageViewer;
pub use preferences::PreferencesDialog;
pub use qr::QrDialog;
pub use webcam_setup::WebcamSetupDialog;
