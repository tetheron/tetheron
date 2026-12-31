// SPDX-License-Identifier: GPL-3.0-or-later
//! mDNS/DNS-SD publish and browse through the Avahi daemon's D-Bus API.
//!
//! Degrades gracefully: if the system bus or Avahi is unavailable the task
//! logs a warning and returns; the UDP beacon and manual addresses still work.

use std::net::{IpAddr, SocketAddr, SocketAddrV6};
use std::time::Duration;

use futures::StreamExt;
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};
use zbus::OwnedObjectPath;
use zbus::{Connection, MessageStream};

use super::{parse_txt, Advert, DiscoveryEvent, DiscoverySource};
use crate::device::DeviceKind;
use crate::pairing::is_device_id;

const IF_UNSPEC: i32 = -1;
const PROTO_UNSPEC: i32 = -1;
const ENTRY_GROUP_COLLISION: i32 = 3;
const ENTRY_GROUP_FAILURE: i32 = 4;
const LOOKUP_RESULT_LOCAL: u32 = 8;
const BROWSER_IFACE: &str = "org.freedesktop.Avahi.ServiceBrowser";

/// `ResolveService` reply: interface, protocol, name, type, domain, host,
/// aprotocol, address, port, txt, flags.
type Resolved = (
    i32,
    i32,
    String,
    String,
    String,
    String,
    i32,
    String,
    u16,
    Vec<Vec<u8>>,
    u32,
);

#[zbus::proxy(
    interface = "org.freedesktop.Avahi.Server",
    default_service = "org.freedesktop.Avahi",
    default_path = "/"
)]
trait Server {
    fn get_version_string(&self) -> zbus::Result<String>;
    fn entry_group_new(&self) -> zbus::Result<OwnedObjectPath>;
    fn service_browser_new(
        &self,
        interface: i32,
        protocol: i32,
        stype: &str,
        domain: &str,
        flags: u32,
    ) -> zbus::Result<OwnedObjectPath>;
    #[allow(clippy::too_many_arguments)]
    fn resolve_service(
        &self,
        interface: i32,
        protocol: i32,
        name: &str,
        stype: &str,
        domain: &str,
        aprotocol: i32,
        flags: u32,
    ) -> zbus::Result<Resolved>;
}

#[zbus::proxy(
    interface = "org.freedesktop.Avahi.Server2",
    default_service = "org.freedesktop.Avahi",
    default_path = "/"
)]
trait Server2 {
    fn service_browser_prepare(
        &self,
        interface: i32,
        protocol: i32,
        stype: &str,
        domain: &str,
        flags: u32,
    ) -> zbus::Result<OwnedObjectPath>;
}

#[zbus::proxy(
    interface = "org.freedesktop.Avahi.EntryGroup",
    default_service = "org.freedesktop.Avahi"
)]
trait EntryGroup {
    #[allow(clippy::too_many_arguments)]
    fn add_service(
        &self,
        interface: i32,
        protocol: i32,
        flags: u32,
        name: &str,
        stype: &str,
        domain: &str,
        host: &str,
        port: u16,
        txt: Vec<Vec<u8>>,
    ) -> zbus::Result<()>;
    fn commit(&self) -> zbus::Result<()>;
    fn reset(&self) -> zbus::Result<()>;
    fn free(&self) -> zbus::Result<()>;
    #[zbus(signal)]
    fn state_changed(&self, state: i32, error: String) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.freedesktop.Avahi.ServiceBrowser",
    default_service = "org.freedesktop.Avahi"
)]
trait ServiceBrowser {
    fn start(&self) -> zbus::Result<()>;
    fn free(&self) -> zbus::Result<()>;
}

