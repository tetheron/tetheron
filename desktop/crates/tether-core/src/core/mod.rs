// SPDX-License-Identifier: GPL-3.0-or-later
//! The core engine: owns identity, trust, transport, discovery and the
//! device registry, and exposes the operations the daemon maps to D-Bus.

mod call_flow;
mod enhance_flow;
mod feature_flow;
mod net;
mod notif_flow;
mod pair_flow;
mod state;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tether_proto::v1::envelope::Msg;
use tether_proto::v1::{self as pb, Hello};
use tokio::sync::{broadcast, mpsc, watch};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::blobs::{is_hash, BlobCache};
use crate::device::{
    Device, DeviceKind, Event, Notification, PairState, PeerRequest, FORGET_AFTER, REACHABLE_WINDOW,
};
use crate::discovery::{self, Advert, DiscoveryEvent, DiscoverySource};
use crate::error::{Error, Result};
use crate::identity::Identity;
use crate::limits::{admit_unpaired, sanitize_name, Admission, HandshakeGate, UnpairedSession};
use crate::pairing::short_id;
use crate::pairing::{QrPayload, QrSecret};
use crate::paths::Paths;
use crate::session::{required_capability, FrameHandler, SessionHandle};
use crate::streams::{ExpectedStream, OutgoingStream, StreamCounts, StreamManager, WHOLE_TRANSFER};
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
/// A peer that sent `Disconnect` closes the connection itself; if it has not
/// done so after this long we close it.
const DISCONNECT_GRACE: Duration = Duration::from_secs(5);
/// Hold reason used for a daemon or app that is exiting (discovery may lift it).
pub const HOLD_REASON_SHUTDOWN: &str = "shutdown";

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
    pub(crate) streams: StreamManager,
    advert_tx: watch::Sender<Advert>,
    cancel: CancellationToken,
    listen_port: u16,
    next_session_id: AtomicU64,
    /// Accepted connections that have not sent their first frame yet.
    handshakes: HandshakeGate,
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
            streams: StreamManager::default(),
            advert_tx,
            cancel: CancellationToken::new(),
            listen_port,
            next_session_id: AtomicU64::new(1),
            handshakes: HandshakeGate::default(),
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
                        short_id(&h.peer.device_id)
                    ),
                    Err(e) => debug!("manual address {addr}: {e}"),
                }
            });
        }
        Ok(addrs)
    }

    /// Our directories.
    pub fn paths(&self) -> &Paths {
        &self.inner.cfg.paths
    }

    /// Dial a device's known addresses now. Clears a hold (ADR-0012).
    pub fn connect(&self, id: &str) -> Result<()> {
        {
            let mut st = self.inner.lock();
            let rec = st
                .devices
                .record_mut(id)
                .ok_or_else(|| Error::UnknownDevice(id.into()))?;
            if rec.release_hold() {
                info!("hold on {} lifted by Connect", short_id(id));
            }
            rec.backoff = Duration::from_secs(1);
            rec.next_dial = None;
            rec.misdial_until = None;
            st.devices.changed(id);
        }
        let inner = self.inner.clone();
        let id = id.to_string();
        tokio::spawn(async move {
            let _ = inner.connect_device(&id).await;
        });
        Ok(())
    }

    /// User-initiated disconnect (ADR-0012): send `Disconnect{hold_seconds =
    /// 0, reason = "user"}`, close, and hold (no automatic redials until
    /// [`Core::connect`], a new pairing or an inbound session from the peer).
    /// Against a peer without the `disconnect` capability the session is just
    /// closed and redials back off for a minute.
    pub fn disconnect(&self, id: &str) -> Result<()> {
        let mut st = self.inner.lock();
        let session = st.session_for(id);
        let rec = st
            .devices
            .record_mut(id)
            .ok_or_else(|| Error::UnknownDevice(id.into()))?;
        match session {
            Some(s) if s.is_paired() && s.has_capability("disconnect") => {
                s.send(Msg::Disconnect(pb::Disconnect {
                    hold_seconds: 0,
                    reason: "user".into(),
                }));
                s.close_after_flush();
                rec.hold(0, "user");
                info!("disconnected from {} (held)", short_id(id));
            }
            Some(s) => {
                rec.next_dial = Some(Instant::now() + MAX_BACKOFF);
                rec.backoff = MAX_BACKOFF;
                s.close_after_flush();
                info!(
                    "disconnected from {} (peer lacks `disconnect`; 60 s backoff)",
                    short_id(id)
                );
            }
            None => {
                rec.hold(0, "user");
            }
        }
        st.devices.changed(id);
        Ok(())
    }

    /// Whether the peer's current session announced `capability`.
    pub fn peer_has_capability(&self, id: &str, capability: &str) -> bool {
        self.inner
            .lock()
            .session_for(id)
            .is_some_and(|s| s.has_capability(capability))
    }

    /// `Hello.app_version` of the connected peer `id`; informational.
    pub fn peer_app_version(&self, id: &str) -> Option<String> {
        self.inner
            .lock()
            .session_for(id)
            .map(|s| s.peer.app_version.clone())
    }

    /// Send a frame to a connected device. Fails with [`Error::Unsupported`]
    /// when the peer did not announce the capability the frame needs.
    pub fn send(&self, id: &str, msg: Msg) -> Result<()> {
        let s = self
            .inner
            .lock()
            .session_for(id)
            .ok_or_else(|| Error::NotConnected(id.into()))?;
        if let Some(cap) = required_capability(&msg) {
            if !s.has_capability(cap) {
                return Err(Error::Unsupported(cap.to_string()));
            }
        }
        if s.send(msg) {
            Ok(())
        } else {
            Err(Error::NotConnected(id.into()))
        }
    }

    /// Queue a secondary stream to `id` (ADR-0014). The peer must announce
    /// `streams`. Progress and completion arrive as
    /// [`Event::StreamProgress`] / [`Event::StreamFinished`].
    pub fn send_stream(&self, id: &str, stream: OutgoingStream) -> Result<()> {
        if !self.peer_has_capability(id, "streams") {
            return Err(Error::Unsupported("streams".into()));
        }
        self.inner.send_stream(id, stream)
    }

    /// Announce that a feature expects an inbound stream from `id`. A stream
    /// that already arrived (held up to 10 s) starts at once.
    pub fn expect_stream(&self, id: &str, expected: ExpectedStream) {
        self.inner.expect_stream(id, expected);
    }

    /// Cancel streams of a transfer locally and tell the peer
    /// (`index == u32::MAX` cancels the whole transfer).
    pub fn cancel_transfer(&self, id: &str, ref_id: &str, index: u32, reason: &str) {
        self.inner.cancel_stream(id, ref_id, index, reason, true);
    }

    /// Drop local expectations / running streams of a transfer without
    /// notifying the peer.
    pub fn forget_transfer(&self, id: &str, ref_id: &str) {
        self.inner
            .cancel_stream(id, ref_id, WHOLE_TRANSFER, "user", false);
    }

    /// Stream counters for a peer (running, queued, held).
    pub fn stream_counts(&self, id: &str) -> StreamCounts {
        self.inner.streams.counts(id)
    }

    /// Cached path of a blob, if present.
    pub fn blob_path(&self, hash: &str) -> Option<PathBuf> {
        self.inner.blobs.get(hash)
    }

    /// Return the cached blob, or request it from `id` (at most one request in
    /// flight per hash); [`Event::BlobReceived`] follows when it arrives.
    pub fn request_blob(&self, id: &str, hash: &str) -> Result<Option<PathBuf>> {
        if !is_hash(hash) {
            return Err(Error::Protocol("blob hash is not 64 lowercase hex".into()));
        }
        if let Some(p) = self.inner.blobs.get(hash) {
            return Ok(Some(p));
        }
        if self.inner.blobs.begin_request(hash) {
            if let Err(e) = self.send(
                id,
                Msg::BlobRequest(pb::BlobRequest {
                    hash: hash.to_string(),
                }),
            ) {
                self.inner.blobs.finish_request(hash);
                return Err(e);
            }
        }
        Ok(None)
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

    /// Stop everything: tell paired peers we are exiting
    /// (`Disconnect{reason = "shutdown"}`), close sessions, withdraw mDNS,
    /// stop listening.
    pub fn shutdown(&self) {
        let sessions: Vec<Arc<SessionHandle>> = {
            let mut st = self.inner.lock();
            st.shutting_down = true;
            st.sessions.values().cloned().collect()
        };
        self.inner.advert_tx.send_modify(|a| a.discoverable = false);
        for s in sessions {
            if s.is_paired() && s.has_capability("disconnect") {
                s.send(Msg::Disconnect(pb::Disconnect {
                    hold_seconds: 0,
                    reason: HOLD_REASON_SHUTDOWN.into(),
                }));
            }
            s.close_after_flush();
        }
        self.inner.cancel.cancel();
    }
}

