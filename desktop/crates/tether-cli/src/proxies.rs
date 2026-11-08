// SPDX-License-Identifier: GPL-3.0-or-later
//! zbus proxies for `org.tether.Daemon1` and `org.tether.Device1`
//! (see docs/dbus-api.md).

use std::collections::HashMap;

use zbus::zvariant::{OwnedObjectPath, OwnedValue};

/// Bus name of the daemon.
pub const BUS_NAME: &str = "org.tether.Daemon";

#[zbus::proxy(
    interface = "org.tether.Daemon1",
    default_service = "org.tether.Daemon",
    default_path = "/org/tether/Daemon",
    gen_blocking = false
)]
pub trait Daemon {
    #[zbus(property)]
    fn self_id(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn self_name(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn set_self_name(&self, name: &str) -> zbus::Result<()>;
    #[zbus(property)]
    fn version(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn discoverable(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_discoverable(&self, on: bool) -> zbus::Result<()>;
    #[zbus(property)]
    fn show_desktop_notifications(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_show_desktop_notifications(&self, on: bool) -> zbus::Result<()>;

    fn list_devices(&self) -> zbus::Result<Vec<OwnedObjectPath>>;
    fn start_discovery(&self) -> zbus::Result<()>;
    fn stop_discovery(&self) -> zbus::Result<()>;
    fn add_manual_address(&self, address: &str) -> zbus::Result<()>;
    fn generate_pairing_qr(&self) -> zbus::Result<String>;
    fn cancel_pairing_qr(&self) -> zbus::Result<()>;

    #[zbus(signal)]
    fn device_added(&self, path: OwnedObjectPath) -> zbus::Result<()>;
    #[zbus(signal)]
    fn device_removed(&self, path: OwnedObjectPath) -> zbus::Result<()>;
    #[zbus(signal)]
    fn qr_pairing_started(&self, path: OwnedObjectPath) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.tether.Device1",
    default_service = "org.tether.Daemon",
    gen_blocking = false
)]
pub trait Device {
    #[zbus(property)]
    fn id(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn name(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn kind(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn paired(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn connected(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn reachable(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn addresses(&self) -> zbus::Result<Vec<String>>;
    #[zbus(property)]
    fn pair_state(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn pairing_sas(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn battery_level(&self) -> zbus::Result<i32>;
    #[zbus(property)]
    fn battery_charging(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn model(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn manufacturer(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn os_version(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn capabilities(&self) -> zbus::Result<Vec<String>>;
    #[zbus(property)]
    fn last_seen(&self) -> zbus::Result<u64>;

    fn request_pair(&self) -> zbus::Result<()>;
    fn confirm_pair(&self) -> zbus::Result<()>;
    fn reject_pair(&self) -> zbus::Result<()>;
    fn unpair(&self) -> zbus::Result<()>;
    fn connect(&self) -> zbus::Result<()>;
    fn disconnect(&self) -> zbus::Result<()>;
    fn get_notifications(&self) -> zbus::Result<Vec<HashMap<String, OwnedValue>>>;
    fn activate_notification(&self, key: &str, index: i32, reply_text: &str) -> zbus::Result<()>;
    fn dismiss_notification(&self, key: &str) -> zbus::Result<()>;
    fn get_app_notification_settings(&self) -> zbus::Result<HashMap<String, bool>>;
    fn set_app_notifications_enabled(&self, package: &str, enabled: bool) -> zbus::Result<()>;

    #[zbus(signal)]
    fn notification_posted(&self, notification: HashMap<String, OwnedValue>) -> zbus::Result<()>;
    #[zbus(signal)]
    fn notification_removed(&self, key: String) -> zbus::Result<()>;
    #[zbus(signal)]
    fn reply_requested(&self, key: String) -> zbus::Result<()>;
    #[zbus(signal)]
    fn pairing_finished(&self, success: bool, reason: String) -> zbus::Result<()>;
}
