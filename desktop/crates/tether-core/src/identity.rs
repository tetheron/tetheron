// SPDX-License-Identifier: GPL-3.0-or-later
//! Device identity: a self-signed ECDSA P-256 certificate whose
//! SubjectPublicKeyInfo hash is the device id.

use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

use base64::Engine;
use rcgen::{CertificateParams, DistinguishedName, DnType, KeyPair};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use sha2::{Digest, Sha256};
use time::{Duration, OffsetDateTime};

use crate::error::{Error, Result};

/// Common name used in generated certificates.
pub const CERT_COMMON_NAME: &str = "Tether";
const VALIDITY_DAYS: i64 = 365 * 20;

/// Compute the device id (lowercase hex SHA-256 of the DER SubjectPublicKeyInfo)
/// of an X.509 certificate given as DER.
pub fn fingerprint_of(cert_der: &[u8]) -> Result<String> {
    let (_, cert) = x509_parser::parse_x509_certificate(cert_der)
        .map_err(|e| Error::Certificate(format!("cannot parse certificate: {e}")))?;
    let spki = cert.tbs_certificate.subject_pki.raw;
    Ok(hex::encode(Sha256::digest(spki)))
}

/// Returns true when the certificate's public key is an EC key on P-256.
pub fn is_p256(cert_der: &[u8]) -> Result<bool> {
    let (_, cert) = x509_parser::parse_x509_certificate(cert_der)
        .map_err(|e| Error::Certificate(format!("cannot parse certificate: {e}")))?;
    let alg = &cert.tbs_certificate.subject_pki.algorithm;
    if alg.algorithm != x509_parser::oid_registry::OID_KEY_TYPE_EC_PUBLIC_KEY {
        return Ok(false);
    }
    let curve = alg.parameters.as_ref().and_then(|p| p.as_oid().ok());
    Ok(matches!(curve, Some(oid) if oid == x509_parser::oid_registry::OID_EC_P256))
}

/// Encode DER bytes as a PEM `CERTIFICATE` block.
pub fn der_to_pem(cert_der: &[u8]) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(cert_der);
    let mut out = String::from("-----BEGIN CERTIFICATE-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
        out.push('\n');
    }
    out.push_str("-----END CERTIFICATE-----\n");
    out
}

/// Parse a PEM certificate into DER.
pub fn pem_to_der(cert_pem: &str) -> Result<CertificateDer<'static>> {
    CertificateDer::from_pem_slice(cert_pem.as_bytes())
        .map_err(|e| Error::Certificate(format!("invalid PEM certificate: {e}")))
}

/// This endpoint's key pair and certificate.
#[derive(Debug)]
pub struct Identity {
    cert_der: CertificateDer<'static>,
    key_der: PrivateKeyDer<'static>,
    cert_pem: String,
    key_pem: String,
    device_id: String,
}

impl Identity {
    /// Load the identity from `dir` or create and persist a new one.
    pub fn load_or_create(dir: &Path) -> Result<Self> {
        let key_path = dir.join("identity.key");
        let cert_path = dir.join("identity.crt");
        if key_path.exists() && cert_path.exists() {
            let key_pem = fs::read_to_string(&key_path)?;
            let cert_pem = fs::read_to_string(&cert_path)?;
            return Self::from_pem(&cert_pem, &key_pem);
        }
        let id = Self::generate()?;
        fs::create_dir_all(dir)?;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
        write_private(&key_path, id.key_pem.as_bytes())?;
        fs::write(&cert_path, id.cert_pem.as_bytes())?;
        Ok(id)
    }

    /// Generate a fresh in-memory identity.
    pub fn generate() -> Result<Self> {
        let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)
            .map_err(|e| Error::Identity(format!("key generation failed: {e}")))?;
        let mut params = CertificateParams::new(Vec::<String>::new())
            .map_err(|e| Error::Identity(format!("certificate params: {e}")))?;
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, CERT_COMMON_NAME);
        params.distinguished_name = dn;
        let now = OffsetDateTime::now_utc();
        params.not_before = now - Duration::days(1);
        params.not_after = now + Duration::days(VALIDITY_DAYS);
        let cert = params
            .self_signed(&key)
            .map_err(|e| Error::Identity(format!("self-signing failed: {e}")))?;
        Self::from_pem(&cert.pem(), &key.serialize_pem())
    }

    /// Build from PEM-encoded certificate and PKCS#8 key.
    pub fn from_pem(cert_pem: &str, key_pem: &str) -> Result<Self> {
        let cert_der = pem_to_der(cert_pem)?;
        let key_der = PrivateKeyDer::from_pem_slice(key_pem.as_bytes())
            .map_err(|e| Error::Identity(format!("invalid PEM private key: {e}")))?;
        if !is_p256(&cert_der)? {
            return Err(Error::Identity("certificate key is not P-256".into()));
        }
        let device_id = fingerprint_of(&cert_der)?;
        Ok(Self {
            cert_der,
            key_der,
            cert_pem: cert_pem.to_string(),
            key_pem: key_pem.to_string(),
            device_id,
        })
    }

    /// The device id derived from the certificate.
    pub fn device_id(&self) -> &str {
        &self.device_id
    }
    /// DER certificate.
    pub fn cert_der(&self) -> &CertificateDer<'static> {
        &self.cert_der
    }
    /// A clone of the private key.
    pub fn key_der(&self) -> PrivateKeyDer<'static> {
        self.key_der.clone_key()
    }
    /// PEM certificate.
    pub fn cert_pem(&self) -> &str {
        &self.cert_pem
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(bytes)?;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generate_and_reload_is_stable() {
        let dir = tempfile::tempdir().unwrap();
        let a = Identity::load_or_create(dir.path()).unwrap();
        let b = Identity::load_or_create(dir.path()).unwrap();
        assert_eq!(a.device_id(), b.device_id());
        assert_eq!(a.device_id().len(), 64);
        assert!(a
            .device_id()
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        let mode = fs::metadata(dir.path().join("identity.key"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(is_p256(a.cert_der()).unwrap());
    }

    #[test]
    fn pem_roundtrip() {
        let id = Identity::generate().unwrap();
        let pem = der_to_pem(id.cert_der());
        let der = pem_to_der(&pem).unwrap();
        assert_eq!(der.as_ref(), id.cert_der().as_ref());
        assert_eq!(fingerprint_of(&der).unwrap(), id.device_id());
    }
}
