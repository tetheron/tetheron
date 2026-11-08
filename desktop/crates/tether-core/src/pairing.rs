// SPDX-License-Identifier: GPL-3.0-or-later
//! Pairing primitives: short authentication string, QR proof and the
//! `tether://pair` URI.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use base64::Engine;
use hmac::{Hmac, Mac};
use percent_encoding::{utf8_percent_encode, AsciiSet, CONTROLS};

/// Characters that must be escaped inside a `tether://pair` query value. Everything
/// else (`-._~:/`, digits, letters) stays literal so the QR stays small.
const QR_VALUE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'&')
    .add(b'+')
    .add(b'<')
    .add(b'>')
    .add(b'=')
    .add(b'?')
    .add(b'\'')
    .add(b'\\')
    .add(b'`')
    .add(b'{')
    .add(b'}')
    .add(b'|')
    .add(b'^')
    .add(b'[')
    .add(b']');
use rand::RngCore;
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};

type HmacSha256 = Hmac<Sha256>;

/// Domain separation prefix of the SAS digest.
pub const SAS_DOMAIN: &[u8] = b"tether-sas-v1";
/// Length of a pairing nonce in bytes.
pub const NONCE_LEN: usize = 32;
/// Length of the QR secret in bytes.
pub const QR_SECRET_LEN: usize = 16;
/// How long a QR secret stays valid.
pub const QR_VALIDITY: Duration = Duration::from_secs(5 * 60);
/// Pairing must finish within this time.
pub const PAIRING_TIMEOUT: Duration = Duration::from_secs(60);

/// Compute the 6-digit SAS for two `(device_id, nonce)` pairs. Nonce `a`
/// belongs to `fp_a`, nonce `b` to `fp_b`; argument order is irrelevant.
pub fn sas(fp_a: &str, nonce_a: &[u8], fp_b: &str, nonce_b: &[u8]) -> String {
    let ((fp_lo, n_lo), (fp_hi, n_hi)) = if fp_a.as_bytes() <= fp_b.as_bytes() {
        ((fp_a, nonce_a), (fp_b, nonce_b))
    } else {
        ((fp_b, nonce_b), (fp_a, nonce_a))
    };
    let mut h = Sha256::new();
    h.update(SAS_DOMAIN);
    h.update(fp_lo.as_bytes());
    h.update(fp_hi.as_bytes());
    h.update(n_lo);
    h.update(n_hi);
    let digest = h.finalize();
    let n = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]);
    format!("{:06}", n % 1_000_000)
}

/// `HMAC-SHA256(key = secret, msg = ASCII requester device id)`.
pub fn qr_proof(secret: &[u8], requester_fp: &str) -> [u8; 32] {
    let mut mac = HmacSha256::new_from_slice(secret).expect("HMAC accepts any key length");
    mac.update(requester_fp.as_bytes());
    mac.finalize().into_bytes().into()
}

/// Constant-time check of a QR proof.
pub fn verify_qr_proof(secret: &[u8], requester_fp: &str, proof: &[u8]) -> bool {
    let mut mac = HmacSha256::new_from_slice(secret).expect("HMAC accepts any key length");
    mac.update(requester_fp.as_bytes());
    mac.verify_slice(proof).is_ok()
}

/// 32 random bytes.
pub fn random_nonce() -> [u8; NONCE_LEN] {
    let mut n = [0u8; NONCE_LEN];
    rand::rngs::OsRng.fill_bytes(&mut n);
    n
}

/// A single-use QR secret with a 5-minute lifetime.
#[derive(Clone, Debug)]
pub struct QrSecret {
    secret: [u8; QR_SECRET_LEN],
    created: Instant,
    used: bool,
}

impl QrSecret {
    /// Generate a fresh secret.
    pub fn generate() -> Self {
        let mut secret = [0u8; QR_SECRET_LEN];
        rand::rngs::OsRng.fill_bytes(&mut secret);
        Self {
            secret,
            created: Instant::now(),
            used: false,
        }
    }
    /// Raw bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.secret
    }
    /// base64url without padding, as used in the URI.
    pub fn encoded(&self) -> String {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(self.secret)
    }
    /// Not expired and not yet used.
    pub fn is_valid(&self) -> bool {
        !self.used && self.created.elapsed() < QR_VALIDITY
    }
    /// Validate a proof and consume the secret on success.
    pub fn redeem(&mut self, requester_fp: &str, proof: &[u8]) -> bool {
        if !self.is_valid() {
            return false;
        }
        if verify_qr_proof(&self.secret, requester_fp, proof) {
            self.used = true;
            true
        } else {
            false
        }
    }
}

/// Decoded contents of a `tether://pair?...` URI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QrPayload {
    /// Protocol version (`v`).
    pub version: u32,
    /// Device id of the side that rendered the QR (`id`).
    pub device_id: String,
    /// Human-readable name (`n`).
    pub name: String,
    /// Addresses to try in order (`a`).
    pub addrs: Vec<SocketAddr>,
    /// Raw secret (`s`, base64url without padding).
    pub secret: Vec<u8>,
}

