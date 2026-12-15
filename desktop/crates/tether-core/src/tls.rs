// SPDX-License-Identifier: GPL-3.0-or-later
//! Mutual TLS 1.3 configuration with Tether's trust-on-first-use rules.
//!
//! Verifiers accept any single self-signed P-256 certificate and never check
//! names, dates or chains. Pairing state is decided after the handshake by
//! fingerprinting the peer certificate (see [`peer_fingerprint`]).

use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{
    ClientConfig, DigitallySignedStruct, DistinguishedName, ServerConfig, SignatureScheme,
};

use crate::error::{Error, Result};
use crate::identity::{fingerprint_of, is_p256, Identity};

/// Server and client configurations built from one identity.
#[derive(Clone)]
pub struct TlsConfigs {
    /// For accepted (inbound) connections.
    pub server: Arc<ServerConfig>,
    /// For dialled (outbound) connections.
    pub client: Arc<ClientConfig>,
}

/// Build TLS 1.3-only configurations with ALPN `tether/1` and mutual auth.
pub fn build(identity: &Identity) -> Result<TlsConfigs> {
    let provider = Arc::new(ring_provider());
    let verifier = Arc::new(TofuVerifier {
        algs: provider.signature_verification_algorithms,
    });
    let certs = vec![identity.cert_der().clone()];

    let mut server = ServerConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(verifier.clone())
        .with_single_cert(certs.clone(), identity.key_der())?;
    server.alpn_protocols = vec![tether_proto::ALPN.to_vec()];

    let mut client = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_auth_cert(certs, identity.key_der())?;
    client.alpn_protocols = vec![tether_proto::ALPN.to_vec()];
    client.enable_sni = false;

    Ok(TlsConfigs {
        server: Arc::new(server),
        client: Arc::new(client),
    })
}

/// Fingerprint the peer's leaf certificate after a completed handshake and
/// check that ALPN negotiated `tether/1`.
pub fn peer_fingerprint(conn: &rustls::CommonState) -> Result<(String, Vec<u8>)> {
    if conn.alpn_protocol() != Some(tether_proto::ALPN) {
        return Err(Error::Protocol(
            "peer did not negotiate ALPN tether/1".into(),
        ));
    }
    let certs = conn
        .peer_certificates()
        .ok_or_else(|| Error::Protocol("peer presented no certificate".into()))?;
    let leaf = certs
        .first()
        .ok_or_else(|| Error::Protocol("peer presented an empty chain".into()))?;
    Ok((fingerprint_of(leaf)?, leaf.to_vec()))
}

/// Verifier implementing the rules of docs/reference/protocol.md.
#[derive(Debug)]
struct TofuVerifier {
    algs: WebPkiSupportedAlgorithms,
}

fn check_leaf(
    end_entity: &CertificateDer<'_>,
    intermediates: &[CertificateDer<'_>],
) -> std::result::Result<(), rustls::Error> {
    if !intermediates.is_empty() {
        return Err(rustls::Error::General(
            "peer sent more than one certificate".into(),
        ));
    }
    match is_p256(end_entity) {
        Ok(true) => Ok(()),
        Ok(false) => Err(rustls::Error::General(
            "peer certificate key is not P-256".into(),
        )),
        Err(e) => Err(rustls::Error::General(format!(
            "unparseable peer certificate: {e}"
        ))),
    }
}

impl ServerCertVerifier for TofuVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        check_leaf(end_entity, intermediates)?;
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::PeerIncompatible(
            rustls::PeerIncompatible::Tls12NotOffered,
        ))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ECDSA_NISTP256_SHA256]
    }
}

impl ClientCertVerifier for TofuVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> std::result::Result<ClientCertVerified, rustls::Error> {
        check_leaf(end_entity, intermediates)?;
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::PeerIncompatible(
            rustls::PeerIncompatible::Tls12NotOffered,
        ))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ECDSA_NISTP256_SHA256]
    }
}

/// The *ring* provider.
///
/// rustls 0.23.48 marks it deprecated because it has no post-quantum key
/// exchange. Tetheron keeps it for now: the other provider (aws-lc-rs) adds
/// a C library to the build and to every package, and the phone's TLS stack
/// (Conscrypt) decides what is negotiated anyway. Changing the provider is a
/// decision of its own, not part of a dependency update.
fn ring_provider() -> CryptoProvider {
    #[allow(deprecated)]
    rustls::crypto::ring::default_provider()
}

/// Make sure a process-wide provider is installed (harmless if already done).
pub fn ensure_provider() {
    if CryptoProvider::get_default().is_none() {
        let _ = ring_provider().install_default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn mutual_handshake_yields_fingerprints() {
        ensure_provider();
        let a = Identity::generate().unwrap();
        let b = Identity::generate().unwrap();
        let ta = build(&a).unwrap();
        let tb = build(&b).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            let mut tls = tokio_rustls::TlsAcceptor::from(ta.server)
                .accept(sock)
                .await
                .unwrap();
            let (fp, _) = peer_fingerprint(tls.get_ref().1).unwrap();
            let mut buf = [0u8; 2];
            tls.read_exact(&mut buf).await.unwrap();
            assert_eq!(&buf, b"hi");
            fp
        });
        let sock = tokio::net::TcpStream::connect(addr).await.unwrap();
        let name = ServerName::IpAddress(addr.ip().into());
        let mut tls = tokio_rustls::TlsConnector::from(tb.client)
            .connect(name, sock)
            .await
            .unwrap();
        let (fp_server, _) = peer_fingerprint(tls.get_ref().1).unwrap();
        tls.write_all(b"hi").await.unwrap();
        let fp_client = server.await.unwrap();
        assert_eq!(fp_server, a.device_id());
        assert_eq!(fp_client, b.device_id());
    }
}
