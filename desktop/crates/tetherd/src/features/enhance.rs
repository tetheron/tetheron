// SPDX-License-Identifier: GPL-3.0-or-later
//! Enhanced tier (Milestone 4.1; ADR-0007, ADR-0016, ADR-0017): adb servers
//! and device tracking, Wireless debugging pairing and reconnecting, linking
//! an adb device to a paired phone, the per-device `EnhancedState` machine
//! and the shell helper's features (mirror, grants, screen power, clipboard).

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tether_core::discovery::avahi::{browse_service, resolve_instance, ServiceEvent};
use tether_i18n::{gettext, gettext_f};
use tether_proto::v1::{self as pb};
use tokio::sync::{mpsc, Notify};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};
use zbus::OwnedVariant;

use super::{device_props_changed, device_signal, lock, DeviceState, Features};
use crate::adb::{
    self, hw_serial_from_instance, AdbBackend, ConnectOutcome, DeviceEntry, PairOutcome, RealAdb,
    ServerKind, Transport,
};
use crate::dbus::dicts::{put, Dict};
use crate::shell::{random_hex, Helper, HelperError, HelperEvent, HelperOptions};

/// Wireless debugging pairing service (only while a pairing dialog is open).
pub const PAIRING_SERVICE: &str = "_adb-tls-pairing._tcp";
/// Wireless debugging connect service (while Wireless debugging is on).
pub const CONNECT_SERVICE: &str = "_adb-tls-connect._tcp";
/// Shell-only receiver in the app that echoes a link token as `AdbLink`.
pub const LINK_RECEIVER: &str = "org.tether.android/.enhance.AdbLinkReceiver";

/// Error of an enhanced-tier D-Bus method.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnhanceError {
    /// The helper (or adb) is not in the state the call needs.
    NotReady(String),
    /// The phone, helper or this computer lacks the feature.
    NotSupported(String),
    /// A malformed argument.
    InvalidArgs(String),
    /// Anything else.
    Failed(String),
}

impl std::fmt::Display for EnhanceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EnhanceError::NotReady(s)
            | EnhanceError::NotSupported(s)
            | EnhanceError::InvalidArgs(s)
            | EnhanceError::Failed(s) => write!(f, "{s}"),
        }
    }
}

impl From<HelperError> for EnhanceError {
    fn from(e: HelperError) -> Self {
        match e {
            HelperError::NotReady => EnhanceError::NotReady(e.to_string()),
            HelperError::Timeout => EnhanceError::Failed(e.to_string()),
            HelperError::Refused(code) if code.starts_with("unsupported") => {
                EnhanceError::NotSupported(code)
            }
            HelperError::Refused(code) if code.starts_with("bad_request") => {
                EnhanceError::InvalidArgs(code)
            }
            HelperError::Refused(code) => EnhanceError::Failed(code),
        }
    }
}

type EResult<T> = Result<T, EnhanceError>;

// ----- daemon-wide state ---------------------------------------------------------------

/// One adb server we talk to.
pub struct Server {
    /// Private or shared.
    pub kind: ServerKind,
    /// Runner bound to that server.
    pub adb: Arc<RealAdb>,
    /// Whether the daemon may start this server itself (the user's own
    /// server is only started when USB set-up asks for it).
    start: AtomicBool,
    /// Wakes the tracker out of its retry sleep.
    kick: Notify,
}

struct PendingLink {
    kind: ServerKind,
    serial: String,
    hw_serial: String,
}

struct PairingSession {
    name: String,
    cancel: CancellationToken,
    code_tx: mpsc::UnboundedSender<String>,
}

#[derive(Default)]
struct Inner {
    binary: Option<PathBuf>,
    version: Option<(u32, u32, u32)>,
    servers: Vec<Arc<Server>>,
    /// Latest device list per server (`None` = server not reachable).
    devices: HashMap<ServerKind, Vec<DeviceEntry>>,
    up: HashSet<ServerKind>,
    /// Connect services currently advertised: instance name -> address.
    connect_services: HashMap<String, (IpAddr, u16)>,
    /// Hardware serial of network transports, by (server, adb serial).
    hw_serials: HashMap<(ServerKind, String), String>,
    /// Lookups of `ro.serialno` in flight.
    resolving: HashSet<(ServerKind, String)>,
    /// Hardware serials whose Wireless debugging refused our key.
    auth_failed: HashSet<String>,
    /// Link tokens sent through adb and not echoed yet.
    pending_links: HashMap<String, PendingLink>,
    /// Echoed tokens: token -> Tether device id.
    linked_tokens: HashMap<String, String>,
    pairing: Option<PairingSession>,
}

/// Daemon-wide enhanced tier state.
pub struct Enhance {
    inner: Mutex<Inner>,
    /// Notified whenever device lists, services or links change.
    changed: Notify,
    connect_lock: tokio::sync::Mutex<()>,
    helper_opts: HelperOptions,
}

impl Default for Enhance {
    fn default() -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            changed: Notify::new(),
            connect_lock: tokio::sync::Mutex::new(()),
            helper_opts: HelperOptions::default(),
        }
    }
}

/// `missing`, `too_old` or `ready`.
fn adb_state_of(binary: bool, version: Option<(u32, u32, u32)>) -> &'static str {
    match version {
        _ if !binary => "missing",
        Some(v) if v >= adb::MIN_VERSION => "ready",
        Some(_) => "too_old",
        // A binary that prints no version is not something we can drive.
        None => "missing",
    }
}

impl Enhance {
    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        lock(&self.inner)
    }

    /// `AdbState`.
    pub fn adb_state(&self) -> &'static str {
        let inner = self.inner();
        adb_state_of(inner.binary.is_some(), inner.version)
    }

    /// `AdbVersion`.
    pub fn adb_version(&self) -> String {
        self.inner()
            .version
            .map(adb::version_string)
            .unwrap_or_default()
    }

    fn server(&self, kind: ServerKind) -> Option<Arc<Server>> {
        self.inner()
            .servers
            .iter()
            .find(|s| s.kind == kind)
            .cloned()
    }

    /// The server network transports are connected on.
    fn wifi_server(&self) -> Option<Arc<Server>> {
        self.server(ServerKind::Private)
            .or_else(|| self.server(ServerKind::Shared))
    }

    /// Every device of every reachable server.
    fn all_devices(&self) -> Vec<(ServerKind, DeviceEntry)> {
        let inner = self.inner();
        let mut out = Vec::new();
        for s in &inner.servers {
            if let Some(list) = inner.devices.get(&s.kind) {
                out.extend(list.iter().cloned().map(|d| (s.kind, d)));
            }
        }
        out
    }

    /// Hardware serial of an adb device, if known.
    fn hw_serial(&self, kind: ServerKind, entry: &DeviceEntry) -> Option<String> {
        hw_serial_in(&self.inner(), kind, entry)
    }
}

fn hw_serial_in(inner: &Inner, kind: ServerKind, entry: &DeviceEntry) -> Option<String> {
    match entry.transport() {
        Transport::Usb => Some(entry.serial.clone()),
        Transport::Wifi => hw_serial_from_instance(&entry.serial)
            .or_else(|| inner.hw_serials.get(&(kind, entry.serial.clone())).cloned())
            .or_else(|| {
                inner
                    .connect_services
                    .iter()
                    .find(|(_, (ip, port))| socket_string(*ip, *port) == entry.serial)
                    .and_then(|(name, _)| hw_serial_from_instance(name))
            }),
    }
}

/// `ip:port` as adb prints it (`[v6]:port`).
fn socket_string(ip: IpAddr, port: u16) -> String {
    std::net::SocketAddr::new(ip, port).to_string()
}

// ----- per-device state ------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Default)]
enum Phase {
    #[default]
    Starting,
    Ready,
    Error(String),
}

/// What the D-Bus properties currently say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Published {
    /// `EnhancedState`.
    pub state: &'static str,
    /// `EnhancedDetail`.
    pub detail: String,
    /// `EnhancedAbilities`.
    pub abilities: Vec<String>,
    /// `AdbTransport`.
    pub transport: &'static str,
    /// `AdbSerial`.
    pub serial: String,
    /// `CanRearmAdb`.
    pub can_rearm: bool,
}

/// Enhanced tier state of one device.
#[derive(Default)]
pub struct EnhanceState {
    /// Last values announced over D-Bus (`None` before the first refresh).
    pub published: Option<Published>,
    /// Last `AdbWifiState` of this session.
    pub wifi: Option<pb::AdbWifiState>,
    helper: Option<Arc<Helper>>,
    helper_key: Option<(ServerKind, String)>,
    helper_gen: u64,
    phase: Phase,
    rearm_tried: bool,
    clipboard_watch: bool,
    /// Last text sent to the phone's clipboard (echo suppression).
    pub last_to_phone: String,
}

/// What should be happening for a linked device.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Desired {
    Idle {
        state: &'static str,
        detail: String,
        transport: &'static str,
    },
    Run {
        kind: ServerKind,
        serial: String,
        transport: Transport,
    },
}

/// Inputs of [`desired`], gathered under the locks.
struct Situation<'a> {
    adb_state: &'static str,
    adb_version: String,
    linked_serial: &'a str,
    /// adb devices whose hardware serial is the linked one.
    candidates: &'a [(ServerKind, DeviceEntry)],
    tether_up: bool,
    wifi: Option<&'a pb::AdbWifiState>,
    auth_failed: bool,
}