impl QrPayload {
    /// Render as `tether://pair?v=1&id=…&n=…&a=…&s=…`.
    pub fn to_uri(&self) -> String {
        let mut uri = format!(
            "tether://pair?v={}&id={}&n={}",
            self.version,
            self.device_id,
            utf8_percent_encode(&self.name, QR_VALUE_SET)
        );
        for a in &self.addrs {
            uri.push_str("&a=");
            uri.push_str(&utf8_percent_encode(&a.to_string(), QR_VALUE_SET).to_string());
        }
        uri.push_str("&s=");
        uri.push_str(&base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&self.secret));
        uri
    }

    /// Parse a URI produced by [`QrPayload::to_uri`].
    pub fn parse(uri: &str) -> Result<Self> {
        let url = url::Url::parse(uri).map_err(|e| Error::InvalidQr(e.to_string()))?;
        if url.scheme() != "tether" || url.host_str() != Some("pair") {
            return Err(Error::InvalidQr("expected tether://pair".into()));
        }
        let mut version = None;
        let mut device_id = None;
        let mut name = String::new();
        let mut addrs = Vec::new();
        let mut secret = None;
        for (k, v) in url.query_pairs() {
            match k.as_ref() {
                "v" => {
                    version = Some(
                        v.parse::<u32>()
                            .map_err(|_| Error::InvalidQr("bad v".into()))?,
                    )
                }
                "id" => device_id = Some(v.into_owned()),
                "n" => name = v.into_owned(),
                "a" => addrs.push(
                    v.parse::<SocketAddr>()
                        .map_err(|_| Error::InvalidQr(format!("bad address {v}")))?,
                ),
                "s" => {
                    secret = Some(
                        base64::engine::general_purpose::URL_SAFE_NO_PAD
                            .decode(v.as_bytes())
                            .map_err(|_| Error::InvalidQr("bad secret".into()))?,
                    )
                }
                _ => {}
            }
        }
        let device_id = device_id.ok_or_else(|| Error::InvalidQr("missing id".into()))?;
        if device_id.len() != 64 || !device_id.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(Error::InvalidQr("id is not 64 hex chars".into()));
        }
        let secret = secret.ok_or_else(|| Error::InvalidQr("missing secret".into()))?;
        if secret.len() != QR_SECRET_LEN {
            return Err(Error::InvalidQr("secret must be 16 bytes".into()));
        }
        Ok(Self {
            version: version.ok_or_else(|| Error::InvalidQr("missing v".into()))?,
            device_id: device_id.to_ascii_lowercase(),
            name,
            addrs,
            secret,
        })
    }
}

/// True if `id` is a well-formed device id.
pub fn is_device_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FP1: &str = "5b7ad2d123b4cbc97dddc13b75f67df2f68a9150930c9476d059ea53e9b0c915";
    const FP2: &str = "ad75ecdda3a53bf1323b6f6ab6c3ba3c74acf0effb7fc6402e521ab36868a837";

    fn seq(start: u8) -> [u8; 32] {
        let mut n = [0u8; 32];
        for (i, b) in n.iter_mut().enumerate() {
            *b = start + i as u8;
        }
        n
    }

    #[test]
    fn sas_vector_1() {
        assert_eq!(sas(FP1, &seq(0), FP2, &seq(0x20)), "754516");
        assert_eq!(sas(FP2, &seq(0x20), FP1, &seq(0)), "754516");
    }

    #[test]
    fn sas_vector_2() {
        let fa = "0".repeat(64);
        let fb = "f".repeat(64);
        assert_eq!(sas(&fa, &[0u8; 32], &fb, &[0u8; 32]), "246492");
    }

    #[test]
    fn qr_proof_vector() {
        let secret: Vec<u8> = (0u8..16).collect();
        let proof = qr_proof(&secret, FP2);
        assert_eq!(
            hex::encode(proof),
            "9c62474aca6bd1420e62c94879ee5cb6a2c8fd7ac73d6c451d0c30f5b7596565"
        );
        assert!(verify_qr_proof(&secret, FP2, &proof));
        assert!(!verify_qr_proof(&secret, FP1, &proof));
    }

    #[test]
    fn qr_uri_roundtrip() {
        let p = QrPayload {
            version: 1,
            device_id: FP1.into(),
            name: "Mans Laptop & Co".into(),
            addrs: vec![
                "192.168.0.5:7360".parse().unwrap(),
                "[fe80::1]:7360".parse().unwrap(),
            ],
            secret: (0u8..16).collect(),
        };
        let uri = p.to_uri();
        assert!(uri.starts_with("tether://pair?v=1&id="));
        assert!(uri.contains("&s=AAECAwQFBgcICQoLDA0ODw"));
        assert_eq!(QrPayload::parse(&uri).unwrap(), p);
    }

    #[test]
    fn qr_secret_single_use() {
        let mut s = QrSecret::generate();
        let proof = qr_proof(s.bytes(), FP1);
        assert!(!s.redeem(FP2, &proof));
        assert!(s.redeem(FP1, &proof));
        assert!(!s.redeem(FP1, &proof));
        assert!(!s.is_valid());
    }
}
