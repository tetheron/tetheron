//! Generated protobuf types for Tether protocol v1.
#![allow(clippy::all)]

pub mod v1 {
    include!(concat!(env!("OUT_DIR"), "/tether.v1.rs"));
}

/// Protocol version spoken by this build.
pub const PROTOCOL_VERSION: u32 = 1;
/// Default TCP/UDP port.
pub const DEFAULT_PORT: u16 = 7360;
/// TLS ALPN identifier.
pub const ALPN: &[u8] = b"tether/1";
/// mDNS service type.
pub const MDNS_SERVICE: &str = "_tether._tcp";
