// SPDX-License-Identifier: GPL-3.0-or-later
//! The core engine: owns identity, trust, transport, discovery and the
//! device registry, and exposes the operations the daemon maps to D-Bus.

mod net;
mod notif_flow;
mod pair_flow;
mod state;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tether_proto::v1::envelope::Msg;
use tether_proto::v1::{self as pb, Hello};
use tokio::sync::{broadcast, mpsc, watch};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::blobs::BlobCache;
use crate::device::{
    Device, DeviceKind, Event, Notification, PairState, FORGET_AFTER, REACHABLE_WINDOW,
};
use crate::discovery::{self, Advert, DiscoveryEvent, DiscoverySource};
use crate::error::{Error, Result};
use crate::identity::Identity;
use crate::pairing::{QrPayload, QrSecret};
use crate::paths::Paths;
use crate::session::{FrameHandler, SessionHandle};
use crate::tls::{self, TlsConfigs};
use crate::trust::TrustStore;
use crate::{now_ms, CAPABILITIES};

use state::State;

/// How long a discovery burst lasts after `start_discovery`.
const BURST_DURATION: Duration = Duration::from_secs(10);
/// Minimum spacing between discovery-triggered dials of one device.
const DISCOVERY_DIAL_SPACING: Duration = Duration::from_secs(10);
/// Maximum reconnect backoff.
const MAX_BACKOFF: Duration = Duration::from_secs(60);
/// `last_seen` is only advanced this often by discovery hits (frames always update it).
const LAST_SEEN_GRANULARITY_MS: u64 = 10_000;

/// Static configuration of a [`Core`].
#[derive(Clone, Debug)]
pub struct CoreConfig {
    /// Where identity, trust store and blob cache live.
    pub paths: Paths,
    /// Advertised name.
    pub name: String,
    /// What we are.
    pub kind: DeviceKind,
    /// TCP bind address (`0.0.0.0` also enables an IPv6 listener).
    pub bind: IpAddr,
    /// TCP listen port (0 = ephemeral).
    pub port: u16,
    /// UDP beacon port, `None` disables the beacon.
    pub beacon_port: Option<u16>,
    /// Publish/browse through Avahi.
    pub enable_mdns: bool,
    /// Initially discoverable.
    pub discoverable: bool,
    /// `host[:port]` entries dialled at start.
    pub manual_addresses: Vec<String>,
    /// Capabilities announced in `Hello`.
    pub capabilities: Vec<String>,
    /// Override of the addresses placed into pairing QR codes (tests).
    pub advertise_ips: Option<Vec<IpAddr>>,
    /// Port an inbound peer is assumed to listen on (dial-back hint).
    pub assume_peer_port: Option<u16>,
    /// Informational version string for `Hello`.
    pub app_version: String,
}

impl CoreConfig {
    /// Desktop defaults: port 7360 TCP+UDP, mDNS on, discoverable.
    pub fn new(paths: Paths, name: impl Into<String>) -> Self {
        Self {
            paths,
            name: name.into(),
            kind: DeviceKind::Desktop,
            bind: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            port: tether_proto::DEFAULT_PORT,
            beacon_port: Some(tether_proto::DEFAULT_PORT),
            enable_mdns: true,
            discoverable: true,
            manual_addresses: Vec::new(),
            capabilities: CAPABILITIES.iter().map(|s| s.to_string()).collect(),
            advertise_ips: None,
            assume_peer_port: Some(tether_proto::DEFAULT_PORT),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }

    /// Loopback-only configuration with ephemeral ports and no discovery (tests).
    pub fn loopback(paths: Paths, name: impl Into<String>) -> Self {
        let mut c = Self::new(paths, name);
        c.bind = IpAddr::V4(Ipv4Addr::LOCALHOST);
        c.port = 0;
        c.beacon_port = None;
        c.enable_mdns = false;
        c.advertise_ips = Some(vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]);
        c.assume_peer_port = None;
        c
    }
}