impl Inner {
    pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Whether a certificate fingerprint is in the trust store.
    pub(crate) fn is_trusted(&self, device_id: &str) -> bool {
        self.trust
            .lock()
            .map(|t| t.contains(device_id))
            .unwrap_or(false)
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

    /// Remember that `peer` is reachable at `ip` on the assumed listen port
    /// (used when a stream connection arrives from a peer we never dialled).
    pub(crate) fn note_peer_addr(&self, peer: &str, ip: IpAddr) {
        let Some(port) = self.cfg.assume_peer_port else {
            return;
        };
        let mut st = self.lock();
        if let Some(rec) = st.devices.record_mut(peer) {
            let addr = SocketAddr::new(ip, port);
            if rec.device.addrs.first() != Some(&addr) {
                rec.remember_addr(addr);
                st.devices.changed(peer);
            }
        }
    }

    /// Register a session that completed `Hello`. Returns false if it must be
    /// dropped quietly because a preferred duplicate exists, or because it is
    /// unpaired and there is no room for it.
    pub(crate) fn attach(&self, handle: &Arc<SessionHandle>) -> bool {
        let mut st = self.lock();
        if st.shutting_down {
            return false;
        }
        let peer = handle.peer.device_id.clone();
        // Cap on unpaired sessions that peers open to us (crate::limits,
        // protocol.md "Limits before pairing"). Sessions with a trusted peer
        // never count and are never replaced. Neither do sessions we dialled
        // ourselves, as the protocol says: those exist because the user asked
        // (manual address, pairing request) or because we redialled a paired
        // device, and a stranger must not be able to push them out.
        //
        // Replacing an idle unpaired session is harmless for a real device:
        // nothing but pairing runs on such a session, `request_pair` dials
        // again when there is none, and a phone that wants to pair connects
        // (as the newest session) and sends its request at once.
        let inbound = crate::session::Direction::Inbound;
        let admission = if handle.is_paired() || handle.direction != inbound {
            Admission::Admit
        } else {
            let existing: Vec<UnpairedSession> = st
                .sessions
                .values()
                .filter(|s| {
                    s.direction == inbound
                        && !s.is_paired()
                        && !s.is_closed()
                        && s.peer.device_id != peer
                })
                .map(|s| UnpairedSession {
                    id: s.id,
                    ip: s.remote.ip(),
                    established: s.established,
                    pairing: st.pairings.values().any(|c| c.session_id == s.id),
                })
                .collect();
            admit_unpaired(&existing, handle.remote.ip())
        };
        if admission == Admission::Refuse {
            info!(
                "unpaired session {} from {} ({}) refused: all unpaired sessions are pairing",
                handle.id,
                handle.remote,
                short_id(&peer)
            );
            return false;
        }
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
                            short_id(&peer),
                            old.id,
                            handle.id
                        );
                        // A pairing in progress on the old connection continues on the new
                        // one (same peer certificate); otherwise `detach` would fail it.
                        if let Some(ctx) = st.pairings.get_mut(&peer) {
                            if ctx.session_id == old_sid {
                                ctx.session_id = handle.id;
                            }
                        }
                        old.close();
                        st.sessions.remove(&old_sid);
                    } else {
                        debug!(
                            "duplicate session to {}: dropping new session {} quietly",
                            short_id(&peer),
                            handle.id
                        );
                        return false;
                    }
                }
            }
        }
        if let Admission::Replace(old_sid) = admission {
            if let Some(old) = st.sessions.get(&old_sid) {
                info!(
                    "unpaired session {} ({}) closed to make room for {} ({})",
                    old.id,
                    short_id(&old.peer.device_id),
                    handle.id,
                    short_id(&peer)
                );
                // `detach` cleans up when its tasks have stopped.
                old.close();
            }
        }
        st.sessions.insert(handle.id, handle.clone());
        st.by_device.insert(peer.clone(), handle.id);
        let assume_port = self.cfg.assume_peer_port;
        if st.devices.get(&peer).is_none() {
            st.trim_idle_devices(&peer);
        }
        let rec = st.devices.ensure(&peer);
        rec.misdial_until = None;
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
        if rec.release_hold() {
            info!(
                "hold on {} lifted by {:?} session",
                short_id(&peer),
                handle.direction
            );
        }
        match handle.direction {
            crate::session::Direction::Outbound => rec.remember_addr(handle.remote),
            crate::session::Direction::Inbound => {
                if let Some(p) = assume_port {
                    rec.remember_addr(SocketAddr::new(handle.remote.ip(), p));
                }
            }
        }
        if handle.is_paired() && handle.has_capability("deviceinfo") {
            // Trust can be one-sided: pairing completes on each side when its
            // last `PairConfirm` arrives, and a connection lost in between
            // leaves one record. A frame that only a paired session may carry
            // settles it on every connection: a peer that does not trust us
            // answers `Unpair` ("Stale trust") and we drop our record. Nothing
            // else is certain to be sent (features depend on settings and on
            // the peer's permissions). `deviceinfo` is announced by every
            // version; a phone that is paired ignores a desktop's `DeviceInfo`.
            handle.send(Msg::DeviceInfo(pb::DeviceInfo {
                os_version: std::env::consts::OS.to_string(),
                ..Default::default()
            }));
        }
        if !handle.is_paired() && st.pending_unpair.remove(&peer) {
            info!("delivering pending Unpair to {}", short_id(&peer));
            handle.send(Msg::Unpair(pb::Unpair {}));
        }
        info!(
            "session {} up: {} ({}) {:?} {} paired={}",
            handle.id,
            handle.peer.name,
            short_id(&peer),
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
            short_id(&peer)
        );
        if st
            .pairings
            .get(&peer)
            .is_some_and(|ctx| ctx.session_id == handle.id)
        {
            pair_flow::fail(&mut st, &peer, crate::pairing::REASON_DISCONNECTED);
        }
        st.pending_notifs.retain(|(d, _), _| d != &peer);
        for set in st.pending_icons.values_mut() {
            set.retain(|(d, _)| d != &peer);
        }
        if let Some(rec) = st.devices.record_mut(&peer) {
            rec.device.connected = false;
            rec.notifications.clear();
            if rec.device.paired && !rec.device.held {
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
            // Beacons and mDNS records are anybody's text: clean the name, and
            // make room in the table before a new id gets a record.
            let name = sanitize_name(&ev.name);
            if is_new {
                st.trim_idle_devices(&ev.device_id);
            }
            let rec = st.devices.ensure(&ev.device_id);
            if is_new {
                info!(
                    "discovered {} ({}) via {:?} at {:?}",
                    name,
                    short_id(&ev.device_id),
                    ev.source,
                    ev.addrs
                );
            }
            let before = rec.device.clone();
            if !name.is_empty() && !rec.device.connected {
                rec.device.name = name;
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
            // A held device is not dialled on discovery hints (ADR-0012), except
            // after a `shutdown` hold, which discovery is allowed to lift.
            let hold_blocks = rec.device.held && rec.hold_reason != HOLD_REASON_SHUTDOWN;
            let dial = rec.device.paired
                && !rec.device.connected
                && !hold_blocks
                && !already_dialing
                && rec.misdial_until.is_none_or(|t| t <= Instant::now())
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
                    if rec.hold_expired(now) {
                        rec.release_hold();
                        changed.push(rec.device.id.clone());
                    }
                    if rec.device.paired
                        && !rec.device.connected
                        && !rec.device.held
                        && !dialing.contains(&rec.device.id)
                    {
                        let due = rec.next_dial.is_none_or(|t| t <= now)
                            && rec.misdial_until.is_none_or(|t| t <= now);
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
                st.pair_limiter.purge(now);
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
            // it redial in a tight loop (docs/reference/protocol.md, "Stale trust").
            if session.notify_unpaired_once() {
                info!(
                    "unpaired peer {} sent {}; replying Unpair",
                    short_id(&session.peer.device_id),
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
        let peer = session.peer.device_id.clone();
        let request = |st: &MutexGuard<'_, State>, request: PeerRequest| {
            st.devices.emit(Event::PeerRequest {
                device_id: peer.clone(),
                request,
            });
        };
        match msg {
            Msg::Hello(_) => debug!(
                "ignoring duplicate Hello from {}",
                short_id(&session.peer.device_id)
            ),
            Msg::Ping(p) => {
                session.send(Msg::Pong(pb::Pong { ts_ms: p.ts_ms }));
            }
            Msg::Pong(_) => {}
            Msg::Disconnect(d) => self.on_disconnect(session, d),
            Msg::PairRequest(r) => self.on_pair_request(session, r),
            Msg::PairResponse(r) => self.on_pair_response(session, r),
            Msg::PairReveal(r) => self.on_pair_reveal(session, r),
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
            Msg::StreamOpen(o) => warn!(
                "StreamOpen {}#{} on the control connection from {}; streams use their own connection (ignored)",
                o.ref_id,
                o.index,
                short_id(&peer)
            ),
            // Messages
            Msg::ConversationsRequest(r) => request(&self.lock(), PeerRequest::Conversations(r)),
            Msg::ConversationList(l) => self.emit_feature(Event::ConversationList {
                device_id: peer,
                list: l,
            }),
            Msg::MessagesRequest(r) => request(&self.lock(), PeerRequest::Messages(r)),
            Msg::Messages(m) => self.emit_feature(Event::Messages {
                device_id: peer,
                messages: m,
            }),
            Msg::MessageEvent(e) => self.emit_feature(Event::MessageEvent {
                device_id: peer,
                event: e,
            }),
            Msg::SendMessage(r) => request(&self.lock(), PeerRequest::SendMessage(r)),
            Msg::SendMessageResult(r) => self.emit_feature(Event::SendMessageResult {
                device_id: peer,
                result: r,
            }),
            Msg::AttachmentRequest(r) => request(&self.lock(), PeerRequest::Attachment(r)),
            // Contacts
            Msg::ContactsRequest(r) => request(&self.lock(), PeerRequest::Contacts(r)),
            Msg::ContactsDelta(d) => self.emit_feature(Event::ContactsDelta {
                device_id: peer,
                delta: d,
            }),
            Msg::ContactsChanged(_) => {
                self.emit_feature(Event::ContactsChanged { device_id: peer })
            }
            // Media and volume
            Msg::MediaSessions(m) => self.emit_feature(Event::MediaSessions {
                device_id: peer,
                sessions: m,
            }),
            Msg::MediaCommand(c) => request(&self.lock(), PeerRequest::MediaCommand(c)),
            Msg::PhoneVolume(v) => self.emit_feature(Event::PhoneVolume {
                device_id: peer,
                volume: v,
            }),
            Msg::SetPhoneVolume(v) => request(&self.lock(), PeerRequest::SetVolume(v)),
            // Misc
            Msg::DndState(d) => self.emit_feature(Event::DndState {
                device_id: peer,
                state: d,
            }),
            Msg::SetDnd(d) => request(&self.lock(), PeerRequest::SetDnd(d)),
            Msg::RingPhone(r) => request(&self.lock(), PeerRequest::Ring(r)),
            Msg::Connectivity(c) => self.emit_feature(Event::Connectivity {
                device_id: peer,
                info: c,
            }),
            Msg::Clipboard(c) => self.on_clipboard(session, c),
            Msg::ShareText(t) => self.emit_feature(Event::ShareReceived {
                device_id: peer,
                share: t,
            }),
            // Files and streams
            Msg::FileOffer(o) => self.emit_feature(Event::FileOffered {
                device_id: peer,
                offer: o,
            }),
            Msg::FileAccept(a) => self.emit_feature(Event::FileAccepted {
                device_id: peer,
                accept: a,
            }),
            Msg::TransferProgress(p) => self.on_transfer_progress(&peer, p),
            Msg::TransferCancel(c) => self.on_transfer_cancel(&peer, c),
            // Photos
            Msg::MediaQuery(q) => request(&self.lock(), PeerRequest::MediaQuery(q)),
            Msg::MediaItems(i) => self.emit_feature(Event::MediaItems {
                device_id: peer,
                items: i,
            }),
            Msg::ThumbnailRequest(r) => request(&self.lock(), PeerRequest::Thumbnail(r)),
            Msg::Thumbnail(t) => self.emit_feature(Event::Thumbnail {
                device_id: peer,
                thumbnail: t,
            }),
            Msg::MediaFetch(f) => request(&self.lock(), PeerRequest::MediaFetch(f)),
            Msg::MediaDelete(d) => request(&self.lock(), PeerRequest::MediaDelete(d)),
            Msg::MediaDeleteResult(r) => self.emit_feature(Event::MediaDeleteResult {
                device_id: peer,
                result: r,
            }),
            Msg::MediaChanged(_) => self.emit_feature(Event::MediaChanged { device_id: peer }),
            // Calls (M3): gated on both sides' capabilities.
            Msg::CallState(_)
            | Msg::CallCommand(_)
            | Msg::CallCommandResult(_)
            | Msg::CallLogRequest(_)
            | Msg::CallLog(_)
            | Msg::CallLogChanged(_)
            | Msg::BtIdentity(_)
            | Msg::BtRequest(_) => self.on_call_frame(session, msg),
            // Enhanced tier (M4): same two-sided gating.
            Msg::AdbLink(_)
            | Msg::AdbWifiState(_)
            | Msg::AdbWifiRequest(_)
            | Msg::AppListRequest(_)
            | Msg::AppList(_)
            | Msg::AppListChanged(_) => self.on_enhance_frame(session, msg),
        }
    }

    fn on_closed(&self, session: &Arc<SessionHandle>) {
        self.detach(session);
    }
}
