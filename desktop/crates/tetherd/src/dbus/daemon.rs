// SPDX-License-Identifier: GPL-3.0-or-later
//! `/org/tether/Daemon` — `org.tether.Daemon1`.

use std::sync::Arc;

use tether_core::Core;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedObjectPath};

use super::Registry;
use crate::config::ConfigStore;

/// Root interface implementation.
pub struct DaemonIface {
    core: Core,
    config: Arc<ConfigStore>,
    registry: Arc<Registry>,
}

impl DaemonIface {
    /// New root object.
    pub fn new(core: Core, config: Arc<ConfigStore>, registry: Arc<Registry>) -> Self {
        Self {
            core,
            config,
            registry,
        }
    }
}

fn failed(e: impl std::fmt::Display) -> zbus::fdo::Error {
    zbus::fdo::Error::Failed(e.to_string())
}

#[zbus::interface(name = "org.tether.Daemon1")]
impl DaemonIface {
    #[zbus(property)]
    fn self_id(&self) -> String {
        self.core.self_id().to_string()
    }

    #[zbus(property)]
    fn self_name(&self) -> String {
        self.core.name()
    }

    #[zbus(property)]
    fn set_self_name(&mut self, name: String) -> zbus::fdo::Result<()> {
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err(zbus::fdo::Error::InvalidArgs(
                "name must not be empty".into(),
            ));
        }
        self.core.set_name(&name);
        self.config.update(|c| c.name = name);
        Ok(())
    }

    #[zbus(property)]
    fn version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }

    #[zbus(property)]
    fn discoverable(&self) -> bool {
        self.core.discoverable()
    }

    #[zbus(property)]
    fn set_discoverable(&mut self, on: bool) {
        self.core.set_discoverable(on);
        self.config.update(|c| c.discoverable = on);
    }

    #[zbus(property)]
    fn show_desktop_notifications(&self) -> bool {
        self.config.get().show_desktop_notifications
    }

    #[zbus(property)]
    fn set_show_desktop_notifications(&mut self, on: bool) {
        self.config.update(|c| c.show_desktop_notifications = on);
    }

    /// All known devices (paired, connected or merely discovered).
    fn list_devices(&self) -> Vec<OwnedObjectPath> {
        self.registry.paths()
    }

    /// Burst UDP beacons for a few seconds.
    fn start_discovery(&self) {
        self.core.start_discovery();
    }

    /// End a beacon burst.
    fn stop_discovery(&self) {
        self.core.stop_discovery();
    }

    /// `host` or `host:port`; dials immediately and remembers the address.
    async fn add_manual_address(&self, address: String) -> zbus::fdo::Result<()> {
        self.core
            .add_manual_address(&address)
            .await
            .map_err(failed)?;
        self.config.update(|c| {
            if !c.manual_addresses.contains(&address) {
                c.manual_addresses.push(address);
            }
        });
        Ok(())
    }

    /// New `tether://pair?...` URI valid for 5 minutes; invalidates the previous one.
    fn generate_pairing_qr(&self) -> String {
        self.core.generate_pairing_qr()
    }

    /// Invalidate the current QR secret.
    fn cancel_pairing_qr(&self) {
        self.core.cancel_pairing_qr();
    }

    #[zbus(signal)]
    async fn device_added(emitter: &SignalEmitter<'_>, path: ObjectPath<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn device_removed(emitter: &SignalEmitter<'_>, path: ObjectPath<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn qr_pairing_started(
        emitter: &SignalEmitter<'_>,
        path: ObjectPath<'_>,
    ) -> zbus::Result<()>;
}
