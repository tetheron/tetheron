// SPDX-License-Identifier: GPL-3.0-or-later
//! UDP beacon: broadcast a protobuf `Beacon` every 5 s while discoverable and
//! listen for peers' beacons on the same port.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::{Duration, Instant};

use prost::Message;
use socket2::{Domain, Protocol, Socket, Type};
use tether_proto::v1::Beacon;
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use super::{broadcast_addresses, Advert, DiscoveryEvent, DiscoverySource};
use crate::device::DeviceKind;
use crate::error::Result;
use crate::pairing::is_device_id;

/// Normal beacon period.
pub const BEACON_INTERVAL: Duration = Duration::from_secs(5);
/// Period while a discovery burst is requested.
pub const BURST_INTERVAL: Duration = Duration::from_secs(1);

fn bind(port: u16) -> Result<UdpSocket> {
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    sock.set_reuse_address(true)?;
    sock.set_broadcast(true)?;
    sock.set_nonblocking(true)?;
    sock.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port).into())?;
    Ok(UdpSocket::from_std(sock.into())?)
}

/// Send and receive beacons until `cancel` fires.
pub async fn run(
    port: u16,
    mut advert: watch::Receiver<Advert>,
    tx: mpsc::Sender<DiscoveryEvent>,
    cancel: CancellationToken,
) {
    let sock = match bind(port) {
        Ok(s) => s,
        Err(e) => {
            warn!("UDP beacon disabled: cannot bind 0.0.0.0:{port}: {e}");
            return;
        }
    };
    info!("UDP beacon listening on 0.0.0.0:{port}");
    let mut buf = vec![0u8; 2048];
    let mut next_send = Instant::now();
    loop {
        let adv = advert.borrow_and_update().clone();
        let sleep = tokio::time::sleep_until(next_send.into());
        tokio::select! {
            _ = cancel.cancelled() => return,
            _ = advert.changed() => {
                // Re-evaluate immediately (e.g. a burst was requested).
                next_send = Instant::now();
            }
            _ = sleep => {
                let bursting = adv.burst_until.is_some_and(|t| t > Instant::now());
                if adv.discoverable || bursting {
                    send_beacon(&sock, &adv, port).await;
                }
                next_send = Instant::now() + if bursting { BURST_INTERVAL } else { BEACON_INTERVAL };
            }
            recv = sock.recv_from(&mut buf) => {
                match recv {
                    Ok((n, from)) => {
                        if let Some(ev) = parse_beacon(&buf[..n], from, &adv.device_id) {
                            let _ = tx.send(ev).await;
                        }
                    }
                    Err(e) => {
                        debug!("UDP beacon recv error: {e}");
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                }
            }
        }
    }
}

async fn send_beacon(sock: &UdpSocket, adv: &Advert, port: u16) {
    let beacon = Beacon {
        device_id: adv.device_id.clone(),
        name: adv.name.clone(),
        kind: adv.kind.to_proto(),
        tcp_port: adv.port as u32,
        protocol_version: tether_proto::PROTOCOL_VERSION,
    };
    let bytes = beacon.encode_to_vec();
    for ip in broadcast_addresses() {
        let target = SocketAddr::new(ip.into(), port);
        if let Err(e) = sock.send_to(&bytes, target).await {
            debug!("UDP beacon send to {target} failed: {e}");
        }
    }
}

fn parse_beacon(bytes: &[u8], from: SocketAddr, self_id: &str) -> Option<DiscoveryEvent> {
    let b = Beacon::decode(bytes).ok()?;
    let id = b.device_id.to_ascii_lowercase();
    if !is_device_id(&id) || id == self_id {
        return None;
    }
    if b.protocol_version != tether_proto::PROTOCOL_VERSION {
        return None;
    }
    let port = u16::try_from(b.tcp_port).ok().filter(|p| *p != 0)?;
    Some(DiscoveryEvent {
        device_id: id,
        name: b.name,
        kind: DeviceKind::from_proto(b.kind),
        addrs: vec![SocketAddr::new(from.ip(), port)],
        source: DiscoverySource::Beacon,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_and_rejects_self() {
        let id = "ab".repeat(32);
        let b = Beacon {
            device_id: id.clone(),
            name: "P".into(),
            kind: 2,
            tcp_port: 7360,
            protocol_version: 1,
        };
        let bytes = b.encode_to_vec();
        let from: SocketAddr = "192.168.1.9:7360".parse().unwrap();
        let ev = parse_beacon(&bytes, from, "cd").unwrap();
        assert_eq!(ev.addrs, vec!["192.168.1.9:7360".parse().unwrap()]);
        assert_eq!(ev.kind, DeviceKind::Phone);
        assert!(parse_beacon(&bytes, from, &id).is_none());
        assert!(parse_beacon(b"garbage", from, "x").is_none());
    }
}
