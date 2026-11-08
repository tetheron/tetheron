// SPDX-License-Identifier: GPL-3.0-or-later
//! Tether protocol core.
//!
//! This crate implements everything a Tether endpoint needs below the UI:
//! identity and trust storage, mutual-TLS transport, framing, pairing,
//! discovery, per-connection sessions and the device registry that the
//! daemon exposes over D-Bus. See `docs/protocol.md` for the normative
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
pub mod pairing;
pub mod paths;
pub mod session;
pub mod tls;
pub mod trust;

pub use crate::core::{Core, CoreConfig};
pub use device::{
    BatteryState, Device, DeviceInfoState, DeviceKind, Event, Notification, PairState,
};
pub use error::{Error, Result};
pub use identity::{fingerprint_of, Identity};
pub use paths::Paths;
pub use trust::{TrustStore, TrustedDevice};

/// Capabilities advertised by this implementation in `Hello`.
pub const CAPABILITIES: &[&str] = &[
    "battery",
    "deviceinfo",
    "notifications",
    "notifications.reply",
    "blobs",
];

/// Current time as Unix milliseconds.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
