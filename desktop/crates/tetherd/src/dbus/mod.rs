// SPDX-License-Identifier: GPL-3.0-or-later
//! D-Bus surface of the daemon (`org.tether.Daemon` on the session bus) and
//! the bridge that forwards core events to signals and property changes.

pub mod daemon;
pub mod device;
pub mod dicts;

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use tether_core::{Core, Device, Event};
use tether_i18n::gettext_f;
use tracing::{debug, info, warn};
use zbus::Connection;
use zbus::OwnedObjectPath;

use crate::battery::LowBatteryWatcher;
use crate::config::ConfigStore;
use crate::features::Features;
use crate::file_manager::{FileManagerEntries, Phone};
use crate::notify::NotificationMirror;
use daemon::{DaemonIface, DaemonIfaceSignals};
use device::{DeviceIface, DeviceIfaceSignals};

/// Convert untrusted text to a valid D-Bus string, without changing cached data.
pub(crate) fn dbus_text(text: &str) -> Cow<'_, str> {
    if text.contains('\0') {
        Cow::Owned(text.replace('\0', "\u{fffd}"))
    } else {
        Cow::Borrowed(text)
    }
}

pub(crate) fn dbus_string(text: String) -> String {
    if text.contains('\0') {
        dbus_text(&text).into_owned()
    } else {
        text
    }
}

/// Typed signal arguments. Dictionary builders already sanitize nested values.
pub(crate) trait BusSignalArg {
    fn for_bus(self) -> Self;
}

impl BusSignalArg for String {
    fn for_bus(self) -> Self {
        dbus_string(self)
    }
}

impl<T: BusSignalArg> BusSignalArg for Vec<T> {
    fn for_bus(self) -> Self {
        self.into_iter().map(BusSignalArg::for_bus).collect()
    }
}

impl BusSignalArg for (String, u32, u32, bool) {
    fn for_bus(self) -> Self {
        (dbus_string(self.0), self.1, self.2, self.3)
    }
}

macro_rules! unchanged_signal_arg {
    ($($ty:ty),* $(,)?) => {
        $(impl BusSignalArg for $ty {
            fn for_bus(self) -> Self { self }
        })*
    };
}
unchanged_signal_arg!(bool, u32, u64, dicts::Dict);

/// Well-known bus name.
pub const BUS_NAME: &str = "org.tether.Daemon";

/// Phone SMS apps whose mirrored notifications would duplicate the messages
/// feature's own desktop notifications. While `messages` is active for a
/// device (peer capability, `sync_messages` and `MessageNotifications` on),
/// the desktop mirror skips these packages; the D-Bus `NotificationPosted`
/// signal is still emitted so clients can list them. The Android side does
/// not mark SMS notifications specially, hence the package list.
pub const SMS_PACKAGES: &[&str] = &[
    "com.samsung.android.messaging",
    "com.google.android.apps.messaging",
    "com.android.mms",
    "com.android.messaging",
    "org.fossify.messages",
    "com.simplemobiletools.smsmessenger",
    "com.textra",
    "com.moez.QKSMS",
];
/// Errors of the Milestone 4 methods (`org.tether.Error.*`). Earlier
/// methods keep answering `org.freedesktop.DBus.Error.Failed`.
#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.tether.Error")]
pub enum TetherError {
    /// Transport-level error.
    #[zbus(error)]
    ZBus(zbus::Error),
    /// The enhanced tier (or adb) is not in the state the call needs.
    NotReady(String),
    /// This computer, the phone or the helper lacks the feature.
    NotSupported(String),
    /// A malformed argument.
    InvalidArgs(String),
    /// Anything else.
    Failed(String),
}

impl From<crate::features::enhance::EnhanceError> for TetherError {
    fn from(e: crate::features::enhance::EnhanceError) -> Self {
        use crate::features::enhance::EnhanceError as E;
        match e {
            E::NotReady(s) => TetherError::NotReady(dbus_string(s)),
            E::NotSupported(s) => TetherError::NotSupported(dbus_string(s)),
            E::InvalidArgs(s) => TetherError::InvalidArgs(dbus_string(s)),
            E::Failed(s) => TetherError::Failed(dbus_string(s)),
        }
    }
}

/// Root object path.
pub const DAEMON_PATH: &str = "/org/tether/Daemon";

