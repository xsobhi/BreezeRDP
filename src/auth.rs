use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tokio_rustls::{
    TlsAcceptor, TlsConnector,
    rustls::{
        self, ClientConfig, DigitallySignedStruct, RootCertStore, ServerConfig, SignatureScheme,
        client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        crypto::{self, WebPkiSupportedAlgorithms},
        pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
    },
};
use x509_cert::der::Decode;

pub fn public_key(cert: &CertificateDer<'_>) -> Result<Vec<u8>> {
    let parsed = x509_cert::Certificate::from_der(cert)?;
    let bits = &parsed
        .tbs_certificate()
        .subject_public_key_info()
        .subject_public_key;
    Ok(bits
        .as_bytes()
        .context("Unsupported certificate public key")?
        .to_owned())
}

pub struct Identity {
    pub tls: TlsAcceptor,
    pub key: Vec<u8>,
    pub pin: [u8; 32],
}

// Keep a single explicit TLS provider across all three desktop targets.
#[allow(deprecated)]
fn provider() -> Arc<crypto::CryptoProvider> {
    Arc::new(crypto::ring::default_provider())
}

pub fn identity() -> Result<Identity> {
    let (cert, private) = certificate()?;
    kept_identity(cert, private)
}

/// A new self-signed certificate and its private key, both DER.
pub fn certificate() -> Result<(Vec<u8>, Vec<u8>)> {
    let names = vec!["localhost".to_string(), "127.0.0.1".to_string()];
    let pair = rcgen::generate_simple_self_signed(names)?;
    Ok((pair.cert.der().to_vec(), pair.signing_key.serialize_der()))
}

pub fn kept_identity(cert: Vec<u8>, private: Vec<u8>) -> Result<Identity> {
    let cert = CertificateDer::from(cert);
    let key = public_key(&cert)?;
    let pin = Sha256::digest(&cert).into();
    let private = PrivatePkcs8KeyDer::from(private);
    let config = ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![cert], private.into())?;
    Ok(Identity {
        tls: TlsAcceptor::from(Arc::new(config)),
        key,
        pin,
    })
}

pub fn parse_pin(s: &str) -> Result<[u8; 32], String> {
    if s.len() != 64 || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err("Supply all 64 hexadecimal digits from the host".into());
    }
    let mut bytes = [0; 32];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).map_err(|e| e.to_string())?;
    }
    Ok(bytes)
}

pub fn format_pin(bytes: &[u8; 32]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// The out-of-band leaf fingerprint replaces CA/name validation only in pin
// mode. rustls still validates the peer's handshake signature in both versions.
#[derive(Debug)]
struct Pinned([u8; 32], WebPkiSupportedAlgorithms);
impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        leaf: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if Sha256::digest(leaf).as_slice() != self.0 {
            return Err(rustls::Error::General(
                "Server certificate fingerprint mismatch".into(),
            ));
        }
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        crypto::verify_tls12_signature(msg, cert, sig, &self.1)
    }
    fn verify_tls13_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        crypto::verify_tls13_signature(msg, cert, sig, &self.1)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.1.supported_schemes()
    }
}

pub fn connector(pin: Option<[u8; 32]>) -> Result<TlsConnector> {
    let provider = provider();
    let algorithms = provider.signature_verification_algorithms;
    let cfg =
        ClientConfig::builder_with_provider(provider).with_safe_default_protocol_versions()?;
    let cfg = if let Some(pin) = pin {
        cfg.dangerous()
            .with_custom_certificate_verifier(Arc::new(Pinned(pin, algorithms)))
    } else {
        let mut roots = RootCertStore::empty();
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        ensure!(!roots.is_empty(), "No trusted root certificates available");
        cfg.with_root_certificates(roots)
    };
    Ok(TlsConnector::from(Arc::new(cfg.with_no_client_auth())))
}

#[test]
fn pin_roundtrip() {
    assert_eq!(parse_pin(&format_pin(&[0x4c; 32])).unwrap(), [0x4c; 32]);
    assert!(parse_pin(&"é".repeat(32)).is_err());
    assert!(parse_pin("00").is_err());
}
