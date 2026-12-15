// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared helpers for the in-process integration tests.
#![allow(dead_code)]

use std::path::Path;
use std::time::Duration;

use tether_core::{Core, CoreConfig, DeviceKind, Event, Paths};
use tokio::sync::broadcast;

/// Start a loopback core under `root/<name>`.
pub async fn start_core(root: &Path, name: &str, kind: DeviceKind) -> Core {
    start_core_with(root, name, kind, |_| {}).await
}

/// Start a loopback core under `root/<name>` after tweaking its config.
pub async fn start_core_with<F>(root: &Path, name: &str, kind: DeviceKind, tweak: F) -> Core
where
    F: FnOnce(&mut CoreConfig),
{
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init();
    let mut cfg = CoreConfig::loopback(Paths::with_root(&root.join(name)), name);
    cfg.kind = kind;
    tweak(&mut cfg);
    Core::start(cfg).await.expect("core starts")
}

/// Wait up to 10 s for an event matching `pred`, returning it.
pub async fn wait_for<F>(rx: &mut broadcast::Receiver<Event>, what: &str, mut pred: F) -> Event
where
    F: FnMut(&Event) -> bool,
{
    wait_for_within(rx, what, Duration::from_secs(10), &mut pred).await
}

/// Wait up to `within` for an event matching `pred`, returning it.
pub async fn wait_for_within<F>(
    rx: &mut broadcast::Receiver<Event>,
    what: &str,
    within: Duration,
    mut pred: F,
) -> Event
where
    F: FnMut(&Event) -> bool,
{
    let deadline = tokio::time::Instant::now() + within;
    loop {
        let ev = tokio::time::timeout_at(deadline, rx.recv())
            .await
            .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
            .unwrap_or_else(|e| panic!("event bus closed waiting for {what}: {e}"));
        if pred(&ev) {
            return ev;
        }
    }
}

/// Wait until `cond(core)` holds (polling), up to 10 s.
pub async fn wait_until<F>(core: &Core, what: &str, mut cond: F)
where
    F: FnMut(&Core) -> bool,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !cond(core) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting until {what}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Connect `a` to `b` via a manual address and wait until both see each other connected.
pub async fn connect(a: &Core, b: &Core) {
    let addr = format!("127.0.0.1:{}", b.listen_port());
    a.add_manual_address(&addr)
        .await
        .expect("manual address accepted");
    wait_until(a, "a connected to b", |c| {
        c.device(b.self_id()).is_some_and(|d| d.connected)
    })
    .await;
    wait_until(b, "b connected to a", |c| {
        c.device(a.self_id()).is_some_and(|d| d.connected)
    })
    .await;
}

