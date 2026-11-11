// SPDX-License-Identifier: GPL-3.0-or-later
//! Listening, accepting and dialling.

use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::pki_types::ServerName;
use socket2::{Domain, Protocol, Socket, Type};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::{TlsAcceptor, TlsConnector, TlsStream};
use tracing::{debug, info, warn};

use super::Inner;
use crate::error::{Error, Result};
use crate::session::{self, Direction, Inbound, SessionHandle};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const TLS_TIMEOUT: Duration = Duration::from_secs(10);

/// Bind the IPv4 listener (and, when binding the wildcard, an IPv6-only one on
/// the same port so dual-stack hosts can reach us either way).
pub(crate) async fn bind_listeners(bind: IpAddr, port: u16) -> Result<Vec<TcpListener>> {
    let mut out = Vec::new();
    let v4 = TcpListener::bind(SocketAddr::new(bind, port)).await?;
    let actual_port = v4.local_addr()?.port();
    out.push(v4);
    if bind.is_unspecified() && bind.is_ipv4() {
        match bind_v6_only(actual_port) {
            Ok(l) => out.push(l),
            Err(e) => debug!("IPv6 listener unavailable: {e}"),
        }
    }
    Ok(out)
}

fn bind_v6_only(port: u16) -> Result<TcpListener> {
    let sock = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP))?;
    sock.set_only_v6(true)?;
    sock.set_reuse_address(true)?;
    sock.set_nonblocking(true)?;
    sock.bind(&SocketAddr::new(Ipv6Addr::UNSPECIFIED.into(), port).into())?;
    sock.listen(16)?;
    Ok(TcpListener::from_std(sock.into())?)
}

/// Accept connections until the core shuts down.
pub(crate) async fn accept_loop(inner: Arc<Inner>, listener: TcpListener) {
    if let Ok(a) = listener.local_addr() {
        info!("listening on {a}");
    }
    loop {
        tokio::select! {
            _ = inner.cancel.cancelled() => return,
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, remote)) => {
                        let inner = inner.clone();
                        tokio::spawn(async move {
                            if let Err(e) = handle_inbound(inner, stream, remote).await {
                                debug!("inbound {remote}: {e}");
                            }
                        });
                    }
                    Err(e) => {
                        warn!("accept failed: {e}");
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                }
            }
        }
    }
}

async fn handle_inbound(inner: Arc<Inner>, stream: TcpStream, remote: SocketAddr) -> Result<()> {
    let _ = stream.set_nodelay(true);
    let acceptor = TlsAcceptor::from(inner.tls.server.clone());
    let tls = tokio::time::timeout(TLS_TIMEOUT, acceptor.accept(stream))
        .await
        .map_err(|_| Error::HandshakeTimeout)??;
    let sid = inner.next_session_id();
    match session::accept_inbound(TlsStream::Server(tls), inner.our_hello(), remote, sid).await? {
        Inbound::Session(est) => {
            inner.start_session(est, Direction::Inbound, remote)?;
        }
        Inbound::Stream(mut inbound) => {
            let paired = inner
                .trust
                .lock()
                .map(|t| t.contains(&inbound.peer_id))
                .unwrap_or(false);
            if !paired {
                warn!(
                    "stream connection from unpaired {} ({remote}); closing",
                    &inbound.peer_id[..8]
                );
                let _ = inbound.stream.shutdown().await;
                return Ok(());
            }
            // The dialler is reachable at this IP; remember it for streams we send back.
            inner.note_peer_addr(&inbound.peer_id, remote.ip());
            inner.on_inbound_stream(*inbound);
        }
    }
    Ok(())
}

/// Parse `host`, `host:port`, `ip`, `[v6]:port` and resolve names.
pub(crate) async fn resolve_address(input: &str) -> Result<Vec<SocketAddr>> {
    let s = input.trim();
    if s.is_empty() {
        return Err(Error::InvalidAddress("empty".into()));
    }
    if let Ok(a) = s.parse::<SocketAddr>() {
        return Ok(vec![a]);
    }
    if let Ok(ip) = s.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, tether_proto::DEFAULT_PORT)]);
    }
    let (host, port) = match s.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => {
            let port = p
                .parse::<u16>()
                .map_err(|_| Error::InvalidAddress(format!("bad port in {s:?}")))?;
            (h, port)
        }
        _ => (s, tether_proto::DEFAULT_PORT),
    };
    let host = host.trim_matches(|c| c == '[' || c == ']');
    let addrs: Vec<SocketAddr> = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::net::lookup_host((host, port)),
    )
    .await
    .map_err(|_| Error::InvalidAddress(format!("DNS lookup of {host:?} timed out")))?
    .map_err(|e| Error::InvalidAddress(format!("{host:?}: {e}")))?
    .collect();
    if addrs.is_empty() {
        return Err(Error::InvalidAddress(format!("{host:?} did not resolve")));
    }
    Ok(addrs)
}

