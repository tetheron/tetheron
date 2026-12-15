// SPDX-License-Identifier: GPL-3.0-or-later
//! Error type shared by the whole crate.

/// Errors produced by `tether-core`.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Underlying I/O failure.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// rustls reported a failure.
    #[error("TLS error: {0}")]
    Tls(#[from] rustls::Error),
    /// A certificate could not be parsed or has the wrong shape.
    #[error("certificate error: {0}")]
    Certificate(String),
    /// Identity material could not be loaded or generated.
    #[error("identity error: {0}")]
    Identity(String),
    /// A protobuf message could not be decoded.
    #[error("protobuf decode error: {0}")]
    Decode(#[from] prost::DecodeError),
    /// A frame exceeded the limit (4 MiB; 64 KiB from a peer that is not trusted).
    #[error("frame too large: {0} bytes")]
    FrameTooLarge(u32),
    /// The peer violated the protocol.
    #[error("protocol violation: {0}")]
    Protocol(String),
    /// The `Hello` exchange did not complete in time.
    #[error("handshake timed out")]
    HandshakeTimeout,
    /// The trusted-device store could not be read or written.
    #[error("trust store error: {0}")]
    Trust(String),
    /// A user-supplied address could not be parsed or resolved.
    #[error("invalid address: {0}")]
    InvalidAddress(String),
    /// No device with that id is known.
    #[error("unknown device: {0}")]
    UnknownDevice(String),
    /// The device has no authenticated session right now.
    #[error("device not connected: {0}")]
    NotConnected(String),
    /// Pairing could not proceed.
    #[error("pairing error: {0}")]
    Pairing(String),
    /// The peer does not announce `pair.commit` (it predates ADR-0020), so
    /// code pairing with it is not started. Nothing was sent. The matching
    /// `PairingFinished` reason is `upgrade`.
    #[error("upgrade: the other device must be updated before it can pair with a code; update it or pair with the QR code")]
    PairingUpgradeRequired,
    /// A `tether://pair` URI was malformed.
    #[error("invalid QR URI: {0}")]
    InvalidQr(String),
    /// Discovery backend failure.
    #[error("discovery error: {0}")]
    Discovery(String),
    /// The core has been shut down.
    #[error("core is shut down")]
    ShutDown,
    /// The peer did not announce the capability a frame needs.
    #[error("peer does not support {0}")]
    Unsupported(String),
    /// A stream or request was cancelled locally.
    #[error("cancelled")]
    Cancelled,
}

/// Convenience alias.
pub type Result<T> = std::result::Result<T, Error>;
