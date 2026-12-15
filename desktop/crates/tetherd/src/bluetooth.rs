// SPDX-License-Identifier: GPL-3.0-or-later
//! Bluetooth through BlueZ on the system bus (ADR-0015): the default
//! adapter, the phone among `org.bluez.Device1` objects, the guided pairing
//! flow with an `org.bluez.Agent1` (DisplayYesNo, numeric comparison) and a
//! watcher that keeps a snapshot current. This module never touches rfkill:
//! when BlueZ refuses to power a blocked adapter the flow reports
//! "Bluetooth is blocked (rfkill)".
//!
//! Pure parts (snapshot parsing, phone matching, `BtState`) are at the top
//! and unit-tested; everything with I/O lives in [`BtManager`].

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use tether_i18n::{gettext, gettext_f};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};
use zbus::zvariant::{OwnedObjectPath, OwnedValue};
use zbus::Connection;

/// BlueZ's bus name.
pub const BLUEZ: &str = "org.bluez";
/// Object path of our pairing agent on the system bus.
pub const AGENT_PATH: &str = "/org/tether/BluezAgent";
/// How long discovery looks for the phone.
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(60);
/// Upper bound for `Device1.Pair()` (the user compares codes on both sides).
const PAIR_TIMEOUT: Duration = Duration::from_secs(90);
/// Upper bound for `Device1.Connect()`.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

// ----- pure model ------------------------------------------------------------

/// The default adapter.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Adapter {
    pub path: String,
    pub address: String,
    pub alias: String,
    pub powered: bool,
}

/// A remote device known to BlueZ.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BtDevice {
    pub path: String,
    pub adapter: String,
    pub address: String,
    pub name: String,
    pub alias: String,
    pub paired: bool,
    pub trusted: bool,
    pub connected: bool,
    pub uuids: Vec<String>,
}

/// What BlueZ currently knows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// BlueZ answers on the system bus.
    pub bluez: bool,
    /// Default adapter (first by path), if any.
    pub adapter: Option<Adapter>,
    /// Devices of the default adapter.
    pub devices: Vec<BtDevice>,
}

type Ifaces = HashMap<String, HashMap<String, OwnedValue>>;

fn get_str(p: &HashMap<String, OwnedValue>, k: &str) -> String {
    p.get(k)
        .and_then(|v| v.downcast_ref::<&str>().ok().map(str::to_string))
        .or_else(|| {
            p.get(k)
                .and_then(|v| v.downcast_ref::<zbus::zvariant::ObjectPath<'_>>().ok())
                .map(|o| o.to_string())
        })
        .unwrap_or_default()
}

fn get_bool(p: &HashMap<String, OwnedValue>, k: &str) -> bool {
    p.get(k)
        .and_then(|v| v.downcast_ref::<bool>().ok())
        .unwrap_or(false)
}

fn get_strs(p: &HashMap<String, OwnedValue>, k: &str) -> Vec<String> {
    p.get(k)
        .and_then(|v| v.try_clone().ok())
        .and_then(|v| Vec::<String>::try_from(v).ok())
        .unwrap_or_default()
}

/// Build a snapshot from `GetManagedObjects` output.
pub fn snapshot_from_objects(objects: &HashMap<String, Ifaces>) -> Snapshot {
    let mut adapters: Vec<Adapter> = objects
        .iter()
        .filter_map(|(path, ifaces)| {
            let p = ifaces.get("org.bluez.Adapter1")?;
            Some(Adapter {
                path: path.clone(),
                address: get_str(p, "Address").to_ascii_uppercase(),
                alias: get_str(p, "Alias"),
                powered: get_bool(p, "Powered"),
            })
        })
        .collect();
    adapters.sort_by(|a, b| a.path.cmp(&b.path));
    let adapter = adapters.into_iter().next();
    let mut devices: Vec<BtDevice> = objects
        .iter()
        .filter_map(|(path, ifaces)| {
            let p = ifaces.get("org.bluez.Device1")?;
            Some(BtDevice {
                path: path.clone(),
                adapter: get_str(p, "Adapter"),
                address: get_str(p, "Address").to_ascii_uppercase(),
                name: get_str(p, "Name"),
                alias: get_str(p, "Alias"),
                paired: get_bool(p, "Paired") || get_bool(p, "Bonded"),
                trusted: get_bool(p, "Trusted"),
                connected: get_bool(p, "Connected"),
                uuids: get_strs(p, "UUIDs"),
            })
        })
        .filter(|d| {
            adapter
                .as_ref()
                .is_none_or(|a| d.adapter.is_empty() || d.adapter == a.path)
        })
        .collect();
    devices.sort_by(|a, b| a.path.cmp(&b.path));
    Snapshot {
        bluez: true,
        adapter,
        devices,
    }
}

fn same_name(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    !a.is_empty() && a.eq_ignore_ascii_case(b)
}

/// Find the phone among BlueZ devices. The phone cannot report its own MAC
/// (Android hides it), so: a remembered address first, then a name match
/// (`Name` or `Alias` equal to one of `names`), preferring bonded devices,
/// and only bonded ones when the phone says it is bonded to us.
pub fn match_phone<'a>(
    snap: &'a Snapshot,
    known_address: &str,
    names: &[String],
    bonded_to_peer: bool,
) -> Option<&'a BtDevice> {
    let known = known_address.trim().to_ascii_uppercase();
    if !known.is_empty() {
        if let Some(d) = snap.devices.iter().find(|d| d.address == known) {
            return Some(d);
        }
    }
    let candidates: Vec<&BtDevice> = snap
        .devices
        .iter()
        .filter(|d| {
            names
                .iter()
                .any(|n| same_name(&d.name, n) || same_name(&d.alias, n))
        })
        .collect();
    if let Some(d) = candidates.iter().find(|d| d.paired) {
        return Some(d);
    }
    if bonded_to_peer {
        return None;
    }
    candidates.into_iter().next()
}