impl Inner {
    /// TLS-connect to `addr`, run the `Hello` exchange and start the session.
    pub(crate) async fn dial_addr(
        self: &Arc<Self>,
        addr: SocketAddr,
    ) -> Result<Arc<SessionHandle>> {
        {
            let mut st = self.lock();
            if st.shutting_down {
                return Err(Error::ShutDown);
            }
            if !st.dialing_addrs.insert(addr) {
                return Err(Error::Protocol(format!("already dialling {addr}")));
            }
        }
        let result = self.dial_addr_inner(addr).await;
        self.lock().dialing_addrs.remove(&addr);
        result
    }

    async fn dial_addr_inner(self: &Arc<Self>, addr: SocketAddr) -> Result<Arc<SessionHandle>> {
        debug!("dialling {addr}");
        let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr))
            .await
            .map_err(|_| {
                Error::Io(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "connect timed out",
                ))
            })??;
        let _ = tcp.set_nodelay(true);
        let connector = TlsConnector::from(self.tls.client.clone());
        let name = ServerName::IpAddress(addr.ip().into());
        let tls = tokio::time::timeout(TLS_TIMEOUT, connector.connect(name, tcp))
            .await
            .map_err(|_| Error::HandshakeTimeout)??;
        let sid = self.next_session_id();
        let est = session::handshake_outbound(TlsStream::Client(tls), self.our_hello(), addr, sid)
            .await?;
        self.start_session(est, Direction::Outbound, addr)
    }

    /// Open a TLS connection to `addr` for a secondary stream and check that
    /// the certificate belongs to `expected_peer`.
    pub(crate) async fn dial_stream(
        &self,
        addr: SocketAddr,
        expected_peer: &str,
    ) -> Result<TlsStream<TcpStream>> {
        if self.lock().shutting_down {
            return Err(Error::ShutDown);
        }
        let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr))
            .await
            .map_err(|_| {
                Error::Io(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "connect timed out",
                ))
            })??;
        let _ = tcp.set_nodelay(true);
        let connector = TlsConnector::from(self.tls.client.clone());
        let name = ServerName::IpAddress(addr.ip().into());
        let tls = tokio::time::timeout(TLS_TIMEOUT, connector.connect(name, tcp))
            .await
            .map_err(|_| Error::HandshakeTimeout)??;
        let (fp, _) = crate::tls::peer_fingerprint(tls.get_ref().1)?;
        if fp != expected_peer {
            return Err(Error::Protocol(format!(
                "{addr} answered as {} instead of {}",
                &fp[..8],
                &expected_peer[..8]
            )));
        }
        Ok(TlsStream::Client(tls))
    }

    /// Register an established control connection and start driving it.
    fn start_session(
        self: &Arc<Self>,
        est: session::Established,
        direction: Direction,
        remote: SocketAddr,
    ) -> Result<Arc<SessionHandle>> {
        let paired = self
            .trust
            .lock()
            .map(|t| t.contains(&est.handle.peer.device_id))
            .unwrap_or(false);
        est.handle.set_paired(paired);
        if direction == Direction::Outbound {
            // Even if this session loses the duplicate race below, the address is
            // one where this peer answers; stream diallers need it.
            let mut st = self.lock();
            let rec = st.devices.ensure(&est.handle.peer.device_id);
            rec.remember_addr(remote);
        }
        if !self.attach(&est.handle) {
            return Err(Error::Protocol("duplicate session dropped".into()));
        }
        let handle = est.handle.clone();
        tokio::spawn(session::drive(est, self.clone()));
        Ok(handle)
    }

    /// Dial a device's known addresses in order until one yields a session
    /// with that device. Also succeeds if the device connects to us meanwhile.
    pub(crate) async fn connect_device(self: &Arc<Self>, id: &str) -> Result<Arc<SessionHandle>> {
        let addrs = {
            let mut st = self.lock();
            if let Some(s) = st.session_for(id) {
                return Ok(s);
            }
            if !st.dialing.insert(id.to_string()) {
                return Err(Error::Protocol(format!(
                    "already dialling device {}",
                    &id[..8]
                )));
            }
            match st.devices.record_mut(id) {
                Some(rec) => {
                    rec.last_dial = Some(Instant::now());
                    rec.device.addrs.clone()
                }
                None => {
                    st.dialing.remove(id);
                    return Err(Error::UnknownDevice(id.into()));
                }
            }
        };
        let mut result = Err(Error::NotConnected(id.into()));
        for addr in addrs {
            match self.dial_addr(addr).await {
                Ok(h) if h.peer.device_id == id => {
                    result = Ok(h);
                    break;
                }
                Ok(h) => debug!(
                    "{addr} answered as {} instead of {}",
                    &h.peer.device_id[..8],
                    &id[..8]
                ),
                Err(e) => debug!("dial {addr} for {}: {e}", &id[..8]),
            }
            if let Some(s) = self.lock().session_for(id) {
                result = Ok(s);
                break;
            }
        }
        self.lock().dialing.remove(id);
        result
    }
}