/// Object path of a device.
pub fn device_path(id: &str) -> OwnedObjectPath {
    // The fallback is a constant that is a valid path.
    #[allow(clippy::expect_used)]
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

/// The paired phones, for the entries in the file manager's menu.
pub fn paired_phones(core: &Core) -> Vec<Phone> {
    core.devices()
        .into_iter()
        .filter(|d| d.paired)
        .map(|d| Phone {
            id: d.id,
            name: d.name,
        })
        .collect()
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
    features: Arc<Features>,
    file_manager: Option<Arc<FileManagerEntries>>,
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
        features: Arc<Features>,
    ) -> Self {
        Self {
            conn,
            core,
            config,
            registry,
            packages,
            mirror,
            features,
            file_manager: None,
            battery: LowBatteryWatcher::default(),
            snapshots: HashMap::new(),
        }
    }

    /// Keep these entries of the file manager's menu in line with the
    /// paired phones.
    pub fn with_file_manager(mut self, entries: Arc<FileManagerEntries>) -> Self {
        self.file_manager = Some(entries);
        self
    }

    /// Whether a mirrored phone notification from `package` should be skipped
    /// because the messages feature posts its own notification for it.
    fn suppress_sms_mirror(&self, device_id: &str, package: &str) -> bool {
        if !SMS_PACKAGES.contains(&package) {
            return false;
        }
        let cfg = self.config.get();
        cfg.message_notifications
            && cfg.device(device_id).sync_messages
            && self.core.peer_has_capability(device_id, "messages")
    }

    /// Bring the entries in the file manager's menu in line with the paired
    /// phones and the `file_manager_entries` option. Cheap while nothing
    /// changed.
    fn sync_file_manager(&self) {
        if let Some(entries) = &self.file_manager {
            entries.sync(
                self.config.get().file_manager_entries,
                &paired_phones(&self.core),
                false,
            );
        }
    }

    /// Register existing devices, then forward events until the core stops.
    pub async fn run(mut self) {
        let mut rx = self.core.subscribe();
        for d in self.core.devices() {
            self.add_device(&d.id).await;
        }
        self.sync_file_manager();
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    let what = short_debug(&ev);
                    let started = std::time::Instant::now();
                    // Paired, unpaired, renamed.
                    let about_devices = matches!(
                        ev,
                        Event::DeviceAdded(_)
                            | Event::DeviceRemoved(_)
                            | Event::DeviceChanged(_)
                            | Event::PairingFinished { .. }
                    );
                    self.handle(ev).await;
                    if about_devices {
                        self.sync_file_manager();
                    }
                    let took = started.elapsed();
                    if took > std::time::Duration::from_secs(2) {
                        warn!("event handler took {} ms: {what}", took.as_millis());
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                    warn!("event bus lagged by {n} events; resyncing devices");
                    for d in self.core.devices() {
                        if !self.snapshots.contains_key(&d.id) {
                            self.add_device(&d.id).await;
                        } else {
                            self.device_changed(&d.id).await;
                        }
                    }
                    self.sync_file_manager();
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
            Event::PairingSasReady {
                device_id,
                sas,
                initiated_by_us,
            } => {
                // Desktop notification so the user notices a phone-initiated request
                // even without the GTK window open. Only once there is a code to
                // compare: the responder has none before the peer revealed its
                // nonce (ADR-0020), and a request alone must not pop up.
                if !initiated_by_us && !sas.trim().is_empty() {
                    if let Some(m) = &self.mirror {
                        let name = self
                            .core
                            .device(&device_id)
                            .map(|d| d.name)
                            .unwrap_or_else(|| short_id(&device_id).to_string());
                        m.post_pair_request(&device_id, &name, &sas).await;
                    }
                }
            }
            Event::PairingFinished {
                device_id,
                success,
                reason,
            } => {
                if let Some(m) = &self.mirror {
                    m.close_pair_request(&device_id).await;
                }
                if let Ok(iface) = self
                    .conn
                    .object_server()
                    .interface::<_, DeviceIface>(device_path(&device_id))
                    .await
                {
                    if let Err(e) = iface.pairing_finished(success, dbus_string(reason)).await {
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
                    if self.suppress_sms_mirror(&device_id, &package) {
                        debug!("mirror of {package} suppressed: messages feature handles SMS");
                    } else if notification.posted.category == "call"
                        && self.core.feature_active(&device_id, "calls")
                    {
                        debug!("mirror of {package} call notification suppressed: calls feature posts its own");
                    } else if let Some(m) = &self.mirror {
                        m.post(&device_id, &notification, cfg.group_notifications_by_app)
                            .await;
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
                    if let Err(e) = iface.notification_removed(dbus_string(key.clone())).await {
                        warn!("NotificationRemoved signal: {e}");
                    }
                }
                if let Some(m) = &self.mirror {
                    m.phone_removed(&device_id, &key).await;
                }
            }
            Event::NotificationActionRequested { .. }
            | Event::NotificationDismissRequested { .. }
            | Event::BlobRequested { .. } => {}
            Event::PeerDisconnected {
                device_id, reason, ..
            } => {
                info!(
                    "{} disconnected on purpose ({reason})",
                    short_id(&device_id)
                );
                self.device_changed(&device_id).await;
            }
            Event::PeerRequest { .. } | Event::StreamOffered { .. } => {}
            other => self.features.handle(&other).await,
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
            self.features.clone(),
        );
        match self.conn.object_server().at(&path, iface).await {
            Ok(_) => {
                self.registry.insert(id);
                self.snapshots.insert(id.to_string(), dev.clone());
                info!("exported {}", path.as_str());
                if dev.connected && dev.paired {
                    if let Some(m) = &self.mirror {
                        m.session_started(id);
                    }
                }
                self.features.on_device_changed(None, &dev).await;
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
                if prev.held != cur.held {
                    g.held_changed(em).await?;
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
                // Translators: {device} is the name of a phone; title of a notification.
                let summary = gettext_f("{device} battery low", &[("device", &cur.name)]);
                // Translators: {percent} is the charge of the phone's battery, a number from 0 to 100.
                let body = gettext_f("{percent}% remaining", &[("percent", &level)]);
                m.simple("battery-caution", &summary, &body).await;
            }
        }
        if cur.connected && cur.paired && !(prev.connected && prev.paired) {
            // The phone's notification snapshot follows.
            if let Some(m) = &self.mirror {
                m.session_started(id);
            }
        }
        self.features.on_device_changed(Some(&prev), &cur).await;
        self.snapshots.insert(id.to_string(), cur);
    }
}

/// Start of a device id or blob hash for logs. Both are 64 hex characters
/// when valid; anything that cannot be cut after 8 bytes is returned whole.
pub fn short_id(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

/// The first ~80 characters of `v`'s `Debug` output (formatting stops early).
fn short_debug(v: &impl std::fmt::Debug) -> String {
    struct Capped(String);
    impl std::fmt::Write for Capped {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            for c in s.chars() {
                if self.0.len() >= 80 {
                    return Err(std::fmt::Error);
                }
                self.0.push(c);
            }
            Ok(())
        }
    }
    let mut c = Capped(String::new());
    let _ = std::fmt::write(&mut c, format_args!("{v:?}"));
    c.0
}