/// The phone side of the link as the phone reports it (`BtIdentity`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PeerBt {
    pub name: String,
    pub enabled: bool,
    pub bonded_to_peer: bool,
    pub hfp_connected: bool,
}

/// `BtState` (docs/reference/dbus-api.md): `unavailable`, `off`, `unpaired`,
/// `paired`, `connected`.
pub fn bt_state(snap: &Snapshot, phone: Option<&BtDevice>, peer: Option<&PeerBt>) -> &'static str {
    let Some(adapter) = snap.adapter.as_ref().filter(|_| snap.bluez) else {
        return "unavailable";
    };
    if !adapter.powered {
        return "off";
    }
    match phone {
        Some(d) if d.paired => {
            // ACL up and, when the phone tells us, HFP up too.
            if d.connected && peer.is_none_or(|p| p.hfp_connected) {
                "connected"
            } else {
                "paired"
            }
        }
        _ => "unpaired",
    }
}

/// Our `BtIdentity` towards a phone.
pub fn desktop_identity(snap: &Snapshot, phone: Option<&BtDevice>) -> tether_proto::v1::BtIdentity {
    let a = snap.adapter.clone().unwrap_or_default();
    tether_proto::v1::BtIdentity {
        mac: if a.powered || !a.address.is_empty() {
            a.address
        } else {
            String::new()
        },
        name: a.alias,
        enabled: a.powered,
        bonded_to_peer: phone.is_some_and(|d| d.paired),
        hfp_connected: phone.is_some_and(|d| d.paired && d.connected),
    }
}

/// Whether some rfkill switch blocks Bluetooth (read-only sysfs check).
pub fn rfkill_blocked() -> bool {
    let Ok(dir) = std::fs::read_dir("/sys/class/rfkill") else {
        return false;
    };
    dir.flatten().any(|e| {
        let p = e.path();
        let read = |f: &str| {
            std::fs::read_to_string(p.join(f))
                .map(|s| s.trim().to_string())
                .unwrap_or_default()
        };
        read("type") == "bluetooth" && (read("soft") == "1" || read("hard") == "1")
    })
}

/// Human-readable reason for a failed `Powered = true`.
pub fn power_error_detail(err: &str, rfkill: bool) -> String {
    let lower = err.to_ascii_lowercase();
    if rfkill || lower.contains("rfkill") || lower.contains("blocked") {
        gettext("Bluetooth is blocked (rfkill)")
    } else {
        gettext_f(
            "Cannot power on the Bluetooth adapter: {error}",
            &[("error", &err)],
        )
    }
}