/// Like [`connect`], but also makes `b` learn `a`'s listen address (loopback
/// cores have no `assume_peer_port`), so streams can be dialled both ways.
pub async fn connect_both(a: &Core, b: &Core) {
    connect(a, b).await;
    let addr: std::net::SocketAddr = format!("127.0.0.1:{}", a.listen_port()).parse().unwrap();
    b.add_manual_address(&addr.to_string()).await.unwrap();
    wait_until(b, "b knows a's address", |c| {
        c.device(a.self_id())
            .is_some_and(|d| d.addrs.contains(&addr))
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    wait_until(a, "a still connected to b", |c| {
        c.device(b.self_id()).is_some_and(|d| d.connected)
    })
    .await;
    wait_until(b, "b still connected to a", |c| {
        c.device(a.self_id()).is_some_and(|d| d.connected)
    })
    .await;
}

/// SAS-pair two connected cores (`a` initiates), confirming on both sides.
pub async fn pair(a: &Core, b: &Core) {
    let mut ea = a.subscribe();
    let mut eb = b.subscribe();
    a.request_pair(b.self_id()).await.expect("request_pair");
    let sas_a = match wait_for(&mut ea, "a SAS", |e| {
        matches!(e, Event::PairingSasReady { .. })
    })
    .await
    {
        Event::PairingSasReady { sas, .. } => sas,
        _ => unreachable!(),
    };
    let sas_b = match wait_for(&mut eb, "b SAS", |e| {
        matches!(e, Event::PairingSasReady { .. })
    })
    .await
    {
        Event::PairingSasReady { sas, .. } => sas,
        _ => unreachable!(),
    };
    assert_eq!(sas_a, sas_b, "SAS must match on both sides");
    b.confirm_pair(a.self_id()).unwrap();
    a.confirm_pair(b.self_id()).unwrap();
    for (rx, what) in [(&mut ea, "a paired"), (&mut eb, "b paired")] {
        match wait_for(rx, what, |e| matches!(e, Event::PairingFinished { .. })).await {
            Event::PairingFinished {
                success, reason, ..
            } => assert!(success, "{what}: {reason}"),
            _ => unreachable!(),
        }
    }
    wait_until(a, "a paired+connected", |c| {
        c.device(b.self_id())
            .is_some_and(|d| d.paired && d.connected)
    })
    .await;
    wait_until(b, "b paired+connected", |c| {
        c.device(a.self_id())
            .is_some_and(|d| d.paired && d.connected)
    })
    .await;
}

/// Connect both ways and pair; the usual starting point of a feature test.
pub async fn connect_and_pair(a: &Core, b: &Core) {
    connect_both(a, b).await;
    pair(a, b).await;
}

/// Assert that `cond(core)` stays true for `dur` (polling every 50 ms).
pub async fn assert_stable<F>(core: &Core, what: &str, dur: Duration, mut cond: F)
where
    F: FnMut(&Core) -> bool,
{
    let deadline = tokio::time::Instant::now() + dur;
    while tokio::time::Instant::now() < deadline {
        assert!(cond(core), "{what} did not hold");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

// ---------------------------------------------------------------------------
// A hand-driven peer: TLS and framing only, every frame chosen by the test.
// Used for what a `Core` would never send (old-style requests, wrong reveals,
// frames out of order, oversized length prefixes).
// ---------------------------------------------------------------------------

use std::net::{IpAddr, SocketAddr};

use tether_core::framing::{envelope, read_frame, write_frame, SeqCounter};
use tether_core::proto::v1::envelope::Msg;
use tether_core::proto::v1::{self as pb};
use tether_core::Identity;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpSocket, TcpStream};
use tokio_rustls::client::TlsStream;

/// What a raw read produced.
#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Got {
    Frame(Msg),
    Closed,
    /// Nothing arrived within the time given.
    Silence,
}

/// Open a TCP connection to `core`'s listener from `from` (a loopback
/// address; every `127.x.y.z` is local on Linux).
pub async fn tcp_from(core: &Core, from: &str) -> TcpStream {
    let sock = TcpSocket::new_v4().unwrap();
    let ip: IpAddr = from.parse().unwrap();
    sock.bind(SocketAddr::new(ip, 0)).unwrap();
    let to: SocketAddr = format!("127.0.0.1:{}", core.listen_port()).parse().unwrap();
    sock.connect(to).await.expect("tcp connect")
}

/// True if the other side closed `stream` within `within` (EOF or reset).
pub async fn is_closed_within(stream: &mut TcpStream, within: Duration) -> bool {
    let mut b = [0u8; 1];
    match tokio::time::timeout(within, stream.read(&mut b)).await {
        Ok(Ok(0)) | Ok(Err(_)) => true,
        Ok(Ok(_)) => false,
        Err(_) => false,
    }
}

pub struct RawPeer {
    pub identity: Identity,
    pub stream: TlsStream<TcpStream>,
    seq: SeqCounter,
    /// The core's `Hello`, once exchanged.
    pub peer_hello: Option<pb::Hello>,
}

impl RawPeer {
    /// TCP + TLS only, as `identity`, from the loopback address `from`.
    pub async fn tls(core: &Core, from: &str, identity: Identity) -> Self {
        tether_core::tls::ensure_provider();
        let tcp = tcp_from(core, from).await;
        let cfg = tether_core::tls::build(&identity).unwrap();
        let name =
            rustls::pki_types::ServerName::IpAddress("127.0.0.1".parse::<IpAddr>().unwrap().into());
        let stream = tokio_rustls::TlsConnector::from(cfg.client)
            .connect(name, tcp)
            .await
            .expect("tls handshake");
        Self {
            identity,
            stream,
            seq: SeqCounter::new(),
            peer_hello: None,
        }
    }

    /// Connect and exchange `Hello` announcing `capabilities`.
    pub async fn connect_as(
        core: &Core,
        from: &str,
        identity: Identity,
        capabilities: &[&str],
    ) -> Self {
        let mut p = Self::tls(core, from, identity).await;
        let hello = pb::Hello {
            device_id: p.identity.device_id().to_string(),
            name: format!("raw-{}", &p.identity.device_id()[..6]),
            kind: DeviceKind::Phone.to_proto(),
            protocol_version: tether_core::proto::PROTOCOL_VERSION,
            capabilities: capabilities.iter().map(|c| c.to_string()).collect(),
            app_version: "test".into(),
        };
        p.send(Msg::Hello(hello)).await;
        match p.recv().await {
            Got::Frame(Msg::Hello(h)) => p.peer_hello = Some(h),
            other => panic!("expected Hello, got {other:?}"),
        }
        p
    }

    /// Connect with a fresh identity that announces `pair.commit`.
    pub async fn connect(core: &Core, from: &str) -> Self {
        Self::connect_as(core, from, Identity::generate().unwrap(), &["pair.commit"]).await
    }

    pub fn id(&self) -> &str {
        self.identity.device_id()
    }

    pub async fn send(&mut self, msg: Msg) {
        let env = envelope(self.seq.advance(), msg);
        write_frame(&mut self.stream, &env)
            .await
            .expect("send frame");
    }

    /// Write bytes as they are (e.g. a bare length prefix).
    pub async fn send_bytes(&mut self, bytes: &[u8]) {
        self.stream.write_all(bytes).await.expect("write");
        self.stream.flush().await.expect("flush");
    }

    /// Next frame that is not a `Ping`, waiting up to `within`.
    pub async fn recv_within(&mut self, within: Duration) -> Got {
        let deadline = tokio::time::Instant::now() + within;
        loop {
            match tokio::time::timeout_at(deadline, read_frame(&mut self.stream)).await {
                Err(_) => return Got::Silence,
                Ok(Err(_)) => return Got::Closed,
                Ok(Ok(env)) => match env.msg {
                    Some(Msg::Ping(_)) | None => continue,
                    Some(m) => return Got::Frame(m),
                },
            }
        }
    }

    /// Next frame that is not a `Ping` (up to 10 s).
    pub async fn recv(&mut self) -> Got {
        self.recv_within(Duration::from_secs(10)).await
    }

    /// The reason of the `PairReject` that must come next.
    pub async fn expect_reject(&mut self) -> String {
        match self.recv().await {
            Got::Frame(Msg::PairReject(r)) => r.reason,
            other => panic!("expected PairReject, got {other:?}"),
        }
    }

    /// The nonce of the `PairResponse` that must come next.
    pub async fn expect_response(&mut self) -> Vec<u8> {
        match self.recv().await {
            Got::Frame(Msg::PairResponse(r)) => {
                assert_eq!(r.nonce.len(), 32);
                assert!(!r.qr_accepted);
                r.nonce
            }
            other => panic!("expected PairResponse, got {other:?}"),
        }
    }

    /// Assert that the core closes this connection (frames before the close
    /// are skipped).
    pub async fn expect_closed(&mut self) {
        loop {
            match self.recv().await {
                Got::Closed => return,
                Got::Frame(_) => continue,
                Got::Silence => panic!("connection was not closed"),
            }
        }
    }

    /// Assert that the session is alive: a `Ping` is answered with a `Pong`
    /// and nothing else is queued before it.
    pub async fn expect_alive_and_quiet(&mut self) {
        self.send(Msg::Ping(pb::Ping { ts_ms: 4242 })).await;
        match self.recv().await {
            Got::Frame(Msg::Pong(p)) => assert_eq!(p.ts_ms, 4242),
            other => panic!("expected only a Pong, got {other:?}"),
        }
    }

    /// Send a code-pairing request committing to `nonce` under our own id.
    pub async fn send_commitment(&mut self, nonce: &[u8; 32]) {
        let commitment = tether_core::pairing::commitment(self.id(), nonce).to_vec();
        self.send(Msg::PairRequest(pb::PairRequest {
            nonce: Vec::new(),
            qr_proof: Vec::new(),
            commitment,
        }))
        .await;
    }

    pub async fn send_reveal(&mut self, nonce: &[u8]) {
        self.send(Msg::PairReveal(pb::PairReveal {
            nonce: nonce.to_vec(),
        }))
        .await;
    }
}

/// Assert that no event matching `pred` arrives within `dur`.
pub async fn assert_no_event<F>(
    rx: &mut broadcast::Receiver<Event>,
    what: &str,
    dur: Duration,
    mut pred: F,
) where
    F: FnMut(&Event) -> bool,
{
    let deadline = tokio::time::Instant::now() + dur;
    while let Ok(ev) = tokio::time::timeout_at(deadline, rx.recv()).await {
        match ev {
            Ok(ev) => assert!(!pred(&ev), "unexpected {what}: {ev:?}"),
            Err(e) => panic!("event bus: {e}"),
        }
    }
}