/// Publish our service and browse for peers until `cancel` fires.
pub async fn run(
    advert: watch::Receiver<Advert>,
    tx: mpsc::Sender<DiscoveryEvent>,
    cancel: CancellationToken,
) {
    let conn = match Connection::system().await {
        Ok(c) => c,
        Err(e) => {
            warn!("mDNS disabled: cannot connect to the system bus: {e}");
            return;
        }
    };
    let server = match ServerProxy::new(&conn).await {
        Ok(s) => s,
        Err(e) => {
            warn!("mDNS disabled: Avahi proxy: {e}");
            return;
        }
    };
    match server.get_version_string().await {
        Ok(v) => info!("Avahi available: {v}"),
        Err(e) => {
            warn!("mDNS disabled: Avahi not reachable: {e}");
            return;
        }
    }
    let self_id = advert.borrow().device_id.clone();
    let publisher = tokio::spawn(publish(
        conn.clone(),
        server.clone(),
        advert,
        cancel.clone(),
    ));
    browse(conn, server, self_id, tx, cancel).await;
    let _ = publisher.await;
}

fn txt_for(adv: &Advert) -> Vec<Vec<u8>> {
    vec![
        format!("id={}", adv.device_id).into_bytes(),
        format!("name={}", adv.name).into_bytes(),
        format!("kind={}", adv.kind).into_bytes(),
        format!("pv={}", tether_proto::PROTOCOL_VERSION).into_bytes(),
    ]
}

async fn publish(
    conn: Connection,
    server: ServerProxy<'static>,
    mut advert: watch::Receiver<Advert>,
    cancel: CancellationToken,
) {
    let group = match async {
        let path = server.entry_group_new().await?;
        EntryGroupProxy::builder(&conn).path(path).build().await
    }
    .await
    {
        Ok(g) => g,
        Err(e) => {
            warn!("mDNS publish disabled: EntryGroupNew failed: {e}");
            return;
        }
    };
    let mut states = match group.receive_state_changed().await {
        Ok(s) => s,
        Err(e) => {
            warn!("mDNS publish disabled: cannot subscribe to entry group: {e}");
            return;
        }
    };
    let mut suffix = 0u32;
    loop {
        // (Re)publish according to the current advert.
        let adv = advert.borrow_and_update().clone();
        let _ = group.reset().await;
        if adv.discoverable {
            let name = if suffix == 0 {
                adv.name.clone()
            } else {
                format!("{} ({})", adv.name, suffix + 1)
            };
            let added = group
                .add_service(
                    IF_UNSPEC,
                    PROTO_UNSPEC,
                    0,
                    &name,
                    tether_proto::MDNS_SERVICE,
                    "",
                    "",
                    adv.port,
                    txt_for(&adv),
                )
                .await;
            match added {
                Ok(()) => match group.commit().await {
                    Ok(()) => info!(
                        "mDNS: published {} as {:?} on port {}",
                        tether_proto::MDNS_SERVICE,
                        name,
                        adv.port
                    ),
                    Err(e) => warn!("mDNS: commit failed: {e}"),
                },
                Err(e) if e.to_string().contains("ollision") && suffix < 20 => {
                    suffix += 1;
                    continue;
                }
                Err(e) => warn!("mDNS: AddService failed: {e}"),
            }
        } else {
            debug!("mDNS: not discoverable, service withdrawn");
        }

        // Wait for something that requires re-publishing.
        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    let _ = group.free().await;
                    return;
                }
                changed = advert.changed() => {
                    if changed.is_err() {
                        let _ = group.free().await;
                        return;
                    }
                    suffix = 0;
                    break;
                }
                sig = states.next() => {
                    let Some(sig) = sig else { return };
                    match sig.args() {
                        Ok(a) if a.state == ENTRY_GROUP_COLLISION => {
                            suffix += 1;
                            warn!("mDNS: name collision, retrying with suffix {}", suffix + 1);
                            break;
                        }
                        Ok(a) if a.state == ENTRY_GROUP_FAILURE => {
                            warn!("mDNS: entry group failure: {}", a.error);
                            tokio::time::sleep(Duration::from_secs(5)).await;
                            break;
                        }
                        Ok(a) => debug!("mDNS: entry group state {}", a.state),
                        Err(e) => debug!("mDNS: bad StateChanged: {e}"),
                    }
                }
            }
        }
    }
}