// ----- proxies -----------------------------------------------------------------

#[zbus::proxy(
    interface = "org.bluez.Adapter1",
    default_service = "org.bluez",
    gen_blocking = false
)]
trait Adapter1 {
    #[zbus(property)]
    fn powered(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_powered(&self, on: bool) -> zbus::Result<()>;
    fn start_discovery(&self) -> zbus::Result<()>;
    fn stop_discovery(&self) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.bluez.Device1",
    default_service = "org.bluez",
    gen_blocking = false
)]
trait Device1 {
    fn pair(&self) -> zbus::Result<()>;
    fn cancel_pairing(&self) -> zbus::Result<()>;
    fn connect(&self) -> zbus::Result<()>;
    fn disconnect(&self) -> zbus::Result<()>;
    #[zbus(property)]
    fn set_trusted(&self, on: bool) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.bluez.AgentManager1",
    default_service = "org.bluez",
    default_path = "/org/bluez",
    gen_blocking = false
)]
trait AgentManager1 {
    fn register_agent(
        &self,
        agent: &zbus::zvariant::ObjectPath<'_>,
        capability: &str,
    ) -> zbus::Result<()>;
    fn unregister_agent(&self, agent: &zbus::zvariant::ObjectPath<'_>) -> zbus::Result<()>;
}

// ----- events ------------------------------------------------------------------

/// What the manager tells the daemon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BtEvent {
    /// The snapshot changed (adapter, devices, connections).
    Changed,
    /// Progress of `PairBluetooth` for a Tether device.
    Pairing {
        device_id: String,
        stage: &'static str,
        detail: String,
    },
    /// Pairing succeeded: remember the phone's address.
    Paired { device_id: String, address: String },
}

// ----- agent -------------------------------------------------------------------

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.bluez.Error")]
enum AgentError {
    #[zbus(error)]
    ZBus(zbus::Error),
    Rejected(String),
}

#[derive(Clone, Debug, Default)]
struct Expected {
    device_path: String,
    device_id: String,
}

struct Agent {
    expected: Arc<Mutex<Option<Expected>>>,
    events: mpsc::UnboundedSender<BtEvent>,
}

impl Agent {
    fn expected_for(&self, device: &OwnedObjectPath) -> Option<Expected> {
        self.expected
            .lock()
            .ok()?
            .clone()
            .filter(|e| e.device_path == device.as_str())
    }
}

#[zbus::interface(name = "org.bluez.Agent1")]
impl Agent {
    fn release(&self) {}

    fn request_pin_code(&self, _device: OwnedObjectPath) -> Result<String, AgentError> {
        Err(AgentError::Rejected("PIN pairing is not supported".into()))
    }

    fn display_pin_code(&self, _device: OwnedObjectPath, _pincode: String) {}

    fn request_passkey(&self, _device: OwnedObjectPath) -> Result<u32, AgentError> {
        Err(AgentError::Rejected(
            "passkey entry is not supported".into(),
        ))
    }

    fn display_passkey(&self, _device: OwnedObjectPath, _passkey: u32, _entered: u16) {}

    /// Numeric comparison: show the code (the user compares it on the
    /// phone, which asks for confirmation) and accept for the phone being
    /// paired only.
    fn request_confirmation(
        &self,
        device: OwnedObjectPath,
        passkey: u32,
    ) -> Result<(), AgentError> {
        match self.expected_for(&device) {
            Some(e) => {
                let code = format!("{passkey:06}");
                info!("Bluetooth pairing code received for {}", device.as_str());
                let _ = self.events.send(BtEvent::Pairing {
                    device_id: e.device_id,
                    stage: "confirm",
                    detail: code,
                });
                Ok(())
            }
            None => Err(AgentError::Rejected(
                "not the device Tether is pairing".into(),
            )),
        }
    }

    fn request_authorization(&self, device: OwnedObjectPath) -> Result<(), AgentError> {
        self.expected_for(&device)
            .map(|_| ())
            .ok_or_else(|| AgentError::Rejected("not the device Tether is pairing".into()))
    }

    fn authorize_service(&self, device: OwnedObjectPath, _uuid: String) -> Result<(), AgentError> {
        self.request_authorization(device)
    }

