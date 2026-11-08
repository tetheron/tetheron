// SPDX-License-Identifier: GPL-3.0-or-later
//! D-Bus surface of the daemon (`org.tether.Daemon` on the session bus) and
//! the bridge that forwards core events to signals and property changes.

pub mod daemon;
pub mod device;

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use tether_core::{Core, Device, Event};
use tracing::{debug, info, warn};
use zbus::zvariant::OwnedObjectPath;
use zbus::Connection;

use crate::battery::LowBatteryWatcher;
use crate::config::ConfigStore;
use crate::notify::NotificationMirror;
use daemon::{DaemonIface, DaemonIfaceSignals};
use device::{DeviceIface, DeviceIfaceSignals};

/// Well-known bus name.
pub const BUS_NAME: &str = "org.tether.Daemon";
/// Root object path.
pub const DAEMON_PATH: &str = "/org/tether/Daemon";

/// Object path of a device.
pub fn device_path(id: &str) -> OwnedObjectPath {
    OwnedObjectPath::try_from(format!("/org/tether/Devices/{id}")).unwrap_or_else(|_| {
        OwnedObjectPath::try_from("/org/tether/Devices/invalid").expect("static path is valid")
    })
}

/// Ids of devices that currently have a D-Bus object.
#[derive(Default)]
pub struct Registry {
    ids: Mutex<BTreeSet<String>>,
}

impl Registry {
    fn insert(&self, id: &str) {
        if let Ok(mut s) = self.ids.lock() {
            s.insert(id.to_string());
        }
    }
    fn remove(&self, id: &str) {
        if let Ok(mut s) = self.ids.lock() {
            s.remove(id);
        }
    }
    /// Paths of all registered devices.
    pub fn paths(&self) -> Vec<OwnedObjectPath> {
        self.ids
            .lock()
            .map(|s| s.iter().map(|id| device_path(id)).collect())
            .unwrap_or_default()
    }
}

/// Packages seen per device (for `GetAppNotificationSettings`).
pub type KnownPackages = Arc<Mutex<HashMap<String, BTreeSet<String>>>>;

/// Forwards core events to D-Bus.
pub struct Bridge {
    conn: Connection,
    core: Core,
    config: Arc<ConfigStore>,
    registry: Arc<Registry>,
    packages: KnownPackages,
    mirror: Option<Arc<NotificationMirror>>,
    battery: LowBatteryWatcher,
    snapshots: HashMap<String, Device>,
}

impl Bridge {
    /// Create the bridge; call [`Bridge::run`] to start forwarding.
    pub fn new(
        conn: Connection,
        core: Core,
        config: Arc<ConfigStore>,
        registry: Arc<Registry>,
        packages: KnownPackages,
        mirror: Option<Arc<NotificationMirror>>,
    ) -> Self {
        Self {
            conn,
            core,
            config,
            registry,
            packages,
            mirror,
            battery: LowBatteryWatcher::default(),
            snapshots: HashMap::new(),
        }
    }

