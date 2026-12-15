// SPDX-License-Identifier: GPL-3.0-or-later
//! Limits for peers that are not paired (ADR-0020,
//! docs/reference/protocol.md "Limits before pairing").
//!
//! Anyone on the network can reach the listener. Everything a stranger can
//! make us hold is capped here: connections that have not said `Hello` yet,
//! unpaired sessions, pairing requests and the bookkeeping for all of it.
//! The frame-size limits live in [`crate::framing`]
//! ([`MAX_UNTRUSTED_FRAME_LEN`](crate::framing::MAX_UNTRUSTED_FRAME_LEN),
//! [`MAX_FRAME_LEN`](crate::framing::MAX_FRAME_LEN)), the handshake timeouts
//! in `core::net` (TLS, 10 s) and [`crate::session::HELLO_TIMEOUT`] (first
//! frame, 10 s).
//!
//! All types take the current time as an argument, so tests do not wait.

use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Accepted connections still in the TLS handshake or waiting for their first
/// frame, in total. More are closed at once.
pub const MAX_HANDSHAKES: usize = 32;
/// The same, from one remote address.
pub const MAX_HANDSHAKES_PER_IP: usize = 4;
/// Unpaired sessions (after `Hello`), in total.
pub const MAX_UNPAIRED_SESSIONS: usize = 8;
/// Unpaired sessions from one remote address.
pub const MAX_UNPAIRED_SESSIONS_PER_IP: usize = 2;
/// Pairing requests accepted from one remote address per
/// [`PAIR_REQUEST_WINDOW`]; more get `PairReject{rate}`.
pub const PAIR_REQUESTS_PER_WINDOW: usize = 5;
/// Window of the pairing-request rate limit.
pub const PAIR_REQUEST_WINDOW: Duration = Duration::from_secs(60);
/// Waiting time after the first rejected pairing request.
pub const COOLDOWN_BASE: Duration = Duration::from_secs(30);
/// The waiting time doubles per rejection in a row up to this.
pub const COOLDOWN_MAX: Duration = Duration::from_secs(10 * 60);
/// This long without a request clears the count of rejections.
pub const COOLDOWN_FORGET: Duration = Duration::from_secs(60 * 60);
/// A code-pairing initiator must send `PairReveal` this soon after our
/// `PairResponse`. An honest one sends it at once; without this a stranger
/// could hold the single prompt slot for the full 60 s per request without
/// ever showing a code.
pub const REVEAL_TIMEOUT: Duration = Duration::from_secs(10);
/// Upper bound of entries in each bookkeeping map (addresses in the rate
/// window; addresses and device ids in a waiting time). When full, entries
/// that expired go first, then the one whose last request is oldest.
pub const MAX_TRACKED: usize = 256;

/// Device records kept for ids that are neither paired, nor connected, nor
/// pairing, nor being dialled: what discovery (beacons, mDNS) and past
/// sessions leave behind. Any valid-looking id in a beacon creates one, so
/// beyond this number the least recently seen is dropped. This bounds the
/// device table and the D-Bus object tree built from it.
pub const MAX_IDLE_DEVICES: usize = 64;
/// Longest device name taken from a beacon, an mDNS record or a `Hello`, in
/// characters.
pub const MAX_NAME_CHARS: usize = 64;

/// A device name as it may enter a device record: control characters removed
/// (they could break up log lines, notifications and labels), surrounding
/// white space trimmed, cut to [`MAX_NAME_CHARS`]. Names of devices that are
/// not paired are untrusted input (SECURITY.md).
pub fn sanitize_name(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(MAX_NAME_CHARS)
        .collect::<String>()
        .trim_end()
        .to_string()
}

/// The address limits are keyed by: an IPv4-mapped IPv6 address counts as the
/// IPv4 address it carries.
pub fn canonical_ip(ip: IpAddr) -> IpAddr {
    ip.to_canonical()
}

#[derive(Debug, Default)]
struct GateState {
    total: usize,
    per_ip: HashMap<IpAddr, usize>,
}

/// Counts accepted connections that have not sent their first frame yet.
#[derive(Clone, Debug, Default)]
pub(crate) struct HandshakeGate {
    state: Arc<Mutex<GateState>>,
}

/// One connection's place in the [`HandshakeGate`]; freed on drop.
#[derive(Debug)]
pub(crate) struct HandshakeSlot {
    state: Arc<Mutex<GateState>>,
    ip: IpAddr,
}