    fn cancel(&self) {}
}

// ----- manager -----------------------------------------------------------------

/// Who to pair with.
#[derive(Clone, Debug, Default)]
pub struct PairTarget {
    /// Tether device id.
    pub device_id: String,
    /// Names the phone may have over Bluetooth (its `BtIdentity.name`, the Tether name).
    pub names: Vec<String>,
    /// Remembered BlueZ address, if any.
    pub known_address: String,
}

/// BlueZ client.
pub struct BtManager {
    conn: Option<Connection>,
    snap: Mutex<Snapshot>,
    events: mpsc::UnboundedSender<BtEvent>,
    expected: Arc<Mutex<Option<Expected>>>,
    pairing: AtomicBool,
}

impl BtManager {
    /// A manager for a machine without BlueZ (tests, no system bus).
    pub fn unavailable(events: mpsc::UnboundedSender<BtEvent>) -> Arc<Self> {
        Arc::new(Self {
            conn: None,
            snap: Mutex::new(Snapshot::default()),
            events,
            expected: Arc::new(Mutex::new(None)),
            pairing: AtomicBool::new(false),
        })
    }

    /// Connect to the system bus; when BlueZ is present, export the agent,
    /// read the objects and watch for changes.
    pub async fn start(events: mpsc::UnboundedSender<BtEvent>) -> Arc<Self> {
        let conn = match Connection::system().await {
            Ok(c) => c,
            Err(e) => {
                info!("Bluetooth unavailable (no system bus: {e})");
                return Self::unavailable(events);
            }
        };
        if !bluez_present(&conn).await {
            info!("Bluetooth unavailable (org.bluez is not on the system bus)");
            return Self::unavailable(events);
        }
        let expected = Arc::new(Mutex::new(None));
        let agent = Agent {
            expected: expected.clone(),
            events: events.clone(),
        };
        if let Err(e) = conn.object_server().at(AGENT_PATH, agent).await {
            warn!("cannot export the Bluetooth agent: {e}");
        }
        let me = Arc::new(Self {
            conn: Some(conn),
            snap: Mutex::new(Snapshot {
                bluez: true,
                ..Default::default()
            }),
            events,
            expected,
            pairing: AtomicBool::new(false),
        });
        me.refresh().await;
        let s = me.snapshot();
        info!(
            "Bluetooth: adapter {} powered={} ({} known devices)",
            s.adapter
                .as_ref()
                .map(|a| a.address.as_str())
                .unwrap_or("none"),
            s.adapter.as_ref().is_some_and(|a| a.powered),
            s.devices.len()
        );
        tokio::spawn(me.clone().watch());
        me
    }

    /// Whether BlueZ is on the system bus (decides the `bluetooth` capability).
    pub fn bluez_present(&self) -> bool {
        self.conn.is_some()
    }

    /// Current snapshot.
    pub fn snapshot(&self) -> Snapshot {
        self.snap.lock().map(|s| s.clone()).unwrap_or_default()
    }

    /// Re-read BlueZ's objects; emits [`BtEvent::Changed`] when different.
    pub async fn refresh(&self) {
        let Some(conn) = &self.conn else { return };
        let snap = match managed_objects(conn).await {
            Ok(objs) => snapshot_from_objects(&objs),
            Err(e) => {
                debug!("BlueZ GetManagedObjects: {e}");
                Snapshot {
                    bluez: bluez_present(conn).await,
                    ..Default::default()
                }
            }
        };
        let changed = {
            let mut cur = self.snap.lock().unwrap_or_else(|p| p.into_inner());
            if *cur != snap {
                *cur = snap;
                true
            } else {
                false
            }
        };
        if changed {
            let _ = self.events.send(BtEvent::Changed);
        }
    }