pub(crate) struct Inner {
    cfg: CoreConfig,
    identity: Identity,
    tls: TlsConfigs,
    state: Mutex<State>,
    trust: Mutex<TrustStore>,
    blobs: BlobCache,
    advert_tx: watch::Sender<Advert>,
    cancel: CancellationToken,
    listen_port: u16,
    next_session_id: AtomicU64,
}

/// Handle to a running core. Cheap to clone.
#[derive(Clone)]
pub struct Core {
    inner: Arc<Inner>,
}

impl Core {
    /// Load identity and trust store, bind listeners, start discovery and
    /// background tasks.
    pub async fn start(cfg: CoreConfig) -> Result<Self> {
        tls::ensure_provider();
        std::fs::create_dir_all(&cfg.paths.data_dir)?;
        let identity = Identity::load_or_create(&cfg.paths.data_dir)?;
        let tls = tls::build(&identity)?;
        let trust = TrustStore::load(&cfg.paths.trusted_file())?;
        let blobs = BlobCache::new(&cfg.paths.blobs_dir())?;
        let listeners = net::bind_listeners(cfg.bind, cfg.port).await?;
        let listen_port = listeners
            .first()
            .and_then(|l| l.local_addr().ok())
            .map(|a| a.port())
            .ok_or_else(|| Error::Io(std::io::Error::other("no listener bound")))?;

        let mut state = State::new(cfg.name.clone(), cfg.discoverable);
        for t in trust.all() {
            let rec = state.devices.ensure(&t.id);
            rec.device.name = t.name.clone();
            rec.device.kind = t.kind.parse().unwrap_or(DeviceKind::Unknown);
            rec.device.paired = true;
            rec.device.pair_state = PairState::Paired;
            rec.next_dial = Some(Instant::now());
        }

        let (advert_tx, advert_rx) = watch::channel(Advert {
            device_id: identity.device_id().to_string(),
            name: cfg.name.clone(),
            kind: cfg.kind,
            port: listen_port,
            discoverable: cfg.discoverable,
            burst_until: None,
        });

        info!(
            "tether core: id {} name {:?} listening on TCP port {}",
            identity.device_id(),
            cfg.name,
            listen_port
        );

        let inner = Arc::new(Inner {
            cfg,
            identity,
            tls,
            state: Mutex::new(state),
            trust: Mutex::new(trust),
            blobs,
            advert_tx,
            cancel: CancellationToken::new(),
            listen_port,
            next_session_id: AtomicU64::new(1),
        });

        for l in listeners {
            tokio::spawn(net::accept_loop(inner.clone(), l));
        }

        let (disc_tx, disc_rx) = mpsc::channel::<DiscoveryEvent>(64);
        if inner.cfg.enable_mdns {
            tokio::spawn(discovery::avahi::run(
                advert_rx.clone(),
                disc_tx.clone(),
                inner.cancel.clone(),
            ));
        }
        if let Some(port) = inner.cfg.beacon_port {
            tokio::spawn(discovery::beacon::run(
                port,
                advert_rx.clone(),
                disc_tx.clone(),
                inner.cancel.clone(),
            ));
        }
        tokio::spawn(Inner::discovery_loop(inner.clone(), disc_rx));
        tokio::spawn(Inner::ticker(inner.clone()));

        let core = Core { inner };
        for addr in core.inner.cfg.manual_addresses.clone() {
            if let Err(e) = core.add_manual_address(&addr).await {
                warn!("ignoring manual address {addr:?}: {e}");
            }
        }
        Ok(core)
    }

