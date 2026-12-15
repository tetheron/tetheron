// SPDX-License-Identifier: GPL-3.0-or-later
//! Tether protocol core.
//!
//! This crate implements everything a Tether endpoint needs below the UI:
//! identity and trust storage, mutual-TLS transport, framing, pairing,
//! discovery, per-connection sessions and the device registry that the
//! daemon exposes over D-Bus. See `docs/reference/protocol.md` for the normative
//! description of the wire protocol.

#![forbid(unsafe_code)]

pub use tether_proto as proto;

pub mod blobs;
pub mod core;
pub mod device;
pub mod discovery;
pub mod error;
pub mod framing;
pub mod identity;
pub mod limits;
pub mod pairing;
pub mod paths;
pub mod session;
pub mod streams;
pub mod tls;
pub mod trust;

pub use crate::core::{Core, CoreConfig};
pub use device::{
    BatteryState, Device, DeviceInfoState, DeviceKind, Event, Notification, PairState, PeerRequest,
};
pub use error::{Error, Result};
pub use identity::{fingerprint_of, Identity};
pub use paths::Paths;
pub use streams::{ExpectedStream, OutgoingStream, StreamCounts, StreamDirection, StreamSource};
pub use trust::{TrustStore, TrustedDevice};

/// Capabilities advertised by this implementation in `Hello`
/// (docs/reference/protocol.md "Capabilities"; keep in sync with the Android `Protocol.kt`).
pub const CAPABILITIES: &[&str] = &[
    "pair.commit",
    "battery",
    "deviceinfo",
    "notifications",
    "notifications.reply",
    "blobs",
    "disconnect",
    "streams",
    "messages",
    "messages.mms",
    "contacts",
    "media",
    "volume",
    "dnd",
    "ring",
    "connectivity",
    "clipboard",
    "files",
    "photos",
    "calls",
    "calls.dial",
    "calllog",
    "bluetooth",
    "enhance",
    "apps",
];

/// Capabilities introduced in Milestone 3. Frames that need one of these are
/// only processed when *both* sides announced it (inbound gating; the send
/// side is always gated on the peer's `Hello`).
pub const M3_CAPABILITIES: &[&str] = &["calls", "calls.dial", "calllog", "bluetooth"];

/// Capability introduced in Milestone 4.1 (enhanced tier through adb;
/// ADR-0016). Gated on both sides like the Milestone 3 ones.
pub const M4_CAPABILITIES: &[&str] = &["enhance", "apps"];

/// Current time as Unix milliseconds.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