/// The `EnhancedState` decision (docs/reference/dbus-api.md), without the helper's own phase.
fn desired(s: &Situation<'_>) -> Desired {
    let idle = |state: &'static str, detail: &str, transport: &'static str| Desired::Idle {
        state,
        detail: detail.to_string(),
        transport,
    };
    match s.adb_state {
        "ready" => {}
        "too_old" => {
            return idle(
                "unavailable",
                // Translators: {version} is a version number such as 33.0.3; "adb" is the name of a program.
                &gettext_f(
                    "adb {version} is too old; version 34.0.0 or newer is needed",
                    &[("version", &s.adb_version)],
                ),
                "",
            );
        }
        _ => {
            return idle(
                "unavailable",
                &gettext("adb is not installed on this computer"),
                "",
            )
        }
    }
    if s.linked_serial.is_empty() {
        return idle("not_set_up", "", "");
    }
    // USB first; Wi-Fi only carries the helper when no cable is attached.
    let pick = |t: Transport| {
        s.candidates
            .iter()
            .find(|(_, d)| d.authorised() && d.transport() == t)
    };
    if let Some((kind, d)) = pick(Transport::Usb).or_else(|| pick(Transport::Wifi)) {
        if !s.tether_up {
            return idle(
                "offline",
                &gettext("The phone is not connected to Tetheron"),
                d.transport().as_str(),
            );
        }
        return Desired::Run {
            kind: *kind,
            serial: d.serial.clone(),
            transport: d.transport(),
        };
    }
    if let Some((_, d)) = s.candidates.iter().find(|(_, d)| d.state == "unauthorized") {
        let detail = match d.transport() {
            Transport::Usb => gettext("Allow USB debugging in the prompt on the phone"),
            Transport::Wifi => gettext(
                "The phone no longer accepts this computer for Wireless debugging; pair again",
            ),
        };
        return idle("unauthorized", &detail, d.transport().as_str());
    }
    if let Some((_, d)) = s
        .candidates
        .iter()
        .find(|(_, d)| d.state == "no permissions")
    {
        return idle(
            "error",
            &gettext(
                "No permission to open the phone's USB device (udev rules for adb are missing)",
            ),
            d.transport().as_str(),
        );
    }
    if let Some((_, d)) = s.candidates.first() {
        return idle(
            "offline",
            // Translators: {state} is a word of the adb program, such as offline or recovery.
            &gettext_f("adb reports the phone as {state}", &[("state", &d.state)]),
            d.transport().as_str(),
        );
    }
    if s.auth_failed {
        return idle(
            "unauthorized",
            &gettext(
                "The phone no longer accepts this computer for Wireless debugging; pair again",
            ),
            "wifi",
        );
    }
    match s.wifi {
        Some(w) if !w.wireless_debugging => {
            let detail = if !w.developer_options {
                gettext("Developer options are switched off on the phone")
            } else if w.can_change {
                gettext("Wireless debugging is off. If it does not stay on, switch it on under Developer options on the phone and choose \"Always allow on this network\"")
            } else {
                gettext("Wireless debugging is off on the phone")
            };
            idle("debugging_off", &detail, "")
        }
        _ => idle(
            "offline",
            &gettext("The phone is not reachable over adb"),
            "",
        ),
    }
}

/// The QR payload Android's "Pair device with QR code" scanner accepts, and
/// its service name: `WIFI:T:ADB;S:studio-<10>;P:<12>;;`, both random parts
/// `[A-Za-z0-9]` so nothing needs escaping.
pub fn pairing_qr() -> (String, String, String) {
    use rand::distributions::{Alphanumeric, DistString};
    let mut rng = rand::rngs::OsRng;
    let name = format!("studio-{}", Alphanumeric.sample_string(&mut rng, 10));
    let password = Alphanumeric.sample_string(&mut rng, 12);
    let payload = format!("WIFI:T:ADB;S:{name};P:{password};;");
    (payload, name, password)
}

/// The pairing service a typed code belongs to: the newest advertised one
/// that is not our own QR service.
fn code_service<'a>(
    services: &'a [(String, IpAddr, u16)],
    qr_name: &str,
) -> Option<&'a (String, IpAddr, u16)> {
    services.iter().rev().find(|(name, _, _)| name != qr_name)
}

pub(crate) fn opt_bool(
    options: &HashMap<String, OwnedVariant>,
    key: &str,
) -> EResult<Option<bool>> {
    match options.get(key) {
        None => Ok(None),
        Some(v) => bool::try_from(v)
            .map(Some)
            .map_err(|_| EnhanceError::InvalidArgs(format!("option {key} must be a boolean"))),
    }
}

fn opt_u32(options: &HashMap<String, OwnedVariant>, key: &str) -> EResult<Option<u32>> {
    let Some(v) = options.get(key) else {
        return Ok(None);
    };
    let n = u32::try_from(v)
        .ok()
        .or_else(|| i32::try_from(v).ok().and_then(|n| u32::try_from(n).ok()))
        .or_else(|| u64::try_from(v).ok().and_then(|n| u32::try_from(n).ok()))
        .or_else(|| i64::try_from(v).ok().and_then(|n| u32::try_from(n).ok()));
    n.map(Some)
        .ok_or_else(|| EnhanceError::InvalidArgs(format!("option {key} must be a uint32")))
}

pub(crate) fn opt_str(
    options: &HashMap<String, OwnedVariant>,
    key: &str,
) -> EResult<Option<String>> {
    match options.get(key) {
        None => Ok(None),
        Some(v) => <&str>::try_from(v)
            .map(|s| Some(s.to_string()))
            .map_err(|_| EnhanceError::InvalidArgs(format!("option {key} must be a string"))),
    }
}

/// Default size of an app's virtual display (docs/reference/dbus-api.md).
pub const APP_DISPLAY_WIDTH: u32 = 1080;
/// See [`APP_DISPLAY_WIDTH`].
pub const APP_DISPLAY_HEIGHT: u32 = 1920;

/// `MirrorStart` from the `StartMirror` options.
fn mirror_start_from(options: &HashMap<String, OwnedVariant>) -> EResult<pb::MirrorStart> {
    let codec = match opt_str(options, "codec")?.as_deref() {
        None | Some("") | Some("h264") => pb::VideoCodec::H264,
        Some("h265") => pb::VideoCodec::H265,
        Some("av1") => pb::VideoCodec::Av1,
        Some(other) => {
            return Err(EnhanceError::InvalidArgs(format!(
                "unknown codec {other:?}"
            )))
        }
    };
    // An app in its own virtual display (M4.2).
    let app = opt_str(options, "app")?.filter(|a| !a.trim().is_empty());
    let size = (
        opt_u32(options, "width")?,
        opt_u32(options, "height")?,
        opt_u32(options, "dpi")?,
    );
    let new_display = match (&app, size) {
        (Some(_), (w, h, dpi)) => Some(pb::NewDisplay {
            width: w.filter(|v| *v > 0).unwrap_or(APP_DISPLAY_WIDTH),
            height: h.filter(|v| *v > 0).unwrap_or(APP_DISPLAY_HEIGHT),
            dpi: dpi.unwrap_or(0),
        }),
        (None, (None, None, None)) => None,
        (None, _) => {
            return Err(EnhanceError::InvalidArgs(
                "width, height and dpi need the app option".into(),
            ))
        }
    };
    let screen_off = opt_bool(options, "screen_off")?.unwrap_or(false) && new_display.is_none();
    Ok(pb::MirrorStart {
        new_display,
        start_package: app.map(|a| a.trim().to_string()).unwrap_or_default(),
        codec: codec as i32,
        bitrate: opt_u32(options, "bitrate")?.unwrap_or(0),
        max_fps: opt_u32(options, "max_fps")?.unwrap_or(0),
        max_size: opt_u32(options, "max_size")?.unwrap_or(0),
        // Ignored for app mirrors (docs/reference/dbus-api.md).
        screen_off,
        show_touches: opt_bool(options, "show_touches")?.unwrap_or(false),
        stay_awake: opt_bool(options, "stay_awake")?.unwrap_or(true),
        ..Default::default()
    })
}

/// `MirrorConfigure` from the `ConfigureMirror` options.
fn mirror_configure_from(
    id: &str,
    options: &HashMap<String, OwnedVariant>,
) -> EResult<pb::MirrorConfigure> {
    let screen_off = opt_bool(options, "screen_off")?;
    let resize = match (opt_u32(options, "width")?, opt_u32(options, "height")?) {
        (None, None) => None,
        (Some(width), Some(height)) if width > 0 && height > 0 => Some(pb::NewDisplay {
            width,
            height,
            dpi: 0,
        }),
        _ => {
            return Err(EnhanceError::InvalidArgs(
                "a resize needs both width and height".into(),
            ))
        }
    };
    Ok(pb::MirrorConfigure {
        mirror_id: id.to_string(),
        bitrate: opt_u32(options, "bitrate")?.unwrap_or(0),
        max_size: opt_u32(options, "max_size")?.unwrap_or(0),
        has_screen_off: screen_off.is_some(),
        screen_off: screen_off.unwrap_or(false),
        resize,
        request_keyframe: opt_bool(options, "request_keyframe")?.unwrap_or(false),
    })
}

impl Features {
    // ----- start-up and shutdown -------------------------------------------------------

