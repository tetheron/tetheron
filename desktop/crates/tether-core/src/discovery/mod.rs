// SPDX-License-Identifier: GPL-3.0-or-later
//! Peer discovery: Avahi (mDNS/DNS-SD), UDP beacons and manual addresses.
//!
//! All backends produce [`DiscoveryEvent`]s on one channel; the core merges
//! them into its device registry and uses the addresses as dial hints.

pub mod avahi;
pub mod beacon;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Instant;

use crate::device::DeviceKind;

/// Which backend produced an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiscoverySource {
    /// Avahi / mDNS.
    Mdns,
    /// UDP beacon.
    Beacon,
    /// User-entered address.
    Manual,
}

/// A peer seen by some discovery backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveryEvent {
    /// Peer device id (64 hex, already validated).
    pub device_id: String,
    /// Advertised name (may be empty).
    pub name: String,
    /// Advertised kind.
    pub kind: DeviceKind,
    /// Addresses to dial.
    pub addrs: Vec<SocketAddr>,
    /// Origin.
    pub source: DiscoverySource,
}

/// What this endpoint advertises; shared with the backends through a
/// `tokio::sync::watch` channel so changes take effect immediately.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Advert {
    /// Our device id.
    pub device_id: String,
    /// Our name.
    pub name: String,
    /// Our kind.
    pub kind: DeviceKind,
    /// Our TCP listen port.
    pub port: u16,
    /// Whether to publish at all.
    pub discoverable: bool,
    /// While set and in the future, beacons are sent every second.
    pub burst_until: Option<Instant>,
}

/// Local, non-loopback IPv4 addresses, "real" interfaces first.
pub fn local_ipv4_addresses() -> Vec<Ipv4Addr> {
    let mut real = Vec::new();
    let mut virt = Vec::new();
    if let Ok(ifaces) = if_addrs::get_if_addrs() {
        for iface in ifaces {
            if iface.is_loopback() {
                continue;
            }
            if let IpAddr::V4(ip) = iface.ip() {
                if ip.is_link_local() || ip.is_unspecified() {
                    continue;
                }
                let n = iface.name.as_str();
                if n.starts_with("docker")
                    || n.starts_with("br-")
                    || n.starts_with("veth")
                    || n.starts_with("virbr")
                    || n.starts_with("lxc")
                {
                    virt.push(ip);
                } else {
                    real.push(ip);
                }
            }
        }
    }
    // Container/VM bridges (docker0, br-*, veth*, virbr*, lxc*) are unreachable from a
    // phone; only fall back to them when nothing else exists.
    if real.is_empty() {
        real.extend(virt);
    }
    real
}

/// IPv4 broadcast addresses of all up interfaces plus the limited broadcast.
pub fn broadcast_addresses() -> Vec<Ipv4Addr> {
    let mut out = vec![Ipv4Addr::BROADCAST];
    if let Ok(ifaces) = if_addrs::get_if_addrs() {
        for iface in ifaces {
            if iface.is_loopback() {
                continue;
            }
            if let if_addrs::IfAddr::V4(v4) = iface.addr {
                if let Some(b) = v4.broadcast {
                    if !out.contains(&b) {
                        out.push(b);
                    }
                }
            }
        }
    }
    out
}

/// Parse `key=value` TXT entries into `(key, value)`.
pub(crate) fn parse_txt(txt: &[Vec<u8>]) -> Vec<(String, String)> {
    txt.iter()
        .filter_map(|e| {
            let s = std::str::from_utf8(e).ok()?;
            let (k, v) = s.split_once('=')?;
            Some((k.to_string(), v.to_string()))
        })
        .collect()
}