    /// Follow `InterfacesAdded/Removed` and `PropertiesChanged` from BlueZ
    /// (debounced re-read of all objects).
    async fn watch(self: Arc<Self>) {
        let Some(conn) = self.conn.clone() else {
            return;
        };
        let rule = match zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender(BLUEZ)
            .map(|b| b.build())
        {
            Ok(r) => r,
            Err(e) => {
                warn!("BlueZ match rule: {e}");
                return;
            }
        };
        let mut stream = match zbus::MessageStream::for_match_rule(rule, &conn, Some(64)).await {
            Ok(s) => s,
            Err(e) => {
                warn!("cannot watch BlueZ: {e}");
                return;
            }
        };
        // BlueZ restarting changes its unique name; NameOwnerChanged catches that.
        let owner_rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface("org.freedesktop.DBus")
            .and_then(|b| b.member("NameOwnerChanged"))
            .and_then(|b| b.arg(0, BLUEZ))
            .map(|b| b.build());
        let mut owner_stream = match owner_rule {
            Ok(r) => zbus::MessageStream::for_match_rule(r, &conn, Some(8))
                .await
                .ok(),
            Err(_) => None,
        };
        let mut periodic = tokio::time::interval(Duration::from_secs(30));
        loop {
            tokio::select! {
                m = stream.next() => {
                    if m.is_none() { return; }
                }
                Some(_) = async {
                    match owner_stream.as_mut() {
                        Some(s) => s.next().await,
                        None => std::future::pending().await,
                    }
                } => {}
                _ = periodic.tick() => {}
            }
            // Debounce bursts (discovery produces many PropertiesChanged).
            tokio::time::sleep(Duration::from_millis(250)).await;
            while let Ok(Some(_)) =
                tokio::time::timeout(Duration::from_millis(1), stream.next()).await
            {}
            self.refresh().await;
        }
    }

    fn emit(&self, device_id: &str, stage: &'static str, detail: impl Into<String>) {
        let detail = detail.into();
        info!(
            "Bluetooth pairing {}: {stage} {detail}",
            &device_id[..8.min(device_id.len())]
        );
        let _ = self.events.send(BtEvent::Pairing {
            device_id: device_id.to_string(),
            stage,
            detail,
        });
    }

    /// Guided pairing (docs/reference/dbus-api.md `PairBluetooth`). `before_discovery`
    /// runs after the adapter is powered (the daemon sends `BtRequest{PAIR}`
    /// there) and `after_connect` once HFP is up (`BtRequest{CONNECT}`).
    /// Progress is reported as [`BtEvent::Pairing`].
    pub async fn pair<F, G>(
        self: Arc<Self>,
        target: PairTarget,
        before_discovery: F,
        after_connect: G,
    ) where
        F: FnOnce(),
        G: FnOnce(),
    {
        let id = target.device_id.clone();
        if self.pairing.swap(true, Ordering::SeqCst) {
            self.emit(
                &id,
                "failed",
                gettext("A Bluetooth pairing is already in progress"),
            );
            return;
        }
        let res = self
            .pair_inner(&target, before_discovery, after_connect)
            .await;
        if let Ok(mut e) = self.expected.lock() {
            *e = None;
        }
        if let Some(conn) = &self.conn {
            if let Ok(am) = AgentManager1Proxy::new(conn).await {
                if let Ok(p) = zbus::zvariant::ObjectPath::try_from(AGENT_PATH) {
                    let _ = am.unregister_agent(&p).await;
                }
            }
        }
        match res {
            Ok(address) => {
                self.emit(&id, "done", address.clone());
                let _ = self.events.send(BtEvent::Paired {
                    device_id: id,
                    address,
                });
            }
            Err(detail) => self.emit(&id, "failed", detail),
        }
        self.pairing.store(false, Ordering::SeqCst);
        self.refresh().await;
    }