impl HandshakeGate {
    /// Take a slot for a connection from `ip`, or `None` when the total or
    /// the address is at its cap (the caller closes the connection).
    pub fn try_enter(&self, ip: IpAddr) -> Option<HandshakeSlot> {
        let ip = canonical_ip(ip);
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if st.total >= MAX_HANDSHAKES {
            return None;
        }
        let n = st.per_ip.entry(ip).or_insert(0);
        if *n >= MAX_HANDSHAKES_PER_IP {
            return None;
        }
        *n += 1;
        st.total += 1;
        Some(HandshakeSlot {
            state: self.state.clone(),
            ip,
        })
    }

    /// Slots in use (tests).
    #[cfg(test)]
    fn in_use(&self) -> usize {
        self.state.lock().unwrap().total
    }
}

impl Drop for HandshakeSlot {
    fn drop(&mut self) {
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        st.total = st.total.saturating_sub(1);
        if let Some(n) = st.per_ip.get_mut(&self.ip) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                st.per_ip.remove(&self.ip);
            }
        }
    }
}

/// What the cap on unpaired sessions needs to know about one of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct UnpairedSession {
    pub id: u64,
    pub ip: IpAddr,
    pub established: Instant,
    /// A pairing attempt is running on it; such a session is never replaced.
    pub pairing: bool,
}

/// Verdict on a new unpaired session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Admission {
    /// There is room.
    Admit,
    /// Close this session to make room, then admit.
    Replace(u64),
    /// Every session that could make room is pairing: close the new one.
    Refuse,
}

/// Decide whether an unpaired session a peer opened from `ip` may join
/// `existing`: the live unpaired sessions that peers opened (sessions we
/// dialled are neither counted nor replaced; the new one's own duplicate is
/// left out).
///
/// At the cap for the address the oldest session of that address without a
/// pairing in progress is replaced; at the total cap, the oldest such session
/// of any address. With no candidate the new session is refused.
pub(crate) fn admit_unpaired(existing: &[UnpairedSession], ip: IpAddr) -> Admission {
    let ip = canonical_ip(ip);
    let oldest_idle = |same_ip: bool| {
        existing
            .iter()
            .filter(|s| !s.pairing && (!same_ip || canonical_ip(s.ip) == ip))
            .min_by_key(|s| (s.established, s.id))
            .map(|s| s.id)
    };
    let from_ip = existing.iter().filter(|s| canonical_ip(s.ip) == ip).count();
    let candidate = if from_ip >= MAX_UNPAIRED_SESSIONS_PER_IP {
        oldest_idle(true)
    } else if existing.len() >= MAX_UNPAIRED_SESSIONS {
        oldest_idle(false)
    } else {
        return Admission::Admit;
    };
    match candidate {
        Some(id) => Admission::Replace(id),
        None => Admission::Refuse,
    }
}

/// Whom a waiting time is kept for.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Who {
    Addr(IpAddr),
    Device(String),
}

#[derive(Clone, Copy, Debug)]
struct Cooldown {
    /// Rejections in a row.
    strikes: u32,
    /// Requests are answered with `rate` until then.
    until: Instant,
    /// Last request or rejection; the entry is dropped an hour after it.
    last_request: Instant,
}

/// Waiting time after the `strikes`-th rejection in a row.
pub fn cooldown_for(strikes: u32) -> Duration {
    let doublings = strikes.saturating_sub(1).min(16);
    COOLDOWN_BASE
        .saturating_mul(1u32 << doublings)
        .min(COOLDOWN_MAX)
}

/// Rate limit and waiting times for pairing requests that arrive from peers.
/// Requests the local user starts never pass through here.
#[derive(Debug, Default)]
pub(crate) struct PairLimiter {
    requests: HashMap<IpAddr, VecDeque<Instant>>,
    cooldowns: HashMap<Who, Cooldown>,
}