    /// Our device id.
    pub fn self_id(&self) -> &str {
        self.inner.identity.device_id()
    }
    /// Our identity.
    pub fn identity(&self) -> &Identity {
        &self.inner.identity
    }
    /// Actual TCP listen port.
    pub fn listen_port(&self) -> u16 {
        self.inner.listen_port
    }
    /// Our kind.
    pub fn kind(&self) -> DeviceKind {
        self.inner.cfg.kind
    }
    /// Subscribe to the event bus.
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.inner.lock().devices.subscribe()
    }
    /// Current advertised name.
    pub fn name(&self) -> String {
        self.inner.lock().name.clone()
    }
    /// Change the advertised name (mDNS and beacons update immediately).
    pub fn set_name(&self, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        self.inner.lock().name = name.to_string();
        self.inner.update_advert();
    }
    /// Whether we publish mDNS + beacons.
    pub fn discoverable(&self) -> bool {
        self.inner.lock().discoverable
    }
    /// Toggle publishing.
    pub fn set_discoverable(&self, on: bool) {
        self.inner.lock().discoverable = on;
        self.inner.update_advert();
    }
    /// Burst beacons for a few seconds.
    pub fn start_discovery(&self) {
        let until = Instant::now() + BURST_DURATION;
        self.inner
            .advert_tx
            .send_modify(|a| a.burst_until = Some(until));
    }
    /// End a beacon burst.
    pub fn stop_discovery(&self) {
        self.inner.advert_tx.send_modify(|a| a.burst_until = None);
    }

    /// All known devices.
    pub fn devices(&self) -> Vec<Device> {
        self.inner.lock().devices.list()
    }
    /// One device.
    pub fn device(&self, id: &str) -> Option<Device> {
        self.inner.lock().devices.get(id)
    }
    /// Currently visible notifications of a device.
    pub fn notifications(&self, id: &str) -> Vec<Notification> {
        self.inner
            .lock()
            .devices
            .record(id)
            .map(|r| r.notifications.values().cloned().collect())
            .unwrap_or_default()
    }

    /// Resolve `host[:port]`, remember it and dial it in the background.
    /// Returns the resolved addresses.
    pub async fn add_manual_address(&self, address: &str) -> Result<Vec<SocketAddr>> {
        let addrs = net::resolve_address(address).await?;
        {
            let mut st = self.inner.lock();
            for a in &addrs {
                if !st.manual_addrs.contains(a) {
                    st.manual_addrs.push(*a);
                }
            }
        }
        for addr in addrs.clone() {
            let inner = self.inner.clone();
            tokio::spawn(async move {
                match inner.dial_addr(addr).await {
                    Ok(h) => info!(
                        "manual address {addr}: connected to {} ({})",
                        h.peer.name,
                        &h.peer.device_id[..8]
                    ),
                    Err(e) => debug!("manual address {addr}: {e}"),
                }
            });
        }
        Ok(addrs)
    }

    /// Dial a device's known addresses now.
    pub fn connect(&self, id: &str) -> Result<()> {
        if self.inner.lock().devices.get(id).is_none() {
            return Err(Error::UnknownDevice(id.into()));
        }
        let inner = self.inner.clone();
        let id = id.to_string();
        tokio::spawn(async move {
            let _ = inner.connect_device(&id).await;
        });
        Ok(())
    }

    /// Close the device's session and hold off automatic reconnects for a minute.
    pub fn disconnect(&self, id: &str) -> Result<()> {
        let mut st = self.inner.lock();
        let rec = st
            .devices
            .record_mut(id)
            .ok_or_else(|| Error::UnknownDevice(id.into()))?;
        rec.next_dial = Some(Instant::now() + MAX_BACKOFF);
        rec.backoff = MAX_BACKOFF;
        if let Some(s) = st.session_for(id) {
            s.close_after_flush();
        }
        Ok(())
    }

    /// Send an arbitrary frame to a connected device.
    pub fn send(&self, id: &str, msg: Msg) -> Result<()> {
        let s = self
            .inner
            .lock()
            .session_for(id)
            .ok_or_else(|| Error::NotConnected(id.into()))?;
        if s.send(msg) {
            Ok(())
        } else {
            Err(Error::NotConnected(id.into()))
        }
    }

    /// Ask the phone to fire a notification action (`index == -1` opens it).
    pub fn activate_notification(
        &self,
        id: &str,
        key: &str,
        index: i32,
        reply_text: &str,
    ) -> Result<()> {
        self.send(
            id,
            Msg::NotificationAction(pb::NotificationActionRequest {
                key: key.to_string(),
                index,
                reply_text: reply_text.to_string(),
            }),
        )
    }

    /// Ask the phone to dismiss a notification.
    pub fn dismiss_notification(&self, id: &str, key: &str) -> Result<()> {
        self.send(
            id,
            Msg::NotificationDismiss(pb::NotificationDismiss {
                key: key.to_string(),
            }),
        )
    }

    /// Begin pairing with a device (dials it if necessary).
    pub async fn request_pair(&self, id: &str) -> Result<()> {
        self.inner.request_pair(id, None).await
    }

    /// Begin pairing using a secret scanned from the peer's QR code.
    pub async fn request_pair_with_qr(&self, id: &str, secret: &[u8]) -> Result<()> {
        self.inner.request_pair(id, Some(secret.to_vec())).await
    }

    /// The local user confirmed the SAS.
    pub fn confirm_pair(&self, id: &str) -> Result<()> {
        self.inner.confirm_pair(id)
    }

    /// The local user rejected the SAS.
    pub fn reject_pair(&self, id: &str) -> Result<()> {
        self.inner.reject_pair(id)
    }

    /// Remove the trusted record and tell the peer.
    pub fn unpair(&self, id: &str) -> Result<()> {
        self.inner.unpair(id)
    }

    /// Create a new single-use QR secret and return the `tether://pair` URI.
    pub fn generate_pairing_qr(&self) -> String {
        let secret = QrSecret::generate();
        let ips = self.inner.cfg.advertise_ips.clone().unwrap_or_else(|| {
            discovery::local_ipv4_addresses()
                .into_iter()
                .map(IpAddr::V4)
                .collect()
        });
        let port = self.inner.listen_port;
        let mut st = self.inner.lock();
        let payload = QrPayload {
            version: tether_proto::PROTOCOL_VERSION,
            device_id: self.inner.identity.device_id().to_string(),
            name: st.name.clone(),
            addrs: ips
                .into_iter()
                .map(|ip| SocketAddr::new(ip, port))
                .collect(),
            secret: secret.bytes().to_vec(),
        };
        st.qr = Some(secret);
        payload.to_uri()
    }

    /// Invalidate the current QR secret.
    pub fn cancel_pairing_qr(&self) {
        self.inner.lock().qr = None;
    }

    /// Stop everything: close sessions, withdraw mDNS, stop listening.
    pub fn shutdown(&self) {
        let sessions: Vec<Arc<SessionHandle>> = {
            let mut st = self.inner.lock();
            st.shutting_down = true;
            st.sessions.values().cloned().collect()
        };
        self.inner.advert_tx.send_modify(|a| a.discoverable = false);
        for s in sessions {
            s.close_after_flush();
        }
        self.inner.cancel.cancel();
    }
}