    async fn pair_inner<F, G>(
        &self,
        target: &PairTarget,
        before_discovery: F,
        after_connect: G,
    ) -> Result<String, String>
    where
        F: FnOnce(),
        G: FnOnce(),
    {
        let id = &target.device_id;
        let Some(conn) = self.conn.clone() else {
            return Err(gettext("Bluetooth is not available (BlueZ not running)"));
        };
        self.refresh().await;
        let snap = self.snapshot();
        let Some(adapter) = snap.adapter.clone() else {
            return Err(gettext("No Bluetooth adapter found"));
        };
        let ad = Adapter1Proxy::builder(&conn)
            .path(adapter.path.clone())
            .map_err(|e| e.to_string())?
            .cache_properties(zbus::proxy::CacheProperties::No)
            .build()
            .await
            .map_err(|e| e.to_string())?;

        // 1. Power.
        if !adapter.powered {
            self.emit(id, "powering", "");
            if let Err(e) = ad.set_powered(true).await {
                return Err(power_error_detail(&e.to_string(), rfkill_blocked()));
            }
            let mut on = false;
            for _ in 0..20 {
                if ad.powered().await.unwrap_or(false) {
                    on = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            if !on {
                return Err(power_error_detail(
                    "adapter did not power on",
                    rfkill_blocked(),
                ));
            }
        }
        before_discovery();

        // 2. Find the phone (already known devices first, then discovery).
        self.refresh().await;
        let mut phone = match_phone(
            &self.snapshot(),
            &target.known_address,
            &target.names,
            false,
        )
        .cloned();
        let mut discovering = false;
        if phone.as_ref().is_none_or(|d| !d.paired) {
            self.emit(id, "discovering", "");
            if let Err(e) = ad.start_discovery().await {
                debug!("StartDiscovery: {e}");
            } else {
                discovering = true;
            }
            let deadline = tokio::time::Instant::now() + DISCOVERY_TIMEOUT;
            while phone.is_none() && tokio::time::Instant::now() < deadline {
                tokio::time::sleep(Duration::from_secs(1)).await;
                self.refresh().await;
                phone = match_phone(
                    &self.snapshot(),
                    &target.known_address,
                    &target.names,
                    false,
                )
                .cloned();
            }
        }
        let stop_discovery = || async {
            if discovering {
                let _ = ad.stop_discovery().await;
            }
        };
        let Some(phone) = phone else {
            stop_discovery().await;
            let names = format!("{:?}", target.names);
            // Translators: {names} is a list of the Bluetooth names the phone may have.
            return Err(gettext_f(
                "Phone not found over Bluetooth (looked for {names}); make it discoverable and retry",
                &[("names", &names)],
            ));
        };
        let dev = Device1Proxy::builder(&conn)
            .path(phone.path.clone())
            .map_err(|e| e.to_string())?
            .build()
            .await
            .map_err(|e| e.to_string())?;

        // 3. Pair with our agent (numeric comparison).
        if !phone.paired {
            self.emit(id, "pairing", phone.address.clone());
            if let Ok(mut e) = self.expected.lock() {
                *e = Some(Expected {
                    device_path: phone.path.clone(),
                    device_id: id.clone(),
                });
            }
            let am = AgentManager1Proxy::new(&conn)
                .await
                .map_err(|e| e.to_string())?;
            let agent_path =
                zbus::zvariant::ObjectPath::try_from(AGENT_PATH).map_err(|e| e.to_string())?;
            if let Err(e) = am.register_agent(&agent_path, "DisplayYesNo").await {
                debug!("RegisterAgent: {e}");
            }
            stop_discovery().await;
            match tokio::time::timeout(PAIR_TIMEOUT, dev.pair()).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) if e.to_string().contains("AlreadyExists") => {}
                Ok(Err(e)) => {
                    return Err(gettext_f(
                        "Pairing failed: {error}",
                        &[("error", &short_err(&e))],
                    ))
                }
                Err(_) => {
                    let _ = dev.cancel_pairing().await;
                    return Err(gettext("Pairing timed out"));
                }
            }
        } else {
            stop_discovery().await;
        }
        if let Err(e) = dev.set_trusted(true).await {
            debug!("Trusted = true: {e}");
        }

        // 4. Connect (HFP and whatever else the phone offers).
        self.emit(id, "connecting", phone.address.clone());
        match tokio::time::timeout(CONNECT_TIMEOUT, dev.connect()).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => warn!("Bluetooth Connect to {}: {}", phone.address, short_err(&e)),
            Err(_) => warn!("Bluetooth Connect to {} timed out", phone.address),
        }
        after_connect();
        Ok(phone.address)
    }

    /// `Device1.Connect()` on the phone.
    pub async fn connect_device(&self, path: &str) -> anyhow::Result<()> {
        let conn = self
            .conn
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!(gettext("Bluetooth is not available")))?;
        let dev = Device1Proxy::builder(conn)
            .path(path.to_string())?
            .build()
            .await?;
        tokio::time::timeout(CONNECT_TIMEOUT, dev.connect())
            .await
            .map_err(|_| anyhow::anyhow!(gettext("Bluetooth connect timed out")))?
            .map_err(|e| {
                anyhow::anyhow!(gettext_f(
                    "Bluetooth connect failed: {error}",
                    &[("error", &short_err(&e))],
                ))
            })?;
        Ok(())
    }

    /// `Device1.Disconnect()` on the phone.
    pub async fn disconnect_device(&self, path: &str) -> anyhow::Result<()> {
        let conn = self
            .conn
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!(gettext("Bluetooth is not available")))?;
        let dev = Device1Proxy::builder(conn)
            .path(path.to_string())?
            .build()
            .await?;
        dev.disconnect().await.map_err(|e| {
            anyhow::anyhow!(gettext_f(
                "Bluetooth disconnect failed: {error}",
                &[("error", &short_err(&e))],
            ))
        })?;
        Ok(())
    }
}