impl PairLimiter {
    /// Count a pairing request from `ip`. False when the address already made
    /// [`PAIR_REQUESTS_PER_WINDOW`] requests in the last minute (the request
    /// is then not counted, so a peer that keeps asking gets five a minute,
    /// not none).
    pub fn note_request(&mut self, ip: IpAddr, now: Instant) -> bool {
        let ip = canonical_ip(ip);
        if !self.requests.contains_key(&ip) && self.requests.len() >= MAX_TRACKED {
            self.purge(now);
            if self.requests.len() >= MAX_TRACKED {
                let oldest = self
                    .requests
                    .iter()
                    .min_by_key(|(_, q)| q.back().copied())
                    .map(|(k, _)| *k);
                if let Some(k) = oldest {
                    self.requests.remove(&k);
                }
            }
        }
        let q = self.requests.entry(ip).or_default();
        while q
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= PAIR_REQUEST_WINDOW)
        {
            q.pop_front();
        }
        if q.len() >= PAIR_REQUESTS_PER_WINDOW {
            return false;
        }
        q.push_back(now);
        true
    }

    /// Whether a request from this address or this device id falls into a
    /// waiting time. Also notes the request for the "an hour without a
    /// request" rule.
    pub fn in_cooldown(&mut self, ip: IpAddr, device_id: &str, now: Instant) -> bool {
        let mut waiting = false;
        for who in [
            Who::Addr(canonical_ip(ip)),
            Who::Device(device_id.to_string()),
        ] {
            let stale = self
                .cooldowns
                .get(&who)
                .is_some_and(|c| now.saturating_duration_since(c.last_request) >= COOLDOWN_FORGET);
            if stale {
                self.cooldowns.remove(&who);
            }
            if let Some(c) = self.cooldowns.get_mut(&who) {
                c.last_request = now;
                waiting |= now < c.until;
            }
        }
        waiting
    }

    /// A request from this address and device id was rejected (by the user,
    /// by timeout, for a failed QR proof or a commitment mismatch, or the
    /// peer gave up after we answered). Starts or doubles the waiting time
    /// for both.
    pub fn rejected(&mut self, ip: IpAddr, device_id: &str, now: Instant) {
        for who in [
            Who::Addr(canonical_ip(ip)),
            Who::Device(device_id.to_string()),
        ] {
            if !self.cooldowns.contains_key(&who) && self.cooldowns.len() >= MAX_TRACKED {
                self.purge(now);
                if self.cooldowns.len() >= MAX_TRACKED {
                    let oldest = self
                        .cooldowns
                        .iter()
                        .min_by_key(|(_, c)| c.last_request)
                        .map(|(k, _)| k.clone());
                    if let Some(k) = oldest {
                        self.cooldowns.remove(&k);
                    }
                }
            }
            let c = self.cooldowns.entry(who).or_insert(Cooldown {
                strikes: 0,
                until: now,
                last_request: now,
            });
            if now.saturating_duration_since(c.last_request) >= COOLDOWN_FORGET {
                c.strikes = 0;
            }
            c.strikes = c.strikes.saturating_add(1);
            c.until = now + cooldown_for(c.strikes);
            c.last_request = now;
        }
    }

    /// A pairing with this device completed: forget its rejections.
    pub fn completed(&mut self, ip: IpAddr, device_id: &str) {
        self.cooldowns.remove(&Who::Addr(canonical_ip(ip)));
        self.cooldowns.remove(&Who::Device(device_id.to_string()));
    }

    /// Drop what expired: rate windows with no request in the last minute and
    /// rejection counts with no request in the last hour.
    pub fn purge(&mut self, now: Instant) {
        self.requests.retain(|_, q| {
            q.back()
                .is_some_and(|t| now.saturating_duration_since(*t) < PAIR_REQUEST_WINDOW)
        });
        self.cooldowns
            .retain(|_, c| now.saturating_duration_since(c.last_request) < COOLDOWN_FORGET);
    }

    #[cfg(test)]
    fn tracked(&self) -> (usize, usize) {
        (self.requests.len(), self.cooldowns.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn ip(n: u32) -> IpAddr {
        IpAddr::V4(Ipv4Addr::from(0x0a00_0000 + n))
    }

    const SEC: Duration = Duration::from_secs(1);

    #[test]
    fn names_are_cut_and_cleaned() {
        assert_eq!(sanitize_name("  Pixel 8  "), "Pixel 8");
        assert_eq!(sanitize_name("a\nb\tc\u{1b}[31md\0"), "abc[31md");
        assert_eq!(sanitize_name("\u{85}\r\n"), "");
        let long = "é".repeat(500);
        assert_eq!(sanitize_name(&long).chars().count(), MAX_NAME_CHARS);
        // Cutting must not leave trailing white space.
        let spaced = format!("{}   tail", "x".repeat(MAX_NAME_CHARS - 2));
        assert_eq!(sanitize_name(&spaced), "x".repeat(MAX_NAME_CHARS - 2));
    }

    #[test]
    fn handshake_gate_caps_per_address_and_total() {
        let gate = HandshakeGate::default();
        let mut slots = Vec::new();
        for _ in 0..MAX_HANDSHAKES_PER_IP {
            slots.push(gate.try_enter(ip(1)).expect("under the per-address cap"));
        }
        assert!(gate.try_enter(ip(1)).is_none(), "fifth from one address");
        // The IPv4-mapped form of the same address is the same address.
        let mapped = IpAddr::V6(Ipv4Addr::from(0x0a00_0001).to_ipv6_mapped());
        assert!(gate.try_enter(mapped).is_none());
        // Other addresses fill the total.
        let mut n = 2;
        while gate.in_use() < MAX_HANDSHAKES {
            slots.push(gate.try_enter(ip(n)).expect("under the total cap"));
            n += 1;
        }
        assert!(gate.try_enter(ip(1000)).is_none(), "33rd in total");
        // Slots free on drop, for the address and for the total.
        slots.clear();
        assert_eq!(gate.in_use(), 0);
        assert!(gate.try_enter(ip(1)).is_some());
        assert!(gate.state.lock().unwrap().per_ip.is_empty());
    }

    fn sess(id: u64, addr: u32, age: u64, pairing: bool, base: Instant) -> UnpairedSession {
        UnpairedSession {
            id,
            ip: ip(addr),
            established: base - Duration::from_secs(age),
            pairing,
        }
    }

    #[test]
    fn unpaired_cap_replaces_the_oldest_idle_session() {
        let base = Instant::now() + Duration::from_secs(1000);
        let mut existing: Vec<UnpairedSession> = (0..7)
            .map(|i| sess(i, i as u32, 100 - i, false, base))
            .collect();
        assert_eq!(admit_unpaired(&existing, ip(50)), Admission::Admit);
        existing.push(sess(7, 7, 1, false, base));
        // Full: session 0 is the oldest.
        assert_eq!(admit_unpaired(&existing, ip(50)), Admission::Replace(0));
        // A pairing in progress protects it; the next oldest goes.
        existing[0].pairing = true;
        assert_eq!(admit_unpaired(&existing, ip(50)), Admission::Replace(1));
        // Everyone pairing: the newcomer is refused.
        for s in &mut existing {
            s.pairing = true;
        }
        assert_eq!(admit_unpaired(&existing, ip(50)), Admission::Refuse);
    }

    #[test]
    fn unpaired_cap_per_address() {
        let base = Instant::now() + Duration::from_secs(1000);
        let mut existing = vec![sess(1, 9, 50, false, base), sess(2, 9, 10, false, base)];
        // Third from the address replaces that address's oldest.
        assert_eq!(admit_unpaired(&existing, ip(9)), Admission::Replace(1));
        // Another address is not affected.
        assert_eq!(admit_unpaired(&existing, ip(8)), Admission::Admit);
        existing[0].pairing = true;
        assert_eq!(admit_unpaired(&existing, ip(9)), Admission::Replace(2));
        existing[1].pairing = true;
        assert_eq!(admit_unpaired(&existing, ip(9)), Admission::Refuse);
    }

    #[test]
    fn five_requests_per_minute() {
        let mut l = PairLimiter::default();
        let t0 = Instant::now();
        for i in 0..5 {
            assert!(l.note_request(ip(1), t0 + SEC * i));
        }
        assert!(!l.note_request(ip(1), t0 + SEC * 5), "sixth in a minute");
        assert!(l.note_request(ip(2), t0 + SEC * 5), "other address");
        // The window slides: 60 s after the first request one more fits.
        assert!(!l.note_request(ip(1), t0 + SEC * 59));
        assert!(l.note_request(ip(1), t0 + SEC * 60));
        assert!(!l.note_request(ip(1), t0 + SEC * 60));
    }

    #[test]
    fn cooldown_doubles_up_to_ten_minutes() {
        let secs: Vec<u64> = (1..=8).map(|n| cooldown_for(n).as_secs()).collect();
        assert_eq!(secs, vec![30, 60, 120, 240, 480, 600, 600, 600]);
        assert_eq!(cooldown_for(0), COOLDOWN_BASE);
        assert_eq!(cooldown_for(u32::MAX), COOLDOWN_MAX);
    }

    #[test]
    fn cooldown_by_address_and_by_device_id() {
        let mut l = PairLimiter::default();
        let t0 = Instant::now();
        assert!(!l.in_cooldown(ip(1), "dev-a", t0));
        l.rejected(ip(1), "dev-a", t0);
        // Same address with another id, and same id from another address.
        assert!(l.in_cooldown(ip(1), "dev-b", t0 + SEC));
        assert!(l.in_cooldown(ip(2), "dev-a", t0 + SEC));
        assert!(!l.in_cooldown(ip(2), "dev-b", t0 + SEC));
        // 30 s after the first rejection it is over.
        assert!(l.in_cooldown(ip(1), "dev-a", t0 + SEC * 29));
        assert!(!l.in_cooldown(ip(1), "dev-a", t0 + SEC * 30));
        // Second rejection in a row: 60 s.
        let t1 = t0 + SEC * 31;
        l.rejected(ip(1), "dev-a", t1);
        assert!(l.in_cooldown(ip(1), "dev-a", t1 + SEC * 59));
        assert!(!l.in_cooldown(ip(1), "dev-a", t1 + SEC * 60));
        // Third: 120 s.
        let t2 = t1 + SEC * 61;
        l.rejected(ip(1), "dev-a", t2);
        assert!(l.in_cooldown(ip(1), "dev-a", t2 + SEC * 119));
        assert!(!l.in_cooldown(ip(1), "dev-a", t2 + SEC * 120));
    }

    #[test]
    fn completed_pairing_clears_the_count() {
        let mut l = PairLimiter::default();
        let t0 = Instant::now();
        l.rejected(ip(1), "dev-a", t0);
        l.rejected(ip(1), "dev-a", t0 + SEC);
        assert!(l.in_cooldown(ip(1), "dev-a", t0 + SEC * 2));
        l.completed(ip(1), "dev-a");
        assert!(!l.in_cooldown(ip(1), "dev-a", t0 + SEC * 2));
        // The next rejection starts at 30 s again.
        l.rejected(ip(1), "dev-a", t0 + SEC * 3);
        assert!(!l.in_cooldown(ip(1), "dev-a", t0 + SEC * 33));
    }

    #[test]
    fn an_hour_without_a_request_clears_the_count() {
        let mut l = PairLimiter::default();
        let t0 = Instant::now();
        l.rejected(ip(1), "dev-a", t0);
        l.rejected(ip(1), "dev-a", t0 + SEC);
        // A request after 59 minutes keeps the count alive ...
        let t1 = t0 + SEC * 59 * 60;
        assert!(!l.in_cooldown(ip(1), "dev-a", t1));
        l.rejected(ip(1), "dev-a", t1);
        assert!(
            l.in_cooldown(ip(1), "dev-a", t1 + SEC * 119),
            "third in a row waits 120 s"
        );
        // ... an hour of silence resets it.
        let t2 = t1 + SEC * 119 + COOLDOWN_FORGET;
        assert!(!l.in_cooldown(ip(1), "dev-a", t2));
        l.rejected(ip(1), "dev-a", t2);
        assert!(l.in_cooldown(ip(1), "dev-a", t2 + SEC * 29));
        assert!(!l.in_cooldown(ip(1), "dev-a", t2 + SEC * 30));
    }

    #[test]
    fn bookkeeping_stays_bounded() {
        let mut l = PairLimiter::default();
        let t0 = Instant::now();
        for n in 0..10_000u32 {
            let t = t0 + Duration::from_millis(n as u64);
            l.note_request(ip(n), t);
            l.rejected(ip(n), &format!("dev-{n}"), t);
        }
        let (requests, cooldowns) = l.tracked();
        assert!(requests <= MAX_TRACKED, "{requests} rate windows");
        assert!(cooldowns <= MAX_TRACKED, "{cooldowns} waiting times");
        // The most recent offender is still tracked.
        assert!(l.in_cooldown(ip(9_999), "x", t0 + SEC * 11));
        // Everything expires.
        l.purge(t0 + COOLDOWN_FORGET + SEC * 20);
        assert_eq!(l.tracked(), (0, 0));
    }
}