impl Inner {
    pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(crate) fn next_session_id(&self) -> u64 {
        self.next_session_id.fetch_add(1, Ordering::Relaxed)
    }

    pub(crate) fn our_hello(&self) -> Hello {
        Hello {
            device_id: self.identity.device_id().to_string(),
            name: self.lock().name.clone(),
            kind: self.cfg.kind.to_proto(),
            protocol_version: tether_proto::PROTOCOL_VERSION,
            capabilities: self.cfg.capabilities.clone(),
            app_version: self.cfg.app_version.clone(),
        }
    }

    fn update_advert(&self) {
        let (name, discoverable) = {
            let st = self.lock();
            (st.name.clone(), st.discoverable)
        };
        self.advert_tx.send_modify(|a| {
            a.name = name;
            a.discoverable = discoverable;
        });
    }

    /// Register a session that completed `Hello`. Returns false if it must be
    /// dropped quietly because a preferred duplicate exists.
    pub(crate) fn attach(&self, handle: &Arc<SessionHandle>) -> bool {
        let mut st = self.lock();
        if st.shutting_down {
            return false;
        }
        let peer = handle.peer.device_id.clone();
        if let Some(old_sid) = st.by_device.get(&peer).copied() {
            if let Some(old) = st.sessions.get(&old_sid).cloned() {
                if old.is_closed() {
                    st.sessions.remove(&old_sid);
                } else {
                    let we_are_smaller = self.identity.device_id() < peer.as_str();
                    let preferred = if we_are_smaller {
                        crate::session::Direction::Outbound
                    } else {
                        crate::session::Direction::Inbound
                    };
                    let keep_new =
                        old.direction == handle.direction || handle.direction == preferred;
                    if keep_new {
                        debug!(
                            "duplicate session to {}: replacing session {} with {}",
                            &peer[..8],
                            old.id,
                            handle.id
                        );
                        old.close();
                        st.sessions.remove(&old_sid);
                    } else {
                        debug!(
                            "duplicate session to {}: dropping new session {} quietly",
                            &peer[..8],
                            handle.id
                        );
                        return false;
                    }
                }
            }
        }
        st.sessions.insert(handle.id, handle.clone());
        st.by_device.insert(peer.clone(), handle.id);
        let assume_port = self.cfg.assume_peer_port;
        let rec = st.devices.ensure(&peer);
        rec.device.connected = true;
        rec.device.name = handle.peer.name.clone();
        if handle.peer.kind != DeviceKind::Unknown {
            rec.device.kind = handle.peer.kind;
        }
        rec.device.capabilities = handle.peer.capabilities.clone();
        rec.device.last_seen = now_ms();
        rec.device.paired = handle.is_paired();
        if rec.device.paired && rec.device.pair_state == PairState::None {
            rec.device.pair_state = PairState::Paired;
        }
        rec.backoff = Duration::from_secs(1);
        rec.next_dial = None;
        match handle.direction {
            crate::session::Direction::Outbound => rec.remember_addr(handle.remote),
            crate::session::Direction::Inbound => {
                if let Some(p) = assume_port {
                    rec.remember_addr(SocketAddr::new(handle.remote.ip(), p));
                }
            }
        }
        if !handle.is_paired() && st.pending_unpair.remove(&peer) {
            info!("delivering pending Unpair to {}", &peer[..8]);
            handle.send(Msg::Unpair(pb::Unpair {}));
        }
        info!(
            "session {} up: {} ({}) {:?} {} paired={}",
            handle.id,
            handle.peer.name,
            &peer[..8],
            handle.direction,
            handle.remote,
            handle.is_paired()
        );
        st.devices.changed(&peer);
        true
    }