async fn browse(
    conn: Connection,
    server: ServerProxy<'static>,
    self_id: String,
    tx: mpsc::Sender<DiscoveryEvent>,
    cancel: CancellationToken,
) {
    // Subscribe to the raw message stream *before* creating the browser so no
    // early ItemNew signal is lost (Avahi sends them unicast to us).
    let rule = match zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface(BROWSER_IFACE)
        .build()
    {
        Ok(rule) => rule,
        Err(e) => {
            warn!("mDNS browse disabled: bad match rule: {e}");
            return;
        }
    };
    let mut stream =
        match MessageStream::for_match_rule(rule, &conn, std::num::NonZeroUsize::new(256)).await {
            Ok(s) => s,
            Err(e) => {
                warn!("mDNS browse disabled: cannot subscribe to browser signals: {e}");
                return;
            }
        };

    let (path, prepared) = match Server2Proxy::new(&conn).await {
        Ok(s2) => match s2
            .service_browser_prepare(
                IF_UNSPEC,
                PROTO_UNSPEC,
                tether_proto::MDNS_SERVICE,
                "local",
                0,
            )
            .await
        {
            Ok(p) => (p, true),
            Err(e) => {
                debug!("mDNS: ServiceBrowserPrepare unavailable ({e}), using ServiceBrowserNew");
                match server
                    .service_browser_new(
                        IF_UNSPEC,
                        PROTO_UNSPEC,
                        tether_proto::MDNS_SERVICE,
                        "local",
                        0,
                    )
                    .await
                {
                    Ok(p) => (p, false),
                    Err(e) => {
                        warn!("mDNS browse disabled: {e}");
                        return;
                    }
                }
            }
        },
        Err(e) => {
            warn!("mDNS browse disabled: {e}");
            return;
        }
    };
    let browser = match async {
        ServiceBrowserProxy::builder(&conn)
            .path(path.clone())
            .build()
            .await
    }
    .await
    {
        Ok(b) => b,
        Err(e) => {
            warn!("mDNS browse disabled: {e}");
            return;
        }
    };
    if prepared {
        if let Err(e) = browser.start().await {
            warn!("mDNS browse disabled: Start failed: {e}");
            return;
        }
    }
    info!("mDNS: browsing for {}", tether_proto::MDNS_SERVICE);

    loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                let _ = browser.free().await;
                return;
            }
            msg = stream.next() => {
                let Some(Ok(msg)) = msg else {
                    warn!("mDNS: message stream ended");
                    return;
                };
                let header = msg.header();
                if header.path().map(|p| p.as_str()) != Some(path.as_str())
                    || header.interface().map(|i| i.as_str()) != Some(BROWSER_IFACE)
                {
                    continue;
                }
                match header.member().map(|m| m.as_str()) {
                    Some("ItemNew") => {
                        let Ok((iface, proto, name, stype, domain, flags)) = msg.body().deserialize::<(i32, i32, String, String, String, u32)>() else {
                            continue;
                        };
                        if flags & LOOKUP_RESULT_LOCAL != 0 {
                            continue;
                        }
                        debug!("mDNS: ItemNew {name:?} on if {iface} proto {proto}");
                        let server = server.clone();
                        let tx = tx.clone();
                        let self_id = self_id.clone();
                        tokio::spawn(async move {
                            match tokio::time::timeout(Duration::from_secs(10), server.resolve_service(iface, proto, &name, &stype, &domain, PROTO_UNSPEC, 0)).await {
                                Ok(Ok(r)) => {
                                    if let Some(ev) = event_from_resolved(&r, &self_id) {
                                        let _ = tx.send(ev).await;
                                    }
                                }
                                Ok(Err(e)) => debug!("mDNS: resolve {name:?} failed: {e}"),
                                Err(_) => debug!("mDNS: resolve {name:?} timed out"),
                            }
                        });
                    }
                    Some("ItemRemove") => {
                        if let Ok((_, _, name, _, _, _)) = msg.body().deserialize::<(i32, i32, String, String, String, u32)>() {
                            debug!("mDNS: ItemRemove {name:?}");
                        }
                    }
                    Some("Failure") => {
                        if let Ok(err) = msg.body().deserialize::<String>() {
                            warn!("mDNS: browser failure: {err}");
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

fn event_from_resolved(r: &Resolved, self_id: &str) -> Option<DiscoveryEvent> {
    let (iface, _proto, _name, _stype, _domain, _host, _aproto, address, port, txt, _flags) = r;
    let txt = parse_txt(txt);
    let get = |k: &str| txt.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone());
    let id = get("id")?.to_ascii_lowercase();
    if !is_device_id(&id) || id == self_id {
        return None;
    }
    if let Some(pv) = get("pv") {
        if pv != tether_proto::PROTOCOL_VERSION.to_string() {
            debug!("mDNS: ignoring {id} with protocol version {pv}");
            return None;
        }
    }
    let ip: IpAddr = address.parse().ok()?;
    let addr = match ip {
        IpAddr::V6(v6) if (v6.segments()[0] & 0xffc0) == 0xfe80 => {
            SocketAddr::V6(SocketAddrV6::new(v6, *port, 0, (*iface).max(0) as u32))
        }
        ip => SocketAddr::new(ip, *port),
    };
    Some(DiscoveryEvent {
        device_id: id,
        name: get("name").unwrap_or_default(),
        kind: get("kind")
            .and_then(|k| k.parse().ok())
            .unwrap_or(DeviceKind::Unknown),
        addrs: vec![addr],
        source: DiscoverySource::Mdns,
    })
}

/// Resolve one DNS-SD instance now, outside a browse: its address (IPv4
/// preferred, IPv6 link-local skipped) and current port.
///
/// A browser only reports an instance when it appears. A service that keeps
/// its name and moves to another port (Android's Wireless debugging does on
/// every toggle) produces no new event, so callers that are about to dial
/// should ask again rather than trust what the browse told them earlier.
pub async fn resolve_instance(stype: &str, name: &str) -> Option<(IpAddr, u16)> {
    let conn = Connection::system().await.ok()?;
    let server = ServerProxy::new(&conn).await.ok()?;
    for aproto in [PROTO_INET, PROTO_UNSPEC] {
        let r = tokio::time::timeout(
            Duration::from_secs(5),
            server.resolve_service(IF_UNSPEC, PROTO_UNSPEC, name, stype, "local", aproto, 0),
        )
        .await;
        let Ok(Ok(r)) = r else { continue };
        let Ok(addr) = r.7.parse::<IpAddr>() else {
            continue;
        };
        if let IpAddr::V6(v6) = addr {
            if (v6.segments()[0] & 0xffc0) == 0xfe80 {
                continue;
            }
        }
        return Some((addr, r.8));
    }
    None
}

/// A DNS-SD instance of an arbitrary service type, as seen by
/// [`browse_service`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServiceEvent {
    /// An instance appeared (or was resolved again with new data).
    Resolved {
        /// Instance name.
        name: String,
        /// Resolved address (IPv4 preferred).
        addr: IpAddr,
        /// Service port.
        port: u16,
    },
    /// The instance is no longer advertised on any interface.
    Removed {
        /// Instance name.
        name: String,
    },
}

const PROTO_INET: i32 = 0;

/// Browse `stype` (e.g. `_adb-tls-connect._tcp`) through Avahi until `cancel`
/// fires or `tx` closes. Instances are resolved to an IPv4 address when they
/// have one; IPv6 link-local addresses are skipped (they need a scope that
/// most consumers cannot pass on). Returns early, with a warning, when Avahi
/// is not reachable.
pub async fn browse_service(
    stype: &str,
    tx: mpsc::Sender<ServiceEvent>,
    cancel: CancellationToken,
) {
    let conn = match Connection::system().await {
        Ok(c) => c,
        Err(e) => {
            warn!("mDNS browse of {stype} disabled: cannot connect to the system bus: {e}");
            return;
        }
    };
    let server = match ServerProxy::new(&conn).await {
        Ok(s) => s,
        Err(e) => {
            warn!("mDNS browse of {stype} disabled: Avahi proxy: {e}");
            return;
        }
    };
    // Subscribe before creating the browser (see `browse`).
    let rule = match zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface(BROWSER_IFACE)
        .build()
    {
        Ok(rule) => rule,
        Err(e) => {
            warn!("mDNS browse of {stype} disabled: bad match rule: {e}");
            return;
        }
    };
    let mut stream =
        match MessageStream::for_match_rule(rule, &conn, std::num::NonZeroUsize::new(256)).await {
            Ok(s) => s,
            Err(e) => {
                warn!("mDNS browse of {stype} disabled: {e}");
                return;
            }
        };
    let prepared = match Server2Proxy::new(&conn).await {
        Ok(s2) => s2
            .service_browser_prepare(IF_UNSPEC, PROTO_UNSPEC, stype, "local", 0)
            .await
            .ok(),
        Err(_) => None,
    };
    let (path, start) = match prepared {
        Some(p) => (p, true),
        None => match server
            .service_browser_new(IF_UNSPEC, PROTO_UNSPEC, stype, "local", 0)
            .await
        {
            Ok(p) => (p, false),
            Err(e) => {
                warn!("mDNS browse of {stype} disabled: {e}");
                return;
            }
        },
    };
    let browser = match async {
        ServiceBrowserProxy::builder(&conn)
            .path(path.clone())
            .build()
            .await
    }
    .await
    {
        Ok(b) => b,
        Err(e) => {
            warn!("mDNS browse of {stype} disabled: {e}");
            return;
        }
    };
    if start {
        if let Err(e) = browser.start().await {
            warn!("mDNS browse of {stype} disabled: Start failed: {e}");
            return;
        }
    }
    debug!("mDNS: browsing for {stype}");
    // Instance name -> (interface, protocol) pairs it is currently seen on.
    let mut seen: std::collections::HashMap<String, std::collections::HashSet<(i32, i32)>> =
        std::collections::HashMap::new();
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            _ = tx.closed() => break,
            msg = stream.next() => {
                let Some(Ok(msg)) = msg else {
                    warn!("mDNS: message stream ended ({stype})");
                    break;
                };
                let header = msg.header();
                if header.path().map(|p| p.as_str()) != Some(path.as_str())
                    || header.interface().map(|i| i.as_str()) != Some(BROWSER_IFACE)
                {
                    continue;
                }
                let member = header.member().map(|m| m.as_str().to_string());
                match member.as_deref() {
                    Some("ItemNew") => {
                        let Ok((iface, proto, name, stype, domain, _flags)) = msg
                            .body()
                            .deserialize::<(i32, i32, String, String, String, u32)>()
                        else {
                            continue;
                        };
                        debug!("mDNS: {stype} ItemNew {name:?} on if {iface} proto {proto}");
                        seen.entry(name.clone()).or_default().insert((iface, proto));
                        let server = server.clone();
                        let tx = tx.clone();
                        tokio::spawn(async move {
                            for aproto in [PROTO_INET, PROTO_UNSPEC] {
                                let r = tokio::time::timeout(
                                    Duration::from_secs(10),
                                    server.resolve_service(
                                        iface, proto, &name, &stype, &domain, aproto, 0,
                                    ),
                                )
                                .await;
                                let Ok(Ok(r)) = r else { continue };
                                let Ok(addr) = r.7.parse::<IpAddr>() else {
                                    continue;
                                };
                                if let IpAddr::V6(v6) = addr {
                                    if (v6.segments()[0] & 0xffc0) == 0xfe80 {
                                        continue;
                                    }
                                }
                                let _ = tx
                                    .send(ServiceEvent::Resolved {
                                        name,
                                        addr,
                                        port: r.8,
                                    })
                                    .await;
                                return;
                            }
                            debug!("mDNS: could not resolve {name:?} ({stype})");
                        });
                    }
                    Some("ItemRemove") => {
                        let Ok((iface, proto, name, _, _, _)) = msg
                            .body()
                            .deserialize::<(i32, i32, String, String, String, u32)>()
                        else {
                            continue;
                        };
                        debug!("mDNS: {stype} ItemRemove {name:?}");
                        let gone = match seen.get_mut(&name) {
                            Some(set) => {
                                set.remove(&(iface, proto));
                                set.is_empty()
                            }
                            None => true,
                        };
                        if gone {
                            seen.remove(&name);
                            if tx.send(ServiceEvent::Removed { name }).await.is_err() {
                                break;
                            }
                        }
                    }
                    Some("Failure") => {
                        if let Ok(err) = msg.body().deserialize::<String>() {
                            warn!("mDNS: browser failure ({stype}): {err}");
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    let _ = browser.free().await;
}