fn short_err(e: &zbus::Error) -> String {
    match e {
        zbus::Error::MethodError(name, Some(msg), _) => format!("{msg} ({name})"),
        zbus::Error::MethodError(name, None, _) => name.to_string(),
        other => other.to_string(),
    }
}

/// `org.bluez` owns or can activate its name on `conn`.
pub async fn bluez_present(conn: &Connection) -> bool {
    let Ok(dbus) = zbus::fdo::DBusProxy::new(conn).await else {
        return false;
    };
    let Ok(name) = zbus::names::BusName::try_from(BLUEZ) else {
        return false;
    };
    if dbus.name_has_owner(name).await.unwrap_or(false) {
        return true;
    }
    dbus.list_activatable_names()
        .await
        .map(|v| v.iter().any(|n| n.as_str() == BLUEZ))
        .unwrap_or(false)
}

async fn managed_objects(conn: &Connection) -> anyhow::Result<HashMap<String, Ifaces>> {
    let om = zbus::fdo::ObjectManagerProxy::builder(conn)
        .destination(BLUEZ)?
        .path("/")?
        .build()
        .await?;
    let objs = om.get_managed_objects().await?;
    Ok(objs
        .into_iter()
        .map(|(path, ifaces)| {
            (
                path.to_string(),
                ifaces
                    .into_iter()
                    .map(|(i, props)| (i.to_string(), props))
                    .collect(),
            )
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(path: &str, addr: &str, name: &str, paired: bool, connected: bool) -> BtDevice {
        BtDevice {
            path: path.into(),
            adapter: "/org/bluez/hci0".into(),
            address: addr.into(),
            name: name.into(),
            alias: name.into(),
            paired,
            trusted: paired,
            connected,
            uuids: vec![],
        }
    }

    fn snap(powered: bool, devices: Vec<BtDevice>) -> Snapshot {
        Snapshot {
            bluez: true,
            adapter: Some(Adapter {
                path: "/org/bluez/hci0".into(),
                address: "00:11:22:33:44:55".into(),
                alias: "desk".into(),
                powered,
            }),
            devices,
        }
    }

    #[test]
    fn parses_managed_objects() {
        let mut objs: HashMap<String, Ifaces> = HashMap::new();
        let ov = |v: zbus::zvariant::Value<'_>| OwnedValue::try_from(v).unwrap();
        let mut ad = HashMap::new();
        ad.insert("Address".to_string(), ov("00:11:22:33:44:55".into()));
        ad.insert("Alias".to_string(), ov("desk".into()));
        ad.insert("Powered".to_string(), ov(false.into()));
        objs.insert(
            "/org/bluez/hci0".into(),
            [("org.bluez.Adapter1".to_string(), ad)]
                .into_iter()
                .collect(),
        );
        let mut d = HashMap::new();
        d.insert("Address".to_string(), ov("aa:bb:cc:dd:ee:ff".into()));
        d.insert("Name".to_string(), ov("Galaxy A55".into()));
        d.insert("Alias".to_string(), ov("Galaxy A55".into()));
        d.insert("Paired".to_string(), ov(true.into()));
        d.insert("Connected".to_string(), ov(false.into()));
        d.insert(
            "Adapter".to_string(),
            ov(zbus::zvariant::ObjectPath::try_from("/org/bluez/hci0")
                .unwrap()
                .into()),
        );
        d.insert(
            "UUIDs".to_string(),
            ov(vec!["0000111f-0000-1000-8000-00805f9b34fb".to_string()].into()),
        );
        objs.insert(
            "/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF".into(),
            [("org.bluez.Device1".to_string(), d)].into_iter().collect(),
        );
        let s = snapshot_from_objects(&objs);
        let a = s.adapter.as_ref().unwrap();
        assert_eq!(a.address, "00:11:22:33:44:55");
        assert!(!a.powered);
        assert_eq!(s.devices.len(), 1);
        let d = &s.devices[0];
        assert_eq!(d.address, "AA:BB:CC:DD:EE:FF");
        assert_eq!(d.adapter, "/org/bluez/hci0");
        assert!(d.paired && !d.connected);
        assert_eq!(d.uuids.len(), 1);
        assert_eq!(bt_state(&s, Some(d), None), "off");
    }

    #[test]
    fn matching_by_address_then_name() {
        let s = snap(
            true,
            vec![
                dev("/a", "AA:AA:AA:AA:AA:AA", "Galaxy A55", false, false),
                dev("/b", "BB:BB:BB:BB:BB:BB", "galaxy a55", true, false),
                dev("/c", "CC:CC:CC:CC:CC:CC", "Headphones", true, true),
            ],
        );
        let names = vec!["Galaxy A55".to_string()];
        // Remembered address wins.
        assert_eq!(
            match_phone(&s, "cc:cc:cc:cc:cc:cc", &names, false).map(|d| d.path.as_str()),
            Some("/c")
        );
        // Name match prefers the bonded one.
        assert_eq!(
            match_phone(&s, "", &names, false).map(|d| d.path.as_str()),
            Some("/b")
        );
        // Only an unbonded candidate: fine unless the phone says it is bonded.
        let s2 = snap(
            true,
            vec![dev("/a", "AA:AA:AA:AA:AA:AA", "Galaxy A55", false, false)],
        );
        assert!(match_phone(&s2, "", &names, false).is_some());
        assert!(match_phone(&s2, "", &names, true).is_none());
        assert!(match_phone(&s2, "", &["Pixel".into()], false).is_none());
        assert!(match_phone(&s2, "", &["".into()], false).is_none());
    }

    #[test]
    fn states() {
        assert_eq!(bt_state(&Snapshot::default(), None, None), "unavailable");
        let no_adapter = Snapshot {
            bluez: true,
            ..Default::default()
        };
        assert_eq!(bt_state(&no_adapter, None, None), "unavailable");
        assert_eq!(bt_state(&snap(false, vec![]), None, None), "off");
        assert_eq!(bt_state(&snap(true, vec![]), None, None), "unpaired");
        let unpaired = dev("/a", "A", "P", false, false);
        assert_eq!(
            bt_state(&snap(true, vec![]), Some(&unpaired), None),
            "unpaired"
        );
        let paired = dev("/a", "A", "P", true, false);
        assert_eq!(bt_state(&snap(true, vec![]), Some(&paired), None), "paired");
        let conn = dev("/a", "A", "P", true, true);
        assert_eq!(
            bt_state(&snap(true, vec![]), Some(&conn), None),
            "connected"
        );
        let peer_no_hfp = PeerBt {
            hfp_connected: false,
            ..Default::default()
        };
        assert_eq!(
            bt_state(&snap(true, vec![]), Some(&conn), Some(&peer_no_hfp)),
            "paired"
        );
    }

    #[test]
    fn identity_and_power_errors() {
        let conn = dev("/a", "A", "P", true, true);
        let id = desktop_identity(&snap(true, vec![]), Some(&conn));
        assert_eq!(id.mac, "00:11:22:33:44:55");
        assert!(id.enabled && id.bonded_to_peer && id.hfp_connected);
        let id = desktop_identity(&Snapshot::default(), None);
        assert!(id.mac.is_empty() && !id.enabled && !id.bonded_to_peer);
        assert_eq!(
            power_error_detail("org.bluez.Error.Failed: Blocked through rfkill", false),
            "Bluetooth is blocked (rfkill)"
        );
        assert_eq!(
            power_error_detail("whatever", true),
            "Bluetooth is blocked (rfkill)"
        );
        assert!(power_error_detail("busy", false).starts_with("Cannot power on"));
    }
}