    fn detach(&self, handle: &Arc<SessionHandle>) {
        let mut st = self.lock();
        st.sessions.remove(&handle.id);
        let peer = handle.peer.device_id.clone();
        if st.by_device.get(&peer) != Some(&handle.id) {
            return;
        }
        st.by_device.remove(&peer);
        info!(
            "session {} down: {} ({})",
            handle.id,
            handle.peer.name,
            &peer[..8]
        );
        if let Some(ctx) = st.pairings.get(&peer) {
            if ctx.session_id == handle.id {
                st.pairings.remove(&peer);
                st.devices.emit(Event::PairingFinished {
                    device_id: peer.clone(),
                    success: false,
                    reason: "disconnected".into(),
                });
                if let Some(rec) = st.devices.record_mut(&peer) {
                    rec.device.sas = None;
                    rec.device.pair_state = if rec.device.paired {
                        PairState::Paired
                    } else {
                        PairState::None
                    };
                }
            }
        }
        st.pending_notifs.retain(|(d, _), _| d != &peer);
        for set in st.pending_icons.values_mut() {
            set.retain(|(d, _)| d != &peer);
        }
        if let Some(rec) = st.devices.record_mut(&peer) {
            rec.device.connected = false;
            rec.notifications.clear();
            if rec.device.paired {
                rec.backoff = Duration::from_secs(1);
                rec.next_dial = Some(Instant::now() + Duration::from_secs(1));
            }
        }
        st.devices.changed(&peer);
    }