    /// Locate adb, check its version and, when usable, start the servers'
    /// trackers and the Wireless debugging browser. Called once at start,
    /// before the D-Bus objects are exported.
    pub async fn enhance_init(self: &Arc<Self>) {
        let cfg = self.ctx.config.get();
        let Some(binary) = adb::find_binary(&cfg.adb_path) else {
            if cfg.adb_path.trim().is_empty() {
                info!("enhanced tier unavailable: no adb on PATH");
            } else {
                warn!(
                    "enhanced tier unavailable: adb_path {:?} is not an executable",
                    cfg.adb_path
                );
            }
            return;
        };
        let version = adb::probe_version(&binary).await;
        {
            let mut inner = self.enhance.inner();
            inner.binary = Some(binary.clone());
            inner.version = version;
        }
        match self.enhance.adb_state() {
            "ready" => {}
            state => {
                warn!(
                    "enhanced tier unavailable: {} is {state} (version {})",
                    binary.display(),
                    self.enhance.adb_version()
                );
                return;
            }
        }
        let private = cfg.adb_server != "shared";
        if !matches!(cfg.adb_server.as_str(), "private" | "shared") {
            warn!("unknown adb_server {:?}; using private", cfg.adb_server);
        }
        let mut servers = Vec::new();
        if private {
            let port = std::env::var("TETHER_ADB_PORT")
                .ok()
                .and_then(|p| p.parse().ok())
                .unwrap_or(cfg.adb_server_port);
            let home = self.ctx.paths.data_dir.join("adb");
            servers.push(Arc::new(Server {
                kind: ServerKind::Private,
                adb: Arc::new(RealAdb::new(adb::AdbEnv::private(&binary, &home, port))),
                start: AtomicBool::new(true),
                kick: Notify::new(),
            }));
        }
        // The user's server owns USB. In private mode it is only watched,
        // and started when a cable link exists or USB set-up asks for it.
        let usb_linked = cfg
            .devices
            .values()
            .any(|d| !d.adb_serial.trim().is_empty());
        servers.push(Arc::new(Server {
            kind: ServerKind::Shared,
            adb: Arc::new(RealAdb::new(adb::AdbEnv::shared(&binary))),
            start: AtomicBool::new(!private || usb_linked),
            kick: Notify::new(),
        }));
        info!(
            "adb {} at {} ({} server{})",
            self.enhance.adb_version(),
            binary.display(),
            if private { "private" } else { "shared" },
            if private {
                format!(", port {}", servers[0].adb.env.port)
            } else {
                String::new()
            }
        );
        self.enhance.inner().servers = servers.clone();
        for s in servers {
            tokio::spawn(self.clone().enhance_track(s));
        }
        tokio::spawn(self.clone().enhance_browse_connect());
        let me = self.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(20));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                me.enhance_reconnect_tick().await;
            }
        });
    }

    /// Stop every helper and our private adb server (daemon exit).
    pub async fn enhance_shutdown(&self) {
        let devices: Vec<Arc<DeviceState>> = lock(&self.devices).values().cloned().collect();
        for dev in devices {
            let helper = lock(&dev.enhance).helper.take();
            if let Some(h) = helper {
                h.stop();
            }
        }
        if let Some(s) = self.enhance.server(ServerKind::Private) {
            // Give the helpers' tunnels a moment to be removed.
            tokio::time::sleep(Duration::from_millis(200)).await;
            s.adb.kill_server().await;
        }
    }

    // ----- device tracking ---------------------------------------------------------------

    async fn enhance_track(self: Arc<Self>, server: Arc<Server>) {
        let kind = server.kind;
        let mut delay = Duration::from_secs(2);
        loop {
            let may_start = server.start.load(Ordering::SeqCst);
            if may_start {
                if let Err(e) = server.adb.start_server().await {
                    warn!("adb start-server ({kind:?}): {e}");
                }
            }
            let (tx, mut rx) = mpsc::unbounded_channel();
            let track = adb::track_devices(server.adb.env.port, move |list| {
                let _ = tx.send(list);
            });
            tokio::pin!(track);
            let result = loop {
                tokio::select! {
                    r = &mut track => break r,
                    Some(list) = rx.recv() => {
                        delay = Duration::from_secs(2);
                        self.enhance_on_devices(kind, Some(list)).await;
                    }
                }
            };
            while let Ok(list) = rx.try_recv() {
                self.enhance_on_devices(kind, Some(list)).await;
            }
            match result {
                Err(e) if e.kind() == std::io::ErrorKind::Unsupported => {
                    warn!("adb ({kind:?}): {e}; polling `adb devices -l` instead");
                    loop {
                        match server.adb.devices().await {
                            Ok(list) => self.enhance_on_devices(kind, Some(list)).await,
                            Err(e) => {
                                debug!("adb devices ({kind:?}): {e}");
                                self.enhance_on_devices(kind, None).await;
                            }
                        }
                        tokio::time::sleep(Duration::from_secs(3)).await;
                    }
                }
                Err(e) => debug!("adb device tracking ({kind:?}): {e}"),
                Ok(()) => debug!("adb device tracking ({kind:?}) ended"),
            }
            self.enhance_on_devices(kind, None).await;
            let wait = if may_start {
                delay
            } else {
                Duration::from_secs(5)
            };
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = server.kick.notified() => {}
            }
            delay = (delay * 2).min(Duration::from_secs(30));
        }
    }

    /// A new device list of one server (`None` = the server is gone).
    async fn enhance_on_devices(
        self: &Arc<Self>,
        kind: ServerKind,
        list: Option<Vec<DeviceEntry>>,
    ) {
        let mut unresolved = Vec::new();
        {
            let mut inner = self.enhance.inner();
            let up = list.is_some();
            let list = list.unwrap_or_default();
            let was_up = inner.up.contains(&kind);
            if up {
                inner.up.insert(kind);
            } else {
                inner.up.remove(&kind);
            }
            if inner.devices.get(&kind) == Some(&list) && was_up == up {
                return;
            }
            info!(
                "adb devices ({kind:?}{}): {}",
                if up { "" } else { ", server not running" },
                if list.is_empty() {
                    "none".to_string()
                } else {
                    list.iter()
                        .map(|d| format!("{} {}", d.serial, d.state))
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            );
            for d in &list {
                if d.authorised() && hw_serial_in(&inner, kind, d).is_none() {
                    let key = (kind, d.serial.clone());
                    if inner.resolving.insert(key) {
                        unresolved.push(d.serial.clone());
                    }
                }
            }
            // Forget lookups of transports that are gone.
            let serials: HashSet<&str> = list.iter().map(|d| d.serial.as_str()).collect();
            inner
                .hw_serials
                .retain(|(k, s), _| *k != kind || serials.contains(s.as_str()));
            inner.devices.insert(kind, list);
        }
        for serial in unresolved {
            let me = self.clone();
            tokio::spawn(async move {
                me.enhance_resolve_serial(kind, &serial).await;
                me.enhance_refresh_all().await;
            });
        }
        self.enhance.changed.notify_waiters();
        self.enhance_refresh_all().await;
    }

    /// Ask a network transport for its hardware serial.
    async fn enhance_resolve_serial(&self, kind: ServerKind, serial: &str) -> Option<String> {
        let server = self.enhance.server(kind)?;
        let out = server
            .adb
            .shell(serial, "getprop ro.serialno", Duration::from_secs(10))
            .await;
        let hw = out
            .ok()
            .and_then(|o| o.lines().next().map(|l| l.trim().to_string()))
            .filter(|s| !s.is_empty() && !s.contains(' '));
        let mut inner = self.enhance.inner();
        inner.resolving.remove(&(kind, serial.to_string()));
        match &hw {
            Some(hw) => {
                debug!("adb {serial} is {hw}");
                inner
                    .hw_serials
                    .insert((kind, serial.to_string()), hw.clone());
            }
            None => debug!("adb {serial}: could not read ro.serialno"),
        }
        drop(inner);
        self.enhance.changed.notify_waiters();
        hw
    }

    /// Tether device id an adb hardware serial is linked to.
    fn enhance_linked_device(&self, hw_serial: &str) -> Option<String> {
        if hw_serial.is_empty() {
            return None;
        }
        self.ctx
            .config
            .get()
            .devices
            .iter()
            .find(|(_, d)| d.adb_serial == hw_serial)
            .map(|(id, _)| id.clone())
    }

    // ----- Wireless debugging: discovery and connecting -----------------------------------

    async fn enhance_browse_connect(self: Arc<Self>) {
        loop {
            let (tx, mut rx) = mpsc::channel(32);
            let cancel = CancellationToken::new();
            let task = tokio::spawn(browse_service(CONNECT_SERVICE, tx, cancel.clone()));
            while let Some(ev) = rx.recv().await {
                match ev {
                    ServiceEvent::Resolved { name, addr, port } => {
                        let changed = {
                            let mut inner = self.enhance.inner();
                            inner.connect_services.insert(name.clone(), (addr, port))
                                != Some((addr, port))
                        };
                        if !changed {
                            continue;
                        }
                        info!(
                            "Wireless debugging service {name} at {}",
                            socket_string(addr, port)
                        );
                        self.enhance.changed.notify_waiters();
                        let linked = hw_serial_from_instance(&name)
                            .and_then(|hw| self.enhance_linked_device(&hw))
                            .is_some();
                        if linked {
                            let me = self.clone();
                            tokio::spawn(async move {
                                if let Err(e) = me.enhance_wifi_connect(&name).await {
                                    info!("adb connect to {name}: {e}");
                                }
                            });
                        }
                    }
                    ServiceEvent::Removed { name } => {
                        if self
                            .enhance
                            .inner()
                            .connect_services
                            .remove(&name)
                            .is_some()
                        {
                            info!("Wireless debugging service {name} is gone");
                            self.enhance.changed.notify_waiters();
                        }
                    }
                }
            }
            cancel.cancel();
            let _ = task.await;
            // Avahi went away (or was never there): try again later.
            self.enhance.inner().connect_services.clear();
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
    }

    /// `adb connect` to an advertised connect service, replacing a stale
    /// transport of the same phone. Returns the adb serial (`ip:port`).
    async fn enhance_wifi_connect(self: &Arc<Self>, instance: &str) -> Result<String, String> {
        let _g = self.enhance.connect_lock.lock().await;
        let server = self
            .enhance
            .wifi_server()
            .ok_or_else(|| "adb is not available".to_string())?;
        let kind = server.kind;
        // The port changes whenever Wireless debugging is toggled while the
        // instance name stays, which the browse does not report: ask again.
        if let Some(fresh) = resolve_instance(CONNECT_SERVICE, instance).await {
            let old = self
                .enhance
                .inner()
                .connect_services
                .insert(instance.to_string(), fresh);
            if old.is_some() && old != Some(fresh) {
                info!(
                    "Wireless debugging service {instance} moved to {}",
                    socket_string(fresh.0, fresh.1)
                );
            }
        }
        let (ip, port) = self
            .enhance
            .inner()
            .connect_services
            .get(instance)
            .copied()
            .ok_or_else(|| "the phone is not advertising Wireless debugging".to_string())?;
        let addr = socket_string(ip, port);
        let hw = hw_serial_from_instance(instance);
        let (already, stale): (bool, Vec<String>) = {
            let inner = self.enhance.inner();
            let list = inner.devices.get(&kind).cloned().unwrap_or_default();
            let already = list.iter().any(|d| d.serial == addr && d.authorised());
            let stale = list
                .iter()
                .filter(|d| d.serial != addr && d.transport() == Transport::Wifi)
                .filter(|d| hw.is_some() && hw_serial_in(&inner, kind, d) == hw)
                .map(|d| d.serial.clone())
                .collect();
            (already, stale)
        };
        if let Some(hw) = &hw {
            self.enhance
                .inner()
                .hw_serials
                .insert((kind, addr.clone()), hw.clone());
        }
        if already {
            return Ok(addr);
        }
        for old in stale {
            debug!("dropping stale adb transport {old}");
            server.adb.disconnect(&old).await;
        }
        let outcome = match server.adb.connect(&addr).await {
            Ok(o) => o,
            Err(e) => ConnectOutcome::Failed(e.to_string()),
        };
        match outcome {
            ConnectOutcome::Connected | ConnectOutcome::AlreadyConnected => {
                info!("adb connected to {addr} ({instance})");
                if let Some(hw) = &hw {
                    self.enhance.inner().auth_failed.remove(hw);
                }
                Ok(addr)
            }
            ConnectOutcome::Failed(detail) => {
                if adb::is_auth_failure(&detail) {
                    if let Some(hw) = &hw {
                        self.enhance.inner().auth_failed.insert(hw.clone());
                    }
                    // adb keeps the refused transport around; drop it.
                    server.adb.disconnect(&addr).await;
                    let me = self.clone();
                    tokio::spawn(async move { me.enhance_refresh_all().await });
                }
                Err(detail)
            }
        }
    }

    /// Reconnect linked phones whose Wireless debugging is advertised but
    /// that have no usable network transport (connect raced, Wi-Fi dropped).
    async fn enhance_reconnect_tick(self: &Arc<Self>) {
        let Some(server) = self.enhance.wifi_server() else {
            return;
        };
        let names: Vec<String> = {
            let inner = self.enhance.inner();
            let list = inner.devices.get(&server.kind).cloned().unwrap_or_default();
            inner
                .connect_services
                .iter()
                .filter(|(name, (ip, port))| {
                    let addr = socket_string(*ip, *port);
                    let Some(hw) = hw_serial_from_instance(name) else {
                        return false;
                    };
                    !inner.auth_failed.contains(&hw)
                        && !list.iter().any(|d| d.serial == addr && d.authorised())
                })
                .map(|(name, _)| name.clone())
                .collect()
        };
        for name in names {
            let linked = hw_serial_from_instance(&name)
                .and_then(|hw| self.enhance_linked_device(&hw))
                .is_some();
            if linked {
                if let Err(e) = self.enhance_wifi_connect(&name).await {
                    debug!("adb reconnect to {name}: {e}");
                }
            }
        }
    }

    // ----- linking ---------------------------------------------------------------------------

    /// Send a link token to an adb device; the app echoes it as `AdbLink`.
    async fn enhance_send_link(
        &self,
        kind: ServerKind,
        serial: &str,
        hw_serial: &str,
    ) -> Result<String, String> {
        let server = self
            .enhance
            .server(kind)
            .ok_or_else(|| "adb is not available".to_string())?;
        let token = random_hex(16);
        self.enhance.inner().pending_links.insert(
            token.clone(),
            PendingLink {
                kind,
                serial: serial.to_string(),
                hw_serial: hw_serial.to_string(),
            },
        );
        let cmd = format!("am broadcast -n {LINK_RECEIVER} --es token {token}");
        match server
            .adb
            .shell(serial, &cmd, Duration::from_secs(15))
            .await
        {
            Ok(out) if out.contains("Broadcast completed") => Ok(token),
            Ok(out) => {
                self.enhance.inner().pending_links.remove(&token);
                Err(format!(
                    "the link broadcast failed on {serial}: {}",
                    out.lines()
                        .map(str::trim)
                        .rfind(|l| !l.is_empty())
                        .unwrap_or("no output")
                ))
            }
            Err(e) => {
                self.enhance.inner().pending_links.remove(&token);
                Err(format!("the link broadcast failed on {serial}: {e}"))
            }
        }
    }

    /// `AdbLink{token}` from a paired phone.
    pub async fn on_adb_link(self: &Arc<Self>, dev: &Arc<DeviceState>, token: &str) {
        let pending = {
            let mut inner = self.enhance.inner();
            // Unguessable tokens; an unknown one is stale or not ours.
            let found = inner
                .pending_links
                .iter()
                .find(|(t, _)| crate::shell::constant_time_eq(t.as_bytes(), token.as_bytes()))
                .map(|(t, _)| t.clone());
            found.and_then(|t| inner.pending_links.remove(&t))
        };
        let Some(link) = pending else {
            debug!(
                "AdbLink from {} with an unknown token; ignored",
                &dev.id[..8]
            );
            return;
        };
        info!(
            "adb device {} ({:?} {}) is {}",
            link.hw_serial,
            link.kind,
            link.serial,
            &dev.id[..8]
        );
        let (id, hw) = (dev.id.clone(), link.hw_serial.clone());
        let mut moved = Vec::new();
        self.ctx.config.update(|c| {
            for (other, d) in c.devices.iter_mut() {
                if *other != id && d.adb_serial == hw {
                    d.adb_serial.clear();
                    moved.push(other.clone());
                }
            }
            c.devices.entry(id).or_default().adb_serial = hw;
        });
        {
            let mut inner = self.enhance.inner();
            inner
                .linked_tokens
                .insert(token.to_string(), dev.id.clone());
            inner.auth_failed.remove(&link.hw_serial);
        }
        if link.kind == ServerKind::Shared {
            // A cable link needs the user's server from now on.
            if let Some(s) = self.enhance.server(ServerKind::Shared) {
                s.start.store(true, Ordering::SeqCst);
            }
        }
        self.enhance.changed.notify_waiters();
        self.enhance_refresh(dev).await;
        for other in moved {
            if let Some(d) = self.device_if_open(&other) {
                self.enhance_refresh(&d).await;
            }
        }
    }

    /// Wait until `cond` holds, re-checking on every change, up to `limit`.
    async fn enhance_wait<T>(
        &self,
        limit: Duration,
        mut cond: impl FnMut() -> Option<T>,
    ) -> Option<T> {
        let deadline = tokio::time::Instant::now() + limit;
        loop {
            let notified = self.enhance.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(v) = cond() {
                return Some(v);
            }
            tokio::select! {
                _ = &mut notified => {}
                _ = tokio::time::sleep_until(deadline) => return cond(),
            }
        }
    }

    /// Authorised adb devices with their hardware serial (looked up when
    /// still unknown).
    async fn enhance_authorised(&self) -> Vec<(ServerKind, DeviceEntry, String)> {
        let mut out = Vec::new();
        for (kind, d) in self.enhance.all_devices() {
            if !d.authorised() {
                continue;
            }
            let hw = match self.enhance.hw_serial(kind, &d) {
                Some(hw) => Some(hw),
                None => self.enhance_resolve_serial(kind, &d.serial).await,
            };
            if let Some(hw) = hw {
                out.push((kind, d, hw));
            }
        }
        out
    }

    /// `SetUpEnhanced()`: link an adb device that is already connected and
    /// authorised (USB, or Wi-Fi after pairing) to this phone.
    pub async fn set_up_enhanced(self: &Arc<Self>, dev: &Arc<DeviceState>) -> EResult<()> {
        match self.enhance.adb_state() {
            "ready" => {}
            "too_old" => {
                return Err(EnhanceError::NotSupported(gettext_f(
                    "adb {version} is too old; version 34.0.0 or newer is needed",
                    &[("version", &self.enhance.adb_version())],
                )))
            }
            _ => {
                return Err(EnhanceError::NotSupported(gettext(
                    "adb is not installed on this computer",
                )))
            }
        }
        if !self
            .ctx
            .core
            .device(&dev.id)
            .is_some_and(|d| d.paired && d.connected)
        {
            return Err(EnhanceError::Failed(
                "the phone is not connected to Tetheron".into(),
            ));
        }
        if !self.ctx.core.feature_active(&dev.id, "enhance") {
            return Err(EnhanceError::NotSupported(
                "the Tetheron app on the phone does not support the enhanced tier (update it)"
                    .into(),
            ));
        }
        // USB devices live on the user's adb server: make sure it runs.
        if let Some(shared) = self.enhance.server(ServerKind::Shared) {
            if !self.enhance.inner().up.contains(&ServerKind::Shared) {
                shared.start.store(true, Ordering::SeqCst);
                shared.kick.notify_one();
                self.enhance_wait(Duration::from_secs(8), || {
                    self.enhance
                        .inner()
                        .up
                        .contains(&ServerKind::Shared)
                        .then_some(())
                })
                .await;
                // The first list follows the connection at once; USB
                // enumeration by a fresh server takes a moment longer.
                tokio::time::sleep(Duration::from_millis(1500)).await;
            }
        }
        let current = self.ctx.config.get().device(&dev.id).adb_serial;
        let authorised = self.enhance_authorised().await;
        if !current.is_empty() && authorised.iter().any(|(_, _, hw)| *hw == current) {
            self.enhance_refresh(dev).await;
            return Ok(());
        }
        let targets: Vec<&(ServerKind, DeviceEntry, String)> = authorised
            .iter()
            .filter(|(_, _, hw)| {
                self.enhance_linked_device(hw)
                    .is_none_or(|other| other == dev.id)
            })
            .collect();
        if targets.is_empty() {
            let all = self.enhance.all_devices();
            let detail = if all.iter().any(|(_, d)| d.state == "unauthorized") {
                gettext("Allow USB debugging in the prompt on the phone, then try again")
            } else if all.iter().any(|(_, d)| d.state == "no permissions") {
                gettext(
                    "No permission to open the phone's USB device (udev rules for adb are missing)",
                )
            } else if !authorised.is_empty() {
                gettext("The connected adb devices are linked to other phones")
            } else {
                gettext(
                    "No phone with USB debugging or Wireless debugging is connected to this computer",
                )
            };
            return Err(EnhanceError::Failed(detail));
        }
        let mut tokens = Vec::new();
        let mut errors = Vec::new();
        for (kind, d, hw) in targets {
            match self.enhance_send_link(*kind, &d.serial, hw).await {
                Ok(t) => tokens.push(t),
                Err(e) => errors.push(e),
            }
        }
        let linked = if tokens.is_empty() {
            None
        } else {
            self.enhance_wait(Duration::from_secs(10), || {
                let inner = self.enhance.inner();
                tokens
                    .iter()
                    .any(|t| inner.linked_tokens.get(t) == Some(&dev.id))
                    .then_some(())
            })
            .await
        };
        {
            let mut inner = self.enhance.inner();
            for t in &tokens {
                inner.pending_links.remove(t);
                inner.linked_tokens.remove(t);
            }
        }
        match linked {
            Some(()) => Ok(()),
            None => Err(EnhanceError::Failed(match errors.first() {
                Some(e) => e.clone(),
                None => gettext("No connected adb device answered as this phone (is it the phone that is plugged in?)"),
            })),
        }
    }

    // ----- Wireless debugging pairing -------------------------------------------------------

    async fn emit_pairing(&self, stage: &str, detail: &str) {
        info!("adb pairing: {stage} {detail}");
        if let Some(iface) = self.daemon_iface().await {
            use crate::dbus::daemon::DaemonIfaceSignals;
            if let Err(e) = iface
                .adb_pairing_changed(
                    crate::dbus::dbus_text(stage).into_owned(),
                    crate::dbus::dbus_text(detail).into_owned(),
                )
                .await
            {
                warn!("AdbPairingChanged signal: {e}");
            }
        }
    }

    fn enhance_require_adb(&self) -> EResult<()> {
        match self.enhance.adb_state() {
            "ready" => Ok(()),
            "too_old" => Err(EnhanceError::NotSupported(gettext_f(
                "adb {version} is too old; version 34.0.0 or newer is needed",
                &[("version", &self.enhance.adb_version())],
            ))),
            _ => Err(EnhanceError::NotSupported(gettext(
                "adb is not installed on this computer",
            ))),
        }
    }

    /// Begin a pairing session, replacing a running one.
    fn enhance_begin_pairing(self: &Arc<Self>) -> EResult<(String, String)> {
        self.enhance_require_adb()?;
        let (payload, name, password) = pairing_qr();
        let cancel = CancellationToken::new();
        let (code_tx, code_rx) = mpsc::unbounded_channel();
        let previous = self.enhance.inner().pairing.replace(PairingSession {
            name: name.clone(),
            cancel: cancel.clone(),
            code_tx,
        });
        if let Some(p) = previous {
            p.cancel.cancel();
        }
        let me = self.clone();
        let session = name.clone();
        tokio::spawn(async move {
            let outcome = tokio::select! {
                _ = cancel.cancelled() => None,
                r = me.enhance_run_pairing(&session, &password, code_rx) => Some(r),
            };
            let current = {
                let mut inner = me.enhance.inner();
                let current = inner.pairing.as_ref().is_some_and(|p| p.name == session);
                if current {
                    inner.pairing = None;
                }
                current
            };
            match outcome {
                Some(Ok(device_id)) => me.emit_pairing("done", &device_id).await,
                Some(Err(detail)) => me.emit_pairing("failed", &detail).await,
                // Cancelled by CancelAdbPairing (it reports) or replaced by
                // a new session (nothing to report).
                None => debug!("adb pairing session {session} cancelled (current: {current})"),
            }
        });
        Ok((payload, name))
    }

    /// `StartAdbPairing()`: the QR payload and its service name.
    pub fn start_adb_pairing(self: &Arc<Self>) -> EResult<(String, String)> {
        self.enhance_begin_pairing()
    }

    /// `PairAdbWithCode(code)`: pair against the pairing service the phone
    /// advertises (starts a session when none runs).
    pub fn pair_adb_with_code(self: &Arc<Self>, code: &str) -> EResult<()> {
        let code = code.trim().replace([' ', '-'], "");
        if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
            return Err(EnhanceError::InvalidArgs(
                "the pairing code has six digits".into(),
            ));
        }
        let send = |me: &Arc<Self>| -> bool {
            me.enhance
                .inner()
                .pairing
                .as_ref()
                .is_some_and(|p| p.code_tx.send(code.clone()).is_ok())
        };
        if send(self) {
            return Ok(());
        }
        self.enhance_begin_pairing()?;
        if send(self) {
            Ok(())
        } else {
            Err(EnhanceError::Failed("could not start pairing".into()))
        }
    }

    /// `CancelAdbPairing()`.
    pub async fn cancel_adb_pairing(&self) {
        let session = self.enhance.inner().pairing.take();
        if let Some(p) = session {
            p.cancel.cancel();
            self.emit_pairing("failed", "cancelled").await;
        }
    }

    /// One pairing session: wait for the phone, `adb pair`, `adb connect`,
    /// link. `Ok` carries the Tether device id that got linked.
    async fn enhance_run_pairing(
        self: &Arc<Self>,
        qr_name: &str,
        password: &str,
        mut code_rx: mpsc::UnboundedReceiver<String>,
    ) -> Result<String, String> {
        let server = self
            .enhance
            .wifi_server()
            .ok_or_else(|| "adb is not available".to_string())?;
        self.emit_pairing("waiting", "").await;
        let (tx, mut rx) = mpsc::channel(16);
        let browse_cancel = CancellationToken::new();
        let _stop_browse = browse_cancel.clone().drop_guard();
        tokio::spawn(browse_service(PAIRING_SERVICE, tx, browse_cancel));
        let mut services: Vec<(String, IpAddr, u16)> = Vec::new();
        let mut code: Option<String> = None;
        let give_up = tokio::time::sleep(Duration::from_secs(300));
        tokio::pin!(give_up);
        let code_wait = tokio::time::sleep(Duration::from_secs(3600));
        tokio::pin!(code_wait);
        let (addr, secret) = loop {
            if let Some((_, ip, port)) = services.iter().find(|(n, _, _)| n == qr_name) {
                break (socket_string(*ip, *port), password.to_string());
            }
            if let Some(c) = &code {
                if let Some((_, ip, port)) = code_service(&services, qr_name) {
                    break (socket_string(*ip, *port), c.clone());
                }
            }
            tokio::select! {
                _ = &mut give_up => return Err(gettext("Timed out waiting for the phone")),
                _ = &mut code_wait, if code.is_some() => {
                    return Err(gettext("The phone is not showing a pairing code (open Wireless debugging and choose Pair device with pairing code)"));
                }
                ev = rx.recv() => match ev {
                    Some(ServiceEvent::Resolved { name, addr, port }) => {
                        debug!("pairing service {name} at {}", socket_string(addr, port));
                        services.retain(|(n, _, _)| *n != name);
                        services.push((name, addr, port));
                    }
                    Some(ServiceEvent::Removed { name }) => services.retain(|(n, _, _)| *n != name),
                    None => return Err(gettext("Network discovery (Avahi) is not available on this computer")),
                },
                c = code_rx.recv() => {
                    if let Some(c) = c {
                        code = Some(c);
                        code_wait
                            .as_mut()
                            .reset(tokio::time::Instant::now() + Duration::from_secs(20));
                    }
                }
            }
        };
        drop(_stop_browse);
        self.emit_pairing("pairing", &addr).await;
        let guid = match server.adb.pair(&addr, &secret).await {
            Ok(PairOutcome::Paired { guid }) => guid,
            Ok(PairOutcome::Failed(detail)) => return Err(detail),
            Err(e) => return Err(e.to_string()),
        };
        let hw = hw_serial_from_instance(&guid);
        if let Some(hw) = &hw {
            self.enhance.inner().auth_failed.remove(hw);
        }
        self.emit_pairing("connecting", &guid).await;
        // The phone's connect service: by guid, else by address.
        let pair_ip = addr
            .parse::<std::net::SocketAddr>()
            .map(|a| a.ip())
            .map_err(|e| e.to_string())?;
        let instance = self
            .enhance_wait(Duration::from_secs(30), || {
                let inner = self.enhance.inner();
                if inner.connect_services.contains_key(&guid) {
                    return Some(guid.clone());
                }
                inner
                    .connect_services
                    .iter()
                    .find(|(name, (ip, _))| match &hw {
                        Some(hw) => hw_serial_from_instance(name).as_ref() == Some(hw),
                        None => *ip == pair_ip,
                    })
                    .map(|(name, _)| name.clone())
            })
            .await
            .ok_or_else(|| {
                gettext(
                    "Paired, but the phone is not advertising Wireless debugging on this network",
                )
            })?;
        // Right after pairing the phone may still be bringing the connect
        // service up (or mDNS may still hold its previous port): retry.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        let serial = loop {
            match self.enhance_wifi_connect(&instance).await {
                Ok(serial) => break serial,
                Err(e) if adb::is_auth_failure(&e) || tokio::time::Instant::now() >= deadline => {
                    return Err(e)
                }
                Err(e) => {
                    debug!("adb connect after pairing: {e}; retrying");
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }
        };
        let kind = server.kind;
        self.enhance_wait(Duration::from_secs(10), || {
            self.enhance
                .inner()
                .devices
                .get(&kind)
                .is_some_and(|l| l.iter().any(|d| d.serial == serial && d.authorised()))
                .then_some(())
        })
        .await
        .ok_or_else(|| gettext("Connected, but adb does not list the phone as authorised"))?;
        let hw = match hw {
            Some(hw) => hw,
            None => self
                .enhance_resolve_serial(kind, &serial)
                .await
                .ok_or_else(|| gettext("Could not read the phone's serial number"))?,
        };
        self.emit_pairing("linking", &hw).await;
        let token = self.enhance_send_link(kind, &serial, &hw).await?;
        let linked = self
            .enhance_wait(Duration::from_secs(20), || {
                self.enhance.inner().linked_tokens.get(&token).cloned()
            })
            .await;
        {
            let mut inner = self.enhance.inner();
            inner.pending_links.remove(&token);
            inner.linked_tokens.remove(&token);
        }
        linked.ok_or_else(|| {
            gettext("Paired with adb, but no paired phone confirmed the link (is the Tetheron app on that phone connected to this computer?)")
        })
    }

    // ----- state machine ---------------------------------------------------------------------

    /// Refresh every open device.
    pub async fn enhance_refresh_all(self: &Arc<Self>) {
        let devices: Vec<Arc<DeviceState>> = lock(&self.devices).values().cloned().collect();
        for dev in devices {
            self.enhance_refresh(&dev).await;
        }
    }

    fn enhance_desired(&self, dev: &DeviceState) -> Desired {
        let linked = self.ctx.config.get().device(&dev.id).adb_serial;
        let candidates: Vec<(ServerKind, DeviceEntry)> = if linked.is_empty() {
            Vec::new()
        } else {
            let inner = self.enhance.inner();
            let mut out = Vec::new();
            for s in &inner.servers {
                for d in inner.devices.get(&s.kind).into_iter().flatten() {
                    if hw_serial_in(&inner, s.kind, d).as_deref() == Some(linked.as_str()) {
                        out.push((s.kind, d.clone()));
                    }
                }
            }
            out
        };
        let wifi = lock(&dev.enhance).wifi;
        desired(&Situation {
            adb_state: self.enhance.adb_state(),
            adb_version: self.enhance.adb_version(),
            linked_serial: &linked,
            candidates: &candidates,
            tether_up: self
                .ctx
                .core
                .device(&dev.id)
                .is_some_and(|d| d.paired && d.connected),
            wifi: wifi.as_ref(),
            auth_failed: self.enhance.inner().auth_failed.contains(&linked),
        })
    }

    /// Bring the helper in line with the adb and Tether state of `dev` and
    /// publish `EnhancedState` and friends.
    pub async fn enhance_refresh(self: &Arc<Self>, dev: &Arc<DeviceState>) {
        let _g = dev.enhance_lock.lock().await;
        let want = self.enhance_desired(dev);
        let (state, detail, transport) = match &want {
            Desired::Idle {
                state,
                detail,
                transport,
            } => {
                let old = {
                    let mut st = lock(&dev.enhance);
                    st.helper_key = None;
                    st.phase = Phase::Starting;
                    st.clipboard_watch = false;
                    st.helper.take()
                };
                if let Some(h) = old {
                    info!("stopping the shell helper of {} ({state})", &dev.id[..8]);
                    h.stop();
                }
                (*state, detail.clone(), *transport)
            }
            Desired::Run {
                kind,
                serial,
                transport,
            } => {
                let key = (*kind, serial.clone());
                let running = lock(&dev.enhance).helper_key.clone();
                // A helper whose own transport is still usable stays where
                // it is (a cable plugged in later does not interrupt it).
                let keep = running.as_ref().is_some_and(|k| {
                    *k == key
                        || self
                            .enhance
                            .all_devices()
                            .iter()
                            .any(|(s, d)| *s == k.0 && d.serial == k.1 && d.authorised())
                });
                if !keep {
                    self.enhance_start_helper(dev, *kind, serial);
                }
                let st = lock(&dev.enhance);
                let transport = st
                    .helper_key
                    .as_ref()
                    .map(|(_, s)| adb::transport_of(s))
                    .unwrap_or(*transport)
                    .as_str();
                match &st.phase {
                    Phase::Starting => ("starting", String::new(), transport),
                    Phase::Ready => ("ready", String::new(), transport),
                    Phase::Error(d) => ("error", d.clone(), transport),
                }
            }
        };
        let (helper, wifi) = {
            let st = lock(&dev.enhance);
            (st.helper.clone(), st.wifi)
        };
        let abilities = if state == "ready" {
            helper
                .as_ref()
                .and_then(|h| h.hello())
                .map(|h| h.abilities)
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let now = Published {
            state,
            detail,
            abilities,
            transport,
            serial: self.ctx.config.get().device(&dev.id).adb_serial,
            can_rearm: wifi.is_some_and(|w| w.can_change),
        };
        let before = lock(&dev.enhance).published.replace(now.clone());
        let changed = |f: fn(&Published, &Published) -> bool| match &before {
            Some(b) => f(b, &now),
            None => true,
        };
        if changed(|a, b| a.state != b.state) {
            info!(
                "EnhancedState of {} = {}{}",
                &dev.id[..8],
                now.state,
                if now.detail.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", now.detail)
                }
            );
            device_props_changed!(self, &dev.id, enhanced_state_changed);
        }
        if changed(|a, b| a.detail != b.detail) {
            device_props_changed!(self, &dev.id, enhanced_detail_changed);
        }
        if changed(|a, b| a.abilities != b.abilities) {
            device_props_changed!(self, &dev.id, enhanced_abilities_changed);
        }
        if changed(|a, b| a.transport != b.transport) {
            device_props_changed!(self, &dev.id, adb_transport_changed);
        }
        if changed(|a, b| a.serial != b.serial) {
            device_props_changed!(self, &dev.id, adb_serial_changed);
        }
        if changed(|a, b| a.can_rearm != b.can_rearm) {
            device_props_changed!(self, &dev.id, can_rearm_adb_changed);
        }
        drop(_g);
        // Phone audio and the webcam follow the helper.
        self.phone_audio_refresh(dev).await;
        self.webcam_refresh(dev).await;
    }

    /// Replace the device's helper with a new one on `serial`.
    fn enhance_start_helper(
        self: &Arc<Self>,
        dev: &Arc<DeviceState>,
        kind: ServerKind,
        serial: &str,
    ) {
        let Some(server) = self.enhance.server(kind) else {
            return;
        };
        let (tx, mut rx) = mpsc::unbounded_channel();
        let backend: Arc<dyn AdbBackend> = server.adb.clone();
        let helper = Arc::new(Helper::start(
            backend,
            serial.to_string(),
            self.enhance.helper_opts.clone(),
            tx,
        ));
        let (gen, old) = {
            let mut st = lock(&dev.enhance);
            st.helper_gen += 1;
            st.helper_key = Some((kind, serial.to_string()));
            st.phase = Phase::Starting;
            st.clipboard_watch = false;
            (st.helper_gen, st.helper.replace(helper))
        };
        if let Some(h) = old {
            h.stop();
        }
        info!(
            "starting the shell helper of {} on {serial} ({kind:?} adb server)",
            &dev.id[..8]
        );
        let me = self.clone();
        let dev = dev.clone();
        tokio::spawn(async move {
            while let Some(ev) = rx.recv().await {
                me.enhance_on_helper_event(&dev, gen, ev).await;
            }
        });
    }

    async fn enhance_on_helper_event(
        self: &Arc<Self>,
        dev: &Arc<DeviceState>,
        gen: u64,
        ev: HelperEvent,
    ) {
        // Mirrors of a helper that was replaced or stopped still end.
        if let HelperEvent::MirrorEnded { id, reason } = &ev {
            info!("mirror {id} of {} ended ({reason})", &dev.id[..8]);
            device_signal!(self, &dev.id, mirror_ended(id.clone(), reason.clone()));
            device_props_changed!(self, &dev.id, mirrors_changed);
            return;
        }
        // Likewise the audio capture (matched by its id).
        if let HelperEvent::AudioEnded { id, reason } = &ev {
            self.phone_audio_on_ended(dev, id, reason).await;
            return;
        }
        // And the camera capture.
        if let HelperEvent::CameraEnded { id, reason } = &ev {
            self.webcam_on_ended(dev, id, reason).await;
            return;
        }
        {
            let mut st = lock(&dev.enhance);
            if st.helper_gen != gen || st.helper.is_none() {
                return;
            }
            match &ev {
                // Keep showing the error of a failed start while retrying.
                HelperEvent::Starting => {
                    if !matches!(st.phase, Phase::Error(_)) {
                        st.phase = Phase::Starting;
                    }
                }
                HelperEvent::Ready(hello) => {
                    debug!(
                        "helper of {} ready: display {}x{} rotation {}",
                        &dev.id[..8],
                        hello.display_width,
                        hello.display_height,
                        hello.display_rotation
                    );
                    st.phase = Phase::Ready;
                }
                HelperEvent::Down { detail, was_ready } => {
                    st.clipboard_watch = false;
                    st.phase = if *was_ready {
                        Phase::Starting
                    } else {
                        Phase::Error(detail.clone())
                    };
                }
                HelperEvent::Clipboard(_)
                | HelperEvent::MirrorEnded { .. }
                | HelperEvent::AudioEnded { .. }
                | HelperEvent::CameraEnded { .. } => {}
            }
        }
        match ev {
            HelperEvent::Clipboard(c) => self.enhance_on_shell_clipboard(dev, c).await,
            HelperEvent::Ready(_) => {
                // A new helper gets a fresh set of attempts.
                self.phone_audio_reset(dev);
                self.webcam_reset(dev);
                self.enhance_refresh(dev).await;
                self.enhance_clipboard_refresh(dev);
            }
            _ => self.enhance_refresh(dev).await,
        }
    }

    /// The helper serving `dev`, if it is ready.
    pub(crate) fn enhance_helper(&self, dev: &DeviceState) -> EResult<Arc<Helper>> {
        let st = lock(&dev.enhance);
        match (&st.helper, &st.phase) {
            (Some(h), Phase::Ready) if h.is_ready() => Ok(h.clone()),
            _ => {
                let state = st.published.as_ref().map(|p| p.state).unwrap_or("offline");
                Err(EnhanceError::NotReady(format!(
                    "the enhanced tier is not ready (EnhancedState = {state})"
                )))
            }
        }
    }

    // ----- Tether session events ---------------------------------------------------------------

    /// The phone connected over Tether.
    pub async fn enhance_on_connected(self: &Arc<Self>, dev: &Arc<DeviceState>) {
        {
            let mut st = lock(&dev.enhance);
            st.wifi = None;
            st.rearm_tried = false;
        }
        self.enhance_refresh(dev).await;
    }

    /// The Tether session ended: the helper goes with it.
    pub async fn enhance_on_disconnected(self: &Arc<Self>, dev: &Arc<DeviceState>) {
        {
            let mut st = lock(&dev.enhance);
            st.wifi = None;
            st.rearm_tried = false;
        }
        self.enhance_refresh(dev).await;
    }

    /// `AdbWifiState` from the app.
    pub async fn on_adb_wifi_state(
        self: &Arc<Self>,
        dev: &Arc<DeviceState>,
        state: &pb::AdbWifiState,
    ) {
        debug!("AdbWifiState from {}: {state:?}", &dev.id[..8]);
        let rearm = {
            let mut st = lock(&dev.enhance);
            st.wifi = Some(*state);
            // One automatic attempt per Tether session. The phone switches
            // the setting straight back off when the current Wi-Fi network is
            // not one the user allowed for Wireless debugging, so trying
            // again on every report would loop.
            !state.wireless_debugging && state.can_change && !st.rearm_tried
        };
        self.enhance_refresh(dev).await;
        // Only for a linked phone that has no cable to fall back on.
        let debugging_off = lock(&dev.enhance)
            .published
            .as_ref()
            .is_some_and(|p| p.state == "debugging_off");
        if rearm && debugging_off {
            lock(&dev.enhance).rearm_tried = true;
            match self.ctx.core.adb_wifi_request(&dev.id, true) {
                Ok(()) => info!(
                    "Wireless debugging is off on {}; asked the app to switch it on",
                    &dev.id[..8]
                ),
                Err(e) => debug!("AdbWifiRequest to {}: {e}", &dev.id[..8]),
            }
        }
    }

    /// `EnableWirelessDebugging()`.
    pub fn enable_wireless_debugging(&self, dev: &DeviceState) -> EResult<()> {
        let can = lock(&dev.enhance)
            .wifi
            .as_ref()
            .is_some_and(|w| w.can_change);
        if !can {
            return Err(EnhanceError::NotSupported(
                "the app cannot switch Wireless debugging on (grant write_secure_settings first)"
                    .into(),
            ));
        }
        lock(&dev.enhance).rearm_tried = true;
        self.ctx
            .core
            .adb_wifi_request(&dev.id, true)
            .map_err(|e| EnhanceError::Failed(e.to_string()))
    }

    /// `RestartHelper()`.
    pub async fn restart_helper(self: &Arc<Self>, dev: &Arc<DeviceState>) -> EResult<()> {
        let old = {
            let mut st = lock(&dev.enhance);
            st.helper_key = None;
            st.phase = Phase::Starting;
            st.clipboard_watch = false;
            st.helper.take()
        };
        if let Some(h) = old {
            h.stop();
        }
        self.enhance_refresh(dev).await;
        let st = lock(&dev.enhance);
        if st.helper.is_some() {
            return Ok(());
        }
        let (state, detail) = st
            .published
            .as_ref()
            .map(|p| (p.state, p.detail.clone()))
            .unwrap_or(("offline", String::new()));
        Err(EnhanceError::NotReady(if detail.is_empty() {
            format!("the helper cannot be started (EnhancedState = {state})")
        } else {
            format!("the helper cannot be started (EnhancedState = {state}): {detail}")
        }))
    }

    // ----- mirror ---------------------------------------------------------------------------------

    /// `StartMirror(options)`: the mirror id and the helper's connection.
    pub async fn start_mirror(
        self: &Arc<Self>,
        dev: &Arc<DeviceState>,
        options: &HashMap<String, OwnedVariant>,
    ) -> EResult<(String, OwnedFd)> {
        let helper = self.enhance_helper(dev)?;
        let mut start = mirror_start_from(options)?;
        if start.new_display.is_some() {
            if !helper.has_ability("display.new") {
                return Err(EnhanceError::NotSupported(
                    "app windows do not work on this phone's Android build".into(),
                ));
            }
        } else if !helper.has_ability("mirror.main") {
            return Err(EnhanceError::NotSupported(
                "screen mirroring does not work on this phone's Android build".into(),
            ));
        }
        if start.screen_off && !helper.has_ability("mirror.screen_off") {
            debug!("screen_off requested but the helper cannot do it; ignored");
            start.screen_off = false;
        }
        let (id, stream) = helper.start_mirror(start).await?;
        // Hand the socket over as a plain blocking fd; nothing was read
        // from it after ShellConnect.
        let fd = stream
            .into_std()
            .and_then(|s| {
                s.set_nonblocking(false)?;
                Ok(OwnedFd::from(s))
            })
            .map_err(|e| {
                let _ = helper.stop_mirror(&id);
                EnhanceError::Failed(format!("cannot hand over the mirror socket: {e}"))
            })?;
        info!("mirror {id} of {} started", &dev.id[..8]);
        device_props_changed!(self, &dev.id, mirrors_changed);
        Ok((id, fd))
    }

    /// `ConfigureMirror(id, options)`.
    pub async fn configure_mirror(
        &self,
        dev: &Arc<DeviceState>,
        id: &str,
        options: &HashMap<String, OwnedVariant>,
    ) -> EResult<()> {
        let helper = self.enhance_helper(dev)?;
        let mut cfg = mirror_configure_from(id, options)?;
        if cfg.has_screen_off && cfg.screen_off && !helper.has_ability("mirror.screen_off") {
            return Err(EnhanceError::NotSupported(
                "this phone's Android build cannot switch the screen off".into(),
            ));
        }
        cfg.mirror_id = id.to_string();
        let screen = cfg.has_screen_off;
        helper.configure_mirror(cfg).map_err(|e| match e {
            HelperError::Refused(c) if c == "not_found" => {
                EnhanceError::InvalidArgs(format!("no mirror {id}"))
            }
            e => e.into(),
        })?;
        if screen {
            device_props_changed!(self, &dev.id, mirrors_changed);
        }
        Ok(())
    }

    /// `StopMirror(id)`.
    pub fn stop_mirror(&self, dev: &DeviceState, id: &str) -> EResult<()> {
        let helper = self.enhance_helper(dev)?;
        helper.stop_mirror(id).map_err(|e| match e {
            HelperError::Refused(c) if c == "not_found" => {
                EnhanceError::InvalidArgs(format!("no mirror {id}"))
            }
            e => e.into(),
        })
    }

    /// `Mirrors`.
    pub fn mirror_dicts(&self, dev: &DeviceState) -> Vec<Dict> {
        let helper = lock(&dev.enhance).helper.clone();
        helper
            .map(|h| h.mirrors())
            .unwrap_or_default()
            .into_iter()
            .map(|m| {
                let mut d = Dict::new();
                put(&mut d, "id", m.id);
                put(&mut d, "kind", m.kind.to_string());
                put(&mut d, "package", m.package);
                put(&mut d, "screen_off", m.screen_off);
                put(&mut d, "display_id", m.display_id);
                d
            })
            .collect()
    }

    /// `StartApp(package)`: launch an app on the phone's main display.
    pub async fn start_app(&self, dev: &Arc<DeviceState>, package: &str) -> EResult<()> {
        let package = package.trim();
        if package.is_empty() {
            return Err(EnhanceError::InvalidArgs("empty package name".into()));
        }
        let helper = self.enhance_helper(dev)?;
        if !helper.has_ability("apps.start") {
            return Err(EnhanceError::NotSupported(
                "starting apps does not work on this phone's Android build".into(),
            ));
        }
        helper.start_app(package, 0).await.map_err(|e| match e {
            HelperError::Refused(c) if c.starts_with("not_found") => {
                EnhanceError::InvalidArgs(format!("no launchable app {package} on the phone"))
            }
            e => e.into(),
        })
    }

    // ----- grants, screen power -------------------------------------------------------------------

    /// `GetGrants()` / `ApplyGrants(items)`.
    pub async fn grants(
        &self,
        dev: &Arc<DeviceState>,
        items: Vec<String>,
        apply: bool,
    ) -> EResult<Vec<(String, bool, String)>> {
        let helper = self.enhance_helper(dev)?;
        if !helper.has_ability("grants") {
            return Err(EnhanceError::NotSupported(
                "the helper cannot manage permissions on this phone".into(),
            ));
        }
        let result = helper.grants(items, apply).await?;
        if apply {
            info!(
                "grants on {}: {}",
                &dev.id[..8],
                result
                    .iter()
                    .map(|g| format!("{}={}", g.name, if g.granted { "yes" } else { "no" }))
                    .collect::<Vec<_>>()
                    .join(" ")
            );
        }
        // The app gets no callback when WRITE_SECURE_SETTINGS is granted, so
        // its `can_change` is stale: a request that changes nothing makes it
        // report afresh.
        let granted_wss = apply
            && result
                .iter()
                .any(|g| g.name == "write_secure_settings" && g.granted);
        let stale = lock(&dev.enhance)
            .wifi
            .as_ref()
            .filter(|w| !w.can_change)
            .map(|w| w.wireless_debugging);
        if let (true, Some(current)) = (granted_wss, stale) {
            if let Err(e) = self.ctx.core.adb_wifi_request(&dev.id, current) {
                debug!("AdbWifiRequest (refresh) to {}: {e}", &dev.id[..8]);
            }
        }
        Ok(result
            .into_iter()
            .map(|g| (g.name, g.granted, g.detail))
            .collect())
    }

    /// `SetScreenPower(on)`.
    pub async fn set_screen_power(&self, dev: &Arc<DeviceState>, on: bool) -> EResult<()> {
        let helper = self.enhance_helper(dev)?;
        Ok(helper.display_power(on).await?)
    }

    // ----- clipboard -----------------------------------------------------------------------------

    /// Turn `ClipboardWatch` on while phone → desktop sync is enabled.
    pub fn enhance_clipboard_refresh(&self, dev: &DeviceState) {
        let Ok(helper) = self.enhance_helper(dev) else {
            return;
        };
        let want = self.ctx.config.get().clipboard_from_phone() && helper.has_ability("clipboard");
        let mut st = lock(&dev.enhance);
        if st.clipboard_watch == want {
            return;
        }
        match helper.clipboard_watch(want) {
            Ok(()) => {
                debug!("ClipboardWatch({want}) to the helper of {}", &dev.id[..8]);
                st.clipboard_watch = want;
            }
            Err(e) => debug!("ClipboardWatch: {e}"),
        }
    }

    /// `ClipboardSync` changed: update every helper.
    pub fn enhance_clipboard_refresh_all(&self) {
        let devices: Vec<Arc<DeviceState>> = lock(&self.devices).values().cloned().collect();
        for dev in devices {
            self.enhance_clipboard_refresh(&dev);
        }
    }

    /// `ShellClipboard` from the helper: same path as `Clipboard` from the app.
    async fn enhance_on_shell_clipboard(&self, dev: &Arc<DeviceState>, c: pb::ShellClipboard) {
        if c.text.is_empty() || c.text.len() > 1024 * 1024 {
            return;
        }
        // What we put there ourselves, or already have, is not news.
        let echo =
            lock(&dev.enhance).last_to_phone == c.text || lock(&dev.misc).last_clipboard == c.text;
        if echo {
            debug!("helper clipboard of {} is an echo; ignored", &dev.id[..8]);
            return;
        }
        self.on_clipboard(
            dev,
            &pb::Clipboard {
                text: c.text,
                ts_ms: c.ts_ms,
            },
        )
        .await;
    }

    // ----- D-Bus getters ---------------------------------------------------------------------------

    /// Published values; for a device that was not opened yet, what the
    /// configuration alone says.
    pub fn enhance_published(&self, id: &str) -> Published {
        if let Some(p) = self
            .device_if_open(id)
            .and_then(|d| lock(&d.enhance).published.clone())
        {
            return p;
        }
        let serial = self.ctx.config.get().device(id).adb_serial;
        let (state, detail) = match (self.enhance.adb_state(), serial.is_empty()) {
            ("ready", true) => ("not_set_up", String::new()),
            ("ready", false) => ("offline", gettext("The phone is not connected to Tetheron")),
            ("too_old", _) => (
                "unavailable",
                gettext_f(
                    "adb {version} is too old; version 34.0.0 or newer is needed",
                    &[("version", &self.enhance.adb_version())],
                ),
            ),
            _ => (
                "unavailable",
                gettext("adb is not installed on this computer"),
            ),
        };
        Published {
            state,
            detail,
            abilities: Vec::new(),
            transport: "",
            serial,
            can_rearm: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(serial: &str, state: &str) -> DeviceEntry {
        DeviceEntry {
            serial: serial.into(),
            state: state.into(),
            ..Default::default()
        }
    }

    fn wifi(on: bool, can_change: bool) -> pb::AdbWifiState {
        pb::AdbWifiState {
            developer_options: true,
            usb_debugging: true,
            wireless_debugging: on,
            can_change,
        }
    }

    fn sit<'a>(
        linked: &'a str,
        candidates: &'a [(ServerKind, DeviceEntry)],
        tether_up: bool,
        wifi: Option<&'a pb::AdbWifiState>,
    ) -> Situation<'a> {
        Situation {
            adb_state: "ready",
            adb_version: "35.0.0".into(),
            linked_serial: linked,
            candidates,
            tether_up,
            wifi,
            auth_failed: false,
        }
    }

    fn idle_state(d: &Desired) -> (&'static str, &'static str) {
        match d {
            Desired::Idle {
                state, transport, ..
            } => (state, transport),
            Desired::Run { .. } => ("run", ""),
        }
    }

    #[test]
    fn adb_states() {
        assert_eq!(adb_state_of(false, None), "missing");
        assert_eq!(adb_state_of(true, None), "missing");
        assert_eq!(adb_state_of(true, Some((33, 0, 3))), "too_old");
        assert_eq!(adb_state_of(true, Some((34, 0, 0))), "ready");
        assert_eq!(adb_state_of(true, Some((35, 0, 2))), "ready");
    }

    #[test]
    fn enhanced_state_machine() {
        // adb missing or too old.
        let mut s = sit("X", &[], true, None);
        s.adb_state = "missing";
        assert_eq!(idle_state(&desired(&s)), ("unavailable", ""));
        s.adb_state = "too_old";
        s.adb_version = "29.0.6".into();
        match desired(&s) {
            Desired::Idle { state, detail, .. } => {
                assert_eq!(state, "unavailable");
                assert!(detail.contains("29.0.6"));
            }
            other => panic!("{other:?}"),
        }
        // Not linked.
        assert_eq!(
            idle_state(&desired(&sit("", &[], true, None))),
            ("not_set_up", "")
        );
        // Linked, nothing visible: offline, or debugging_off when the app says so.
        assert_eq!(
            idle_state(&desired(&sit("X", &[], true, None))),
            ("offline", "")
        );
        let off = wifi(false, false);
        assert_eq!(
            idle_state(&desired(&sit("X", &[], true, Some(&off)))),
            ("debugging_off", "")
        );
        let on = wifi(true, true);
        assert_eq!(
            idle_state(&desired(&sit("X", &[], true, Some(&on)))),
            ("offline", "")
        );
        // Wireless debugging off but a cable is attached: run over USB.
        let usb = [(ServerKind::Shared, dev("X", "device"))];
        assert_eq!(
            desired(&sit("X", &usb, true, Some(&off))),
            Desired::Run {
                kind: ServerKind::Shared,
                serial: "X".into(),
                transport: Transport::Usb
            }
        );
        // Tether down: offline, transport still shown.
        assert_eq!(
            idle_state(&desired(&sit("X", &usb, false, None))),
            ("offline", "usb")
        );
        // Both transports: USB wins; Wi-Fi alone is used.
        let both = [
            (ServerKind::Private, dev("192.168.1.9:40001", "device")),
            (ServerKind::Shared, dev("X", "device")),
        ];
        assert!(matches!(
            desired(&sit("X", &both, true, None)),
            Desired::Run {
                transport: Transport::Usb,
                kind: ServerKind::Shared,
                ..
            }
        ));
        assert_eq!(
            desired(&sit("X", &both[..1], true, None)),
            Desired::Run {
                kind: ServerKind::Private,
                serial: "192.168.1.9:40001".into(),
                transport: Transport::Wifi
            }
        );
        // USB waiting for the prompt, Wi-Fi fine: Wi-Fi carries it.
        let mixed = [
            (ServerKind::Shared, dev("X", "unauthorized")),
            (ServerKind::Private, dev("192.168.1.9:40001", "device")),
        ];
        assert!(matches!(
            desired(&sit("X", &mixed, true, None)),
            Desired::Run {
                transport: Transport::Wifi,
                ..
            }
        ));
        // Unauthorised, offline, no permissions.
        assert_eq!(
            idle_state(&desired(&sit("X", &mixed[..1], true, None))),
            ("unauthorized", "usb")
        );
        let offline = [(ServerKind::Private, dev("192.168.1.9:40001", "offline"))];
        assert_eq!(
            idle_state(&desired(&sit("X", &offline, true, Some(&off)))),
            ("offline", "wifi")
        );
        let noperm = [(ServerKind::Shared, dev("X", "no permissions"))];
        assert_eq!(
            idle_state(&desired(&sit("X", &noperm, true, None))),
            ("error", "usb")
        );
        // Our key was revoked.
        let mut s = sit("X", &[], true, Some(&on));
        s.auth_failed = true;
        assert_eq!(idle_state(&desired(&s)), ("unauthorized", "wifi"));
    }

    #[test]
    fn qr_payload_format() {
        let (payload, name, password) = pairing_qr();
        assert_eq!(payload, format!("WIFI:T:ADB;S:{name};P:{password};;"));
        let suffix = name.strip_prefix("studio-").unwrap();
        assert_eq!(suffix.len(), 10);
        assert_eq!(password.len(), 12);
        assert!(suffix.bytes().all(|b| b.is_ascii_alphanumeric()));
        assert!(password.bytes().all(|b| b.is_ascii_alphanumeric()));
        let (other, _, _) = pairing_qr();
        assert_ne!(payload, other);
    }

    #[test]
    fn code_pairing_picks_the_phones_service() {
        let ip: IpAddr = "192.168.1.9".parse().unwrap();
        let services = vec![
            ("adb-AAA-111".to_string(), ip, 37001),
            ("studio-abcdefghij".to_string(), ip, 37002),
            ("adb-BBB-222".to_string(), ip, 37003),
        ];
        assert_eq!(
            code_service(&services, "studio-abcdefghij").map(|s| s.2),
            Some(37003)
        );
        assert_eq!(
            code_service(&services[..2], "studio-abcdefghij").map(|s| s.2),
            Some(37001)
        );
        assert!(code_service(&services[1..2], "studio-abcdefghij").is_none());
        assert_eq!(socket_string(ip, 5555), "192.168.1.9:5555");
        assert_eq!(
            socket_string("fd00::1".parse().unwrap(), 5555),
            "[fd00::1]:5555"
        );
    }

    #[test]
    fn mirror_options() {
        let mut o: HashMap<String, OwnedVariant> = HashMap::new();
        let d = mirror_start_from(&o).unwrap();
        assert!(d.stay_awake && !d.screen_off && !d.show_touches);
        assert_eq!(d.codec, pb::VideoCodec::H264 as i32);
        assert_eq!((d.bitrate, d.max_fps, d.max_size), (0, 0, 0));
        put(&mut o, "screen_off", true);
        put(&mut o, "stay_awake", false);
        put(&mut o, "max_size", 1280u32);
        put(&mut o, "max_fps", 60u32);
        put(&mut o, "bitrate", 4_000_000u32);
        put(&mut o, "codec", "h264".to_string());
        let m = mirror_start_from(&o).unwrap();
        assert!(m.screen_off && !m.stay_awake);
        assert_eq!((m.bitrate, m.max_fps, m.max_size), (4_000_000, 60, 1280));
        put(&mut o, "codec", "mpeg2".to_string());
        assert!(matches!(
            mirror_start_from(&o),
            Err(EnhanceError::InvalidArgs(_))
        ));
        let mut bad: HashMap<String, OwnedVariant> = HashMap::new();
        put(&mut bad, "screen_off", "yes".to_string());
        assert!(matches!(
            mirror_start_from(&bad),
            Err(EnhanceError::InvalidArgs(_))
        ));
        // App windows (M4.2).
        let mut a: HashMap<String, OwnedVariant> = HashMap::new();
        put(&mut a, "app", "org.example.notes".to_string());
        put(&mut a, "screen_off", true);
        let m = mirror_start_from(&a).unwrap();
        assert_eq!(m.start_package, "org.example.notes");
        assert_eq!(
            m.new_display,
            Some(pb::NewDisplay {
                width: 1080,
                height: 1920,
                dpi: 0
            })
        );
        assert!(!m.screen_off, "screen_off is ignored for app mirrors");
        put(&mut a, "width", 1280u32);
        put(&mut a, "height", 720u32);
        put(&mut a, "dpi", 240u32);
        let m = mirror_start_from(&a).unwrap();
        assert_eq!(
            m.new_display,
            Some(pb::NewDisplay {
                width: 1280,
                height: 720,
                dpi: 240
            })
        );
        let mut no_app: HashMap<String, OwnedVariant> = HashMap::new();
        put(&mut no_app, "width", 1280u32);
        assert!(matches!(
            mirror_start_from(&no_app),
            Err(EnhanceError::InvalidArgs(_))
        ));
        let mut r: HashMap<String, OwnedVariant> = HashMap::new();
        put(&mut r, "width", 900u32);
        assert!(matches!(
            mirror_configure_from("m1", &r),
            Err(EnhanceError::InvalidArgs(_))
        ));
        put(&mut r, "height", 700u32);
        assert_eq!(
            mirror_configure_from("m1", &r).unwrap().resize,
            Some(pb::NewDisplay {
                width: 900,
                height: 700,
                dpi: 0
            })
        );
        let mut c: HashMap<String, OwnedVariant> = HashMap::new();
        let cfg = mirror_configure_from("m1", &c).unwrap();
        assert!(!cfg.has_screen_off && !cfg.request_keyframe);
        put(&mut c, "screen_off", false);
        put(&mut c, "request_keyframe", true);
        put(&mut c, "bitrate", 2_000_000i32);
        let cfg = mirror_configure_from("m1", &c).unwrap();
        assert!(cfg.has_screen_off && !cfg.screen_off && cfg.request_keyframe);
        assert_eq!(cfg.bitrate, 2_000_000);
        assert_eq!(cfg.mirror_id, "m1");
    }

    #[test]
    fn helper_errors_map_to_dbus_errors() {
        assert!(matches!(
            EnhanceError::from(HelperError::NotReady),
            EnhanceError::NotReady(_)
        ));
        assert!(matches!(
            EnhanceError::from(HelperError::Refused("unsupported: no api".into())),
            EnhanceError::NotSupported(_)
        ));
        assert!(matches!(
            EnhanceError::from(HelperError::Refused("busy".into())),
            EnhanceError::Failed(_)
        ));
        assert!(matches!(
            EnhanceError::from(HelperError::Timeout),
            EnhanceError::Failed(_)
        ));
    }
}