    /// Register existing devices, then forward events until the core stops.
    pub async fn run(mut self) {
        let mut rx = self.core.subscribe();
        for d in self.core.devices() {
            self.add_device(&d.id).await;
        }
        loop {
            match rx.recv().await {
                Ok(ev) => self.handle(ev).await,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                    warn!("event bus lagged by {n} events; resyncing devices");
                    for d in self.core.devices() {
                        if !self.snapshots.contains_key(&d.id) {
                            self.add_device(&d.id).await;
                        } else {
                            self.device_changed(&d.id).await;
                        }
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            }
        }
    }

    async fn handle(&mut self, ev: Event) {
        match ev {
            Event::DeviceAdded(id) => self.add_device(&id).await,
            Event::DeviceRemoved(id) => self.remove_device(&id).await,
            Event::DeviceChanged(id) => self.device_changed(&id).await,
            Event::PairingSasReady { .. } => {}
            Event::PairingFinished {
                device_id,
                success,
                reason,
            } => {
                if let Ok(iface) = self
                    .conn
                    .object_server()
                    .interface::<_, DeviceIface>(device_path(&device_id))
                    .await
                {
                    if let Err(e) = iface.pairing_finished(success, reason).await {
                        warn!("PairingFinished signal: {e}");
                    }
                }
            }
            Event::QrPairingStarted { device_id } => {
                if !self.snapshots.contains_key(&device_id) {
                    self.add_device(&device_id).await;
                }
                if let Ok(iface) = self
                    .conn
                    .object_server()
                    .interface::<_, DaemonIface>(DAEMON_PATH)
                    .await
                {
                    if let Err(e) = iface
                        .qr_pairing_started(device_path(&device_id).into())
                        .await
                    {
                        warn!("QrPairingStarted signal: {e}");
                    }
                }
            }
            Event::NotificationPosted {
                device_id,
                notification,
            } => {
                let package = notification.posted.package.clone();
                if let Ok(mut p) = self.packages.lock() {
                    p.entry(device_id.clone())
                        .or_default()
                        .insert(package.clone());
                }
                let cfg = self.config.get();
                if cfg.is_blocked(&device_id, &package) {
                    debug!("notification from blocked package {package} ignored");
                    return;
                }
                if let Ok(iface) = self
                    .conn
                    .object_server()
                    .interface::<_, DeviceIface>(device_path(&device_id))
                    .await
                {
                    if let Err(e) = iface
                        .notification_posted(device::notification_dict(&notification))
                        .await
                    {
                        warn!("NotificationPosted signal: {e}");
                    }
                }
                if cfg.show_desktop_notifications {
                    if let Some(m) = &self.mirror {
                        m.post(&device_id, &notification).await;
                    }
                }
            }
            Event::NotificationRemoved { device_id, key, .. } => {
                if let Ok(iface) = self
                    .conn
                    .object_server()
                    .interface::<_, DeviceIface>(device_path(&device_id))
                    .await
                {
                    if let Err(e) = iface.notification_removed(key.clone()).await {
                        warn!("NotificationRemoved signal: {e}");
                    }
                }
                if let Some(m) = &self.mirror {
                    m.close(&device_id, &key).await;
                }
            }
            Event::NotificationActionRequested { .. }
            | Event::NotificationDismissRequested { .. }
            | Event::BlobRequested { .. }
            | Event::BlobReceived { .. } => {}
        }
    }

    async fn add_device(&mut self, id: &str) {
        let Some(dev) = self.core.device(id) else {
            return;
        };
        if self.snapshots.contains_key(id) {
            return;
        }
        let path = device_path(id);
        let iface = DeviceIface::new(
            self.core.clone(),
            id.to_string(),
            self.config.clone(),
            self.packages.clone(),
        );
        match self.conn.object_server().at(&path, iface).await {
            Ok(_) => {
                self.registry.insert(id);
                self.snapshots.insert(id.to_string(), dev);
                info!("exported {}", path.as_str());
                if let Ok(d) = self
                    .conn
                    .object_server()
                    .interface::<_, DaemonIface>(DAEMON_PATH)
                    .await
                {
                    if let Err(e) = d.device_added(path.into()).await {
                        warn!("DeviceAdded signal: {e}");
                    }
                }
            }
            Err(e) => warn!("cannot export {}: {e}", path.as_str()),
        }
    }

    async fn remove_device(&mut self, id: &str) {
        let path = device_path(id);
        self.registry.remove(id);
        self.snapshots.remove(id);
        if let Some(m) = &self.mirror {
            m.forget_device(id);
        }
        match self
            .conn
            .object_server()
            .remove::<DeviceIface, _>(&path)
            .await
        {
            Ok(true) => {
                info!("removed {}", path.as_str());
                if let Ok(d) = self
                    .conn
                    .object_server()
                    .interface::<_, DaemonIface>(DAEMON_PATH)
                    .await
                {
                    if let Err(e) = d.device_removed(path.into()).await {
                        warn!("DeviceRemoved signal: {e}");
                    }
                }
            }
            Ok(false) => {}
            Err(e) => debug!("remove {}: {e}", path.as_str()),
        }
    }

    async fn device_changed(&mut self, id: &str) {
        let Some(cur) = self.core.device(id) else {
            return;
        };
        let Some(prev) = self.snapshots.get(id).cloned() else {
            self.add_device(id).await;
            return;
        };
        if prev == cur {
            return;
        }
        let path = device_path(id);
        if let Ok(iface) = self
            .conn
            .object_server()
            .interface::<_, DeviceIface>(&path)
            .await
        {
            let em = iface.signal_emitter();
            let g = iface.get().await;
            let r: zbus::Result<()> = async {
                if prev.name != cur.name {
                    g.name_changed(em).await?;
                }
                if prev.kind != cur.kind {
                    g.kind_changed(em).await?;
                }
                if prev.paired != cur.paired {
                    g.paired_changed(em).await?;
                }
                if prev.connected != cur.connected {
                    g.connected_changed(em).await?;
                }
                if prev.reachable != cur.reachable {
                    g.reachable_changed(em).await?;
                }
                if prev.addrs != cur.addrs {
                    g.addresses_changed(em).await?;
                }
                if prev.pair_state != cur.pair_state {
                    g.pair_state_changed(em).await?;
                }
                if prev.sas != cur.sas {
                    g.pairing_sas_changed(em).await?;
                }
                if prev.battery.map(|b| b.level) != cur.battery.map(|b| b.level) {
                    g.battery_level_changed(em).await?;
                }
                if prev.battery.map(|b| b.charging) != cur.battery.map(|b| b.charging) {
                    g.battery_charging_changed(em).await?;
                }
                if prev.info != cur.info {
                    g.model_changed(em).await?;
                    g.manufacturer_changed(em).await?;
                    g.os_version_changed(em).await?;
                }
                if prev.capabilities != cur.capabilities {
                    g.capabilities_changed(em).await?;
                }
                if prev.last_seen != cur.last_seen {
                    g.last_seen_changed(em).await?;
                }
                Ok(())
            }
            .await;
            if let Err(e) = r {
                warn!("PropertiesChanged for {}: {e}", path.as_str());
            }
        }
        if let Some(level) = self.battery.check(&cur) {
            info!("{} battery low: {level}%", cur.name);
            if let Some(m) = &self.mirror {
                m.simple(
                    "battery-caution",
                    &format!("{} battery low", cur.name),
                    &format!("{level}% remaining"),
                )
                .await;
            }
        }
        self.snapshots.insert(id.to_string(), cur);
    }
}