    async fn discovery_loop(self: Arc<Self>, mut rx: mpsc::Receiver<DiscoveryEvent>) {
        loop {
            tokio::select! {
                _ = self.cancel.cancelled() => return,
                ev = rx.recv() => {
                    let Some(ev) = ev else { return };
                    self.on_discovery(ev);
                }
            }
        }
    }

    fn on_discovery(self: &Arc<Self>, ev: DiscoveryEvent) {
        if ev.device_id == self.identity.device_id() {
            return;
        }
        let should_dial = {
            let mut st = self.lock();
            if st.shutting_down {
                return;
            }
            let is_new = st.devices.get(&ev.device_id).is_none();
            let already_dialing = st.dialing.contains(&ev.device_id);
            let rec = st.devices.ensure(&ev.device_id);
            if is_new {
                info!(
                    "discovered {} ({}) via {:?} at {:?}",
                    ev.name,
                    &ev.device_id[..8],
                    ev.source,
                    ev.addrs
                );
            }
            let before = rec.device.clone();
            if !ev.name.is_empty() && !rec.device.connected {
                rec.device.name = ev.name.clone();
            }
            if ev.kind != DeviceKind::Unknown && !rec.device.connected {
                rec.device.kind = ev.kind;
            }
            for a in &ev.addrs {
                rec.remember_addr(*a);
            }
            rec.last_discovered = Some(Instant::now());
            rec.device.reachable = true;
            let now = now_ms();
            // Avoid a PropertiesChanged storm: only bump LastSeen every few seconds.
            if now.saturating_sub(rec.device.last_seen) >= LAST_SEEN_GRANULARITY_MS {
                rec.device.last_seen = now;
            }
            let dial = rec.device.paired
                && !rec.device.connected
                && !already_dialing
                && rec
                    .last_dial
                    .is_none_or(|t| t.elapsed() > DISCOVERY_DIAL_SPACING)
                && ev.source != DiscoverySource::Manual;
            if is_new || before != rec.device {
                st.devices.changed(&ev.device_id);
            }
            dial
        };
        if should_dial {
            let inner = self.clone();
            tokio::spawn(async move {
                let _ = inner.connect_device(&ev.device_id).await;
            });
        }
    }

    /// Periodic housekeeping: reachability decay, reconnects, forgetting idle
    /// unpaired devices, QR expiry.
    async fn ticker(self: Arc<Self>) {
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                _ = self.cancel.cancelled() => return,
                _ = interval.tick() => {}
            }
            let now = Instant::now();
            let now_unix = now_ms();
            let mut to_dial = Vec::new();
            let mut to_forget = Vec::new();
            {
                let mut st = self.lock();
                if st.shutting_down {
                    return;
                }
                let dialing = st.dialing.clone();
                let pairing_ids: Vec<String> = st.pairings.keys().cloned().collect();
                let mut changed = Vec::new();
                for rec in st.devices.records_mut() {
                    let reachable = rec
                        .last_discovered
                        .is_some_and(|t| now.duration_since(t) < REACHABLE_WINDOW);
                    if reachable != rec.device.reachable {
                        rec.device.reachable = reachable;
                        changed.push(rec.device.id.clone());
                    }
                    if rec.device.paired
                        && !rec.device.connected
                        && !dialing.contains(&rec.device.id)
                    {
                        let due = rec.next_dial.is_none_or(|t| t <= now);
                        if due && !rec.device.addrs.is_empty() {
                            to_dial.push(rec.device.id.clone());
                            rec.next_dial = Some(now + rec.backoff);
                            rec.backoff = (rec.backoff * 2).min(MAX_BACKOFF);
                        }
                    }
                    let idle_ms = now_unix.saturating_sub(rec.device.last_seen);
                    if !rec.device.paired
                        && !rec.device.connected
                        && !pairing_ids.contains(&rec.device.id)
                        && !dialing.contains(&rec.device.id)
                        && idle_ms > FORGET_AFTER.as_millis() as u64
                    {
                        to_forget.push(rec.device.id.clone());
                    }
                }
                for id in changed {
                    st.devices.changed(&id);
                }
                for id in &to_forget {
                    st.devices.remove(id);
                }
                if st.qr.as_ref().is_some_and(|q| !q.is_valid()) {
                    st.qr = None;
                }
            }
            for id in to_dial {
                let inner = self.clone();
                tokio::spawn(async move {
                    let _ = inner.connect_device(&id).await;
                });
            }
        }
    }
}

impl FrameHandler for Arc<Inner> {
    fn on_frame(&self, session: &Arc<SessionHandle>, msg: Msg) {
        if !session.is_paired() && !crate::session::is_allowed_unpaired(&msg) {
            // The peer still believes we are paired (typically we unpaired while it
            // was offline). Tell it once and ignore the frame; closing would only make
            // it redial in a tight loop (docs/protocol.md, "Stale trust").
            if session.notify_unpaired_once() {
                info!(
                    "unpaired peer {} sent {}; replying Unpair",
                    &session.peer.device_id[..8],
                    crate::session::msg_name(Some(&msg))
                );
                session.send(Msg::Unpair(pb::Unpair {}));
            }
            return;
        }
        {
            let mut st = self.lock();
            if let Some(rec) = st.devices.record_mut(&session.peer.device_id) {
                rec.device.last_seen = now_ms();
            }
        }
        match msg {
            Msg::Hello(_) => debug!(
                "ignoring duplicate Hello from {}",
                &session.peer.device_id[..8]
            ),
            Msg::Ping(p) => {
                session.send(Msg::Pong(pb::Pong { ts_ms: p.ts_ms }));
            }
            Msg::Pong(_) => {}
            Msg::PairRequest(r) => self.on_pair_request(session, r),
            Msg::PairResponse(r) => self.on_pair_response(session, r),
            Msg::PairConfirm(_) => self.on_pair_confirm(session),
            Msg::PairReject(r) => self.on_pair_reject(session, r.reason),
            Msg::Unpair(_) => self.on_unpair_received(session),
            Msg::DeviceInfo(i) => self.on_device_info(session, i),
            Msg::Battery(b) => self.on_battery(session, b),
            Msg::NotificationPosted(n) => self.on_notification_posted(session, n),
            Msg::NotificationRemoved(n) => self.on_notification_removed(session, n),
            Msg::NotificationAction(a) => {
                let st = self.lock();
                st.devices.emit(Event::NotificationActionRequested {
                    device_id: session.peer.device_id.clone(),
                    key: a.key,
                    index: a.index,
                    reply_text: a.reply_text,
                });
            }
            Msg::NotificationDismiss(d) => {
                let st = self.lock();
                st.devices.emit(Event::NotificationDismissRequested {
                    device_id: session.peer.device_id.clone(),
                    key: d.key,
                });
            }
            Msg::BlobRequest(r) => self.on_blob_request(session, r),
            Msg::Blob(b) => self.on_blob(session, b),
            Msg::StreamOpen(_) => {
                warn!("StreamOpen on the control connection is not supported in M1; ignoring")
            }
        }
    }

    fn on_closed(&self, session: &Arc<SessionHandle>) {
        self.detach(session);
    }
}
