use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use tokio_rustls::{
    TlsAcceptor, TlsConnector,
    rustls::{
        self, ClientConfig, DigitallySignedStruct, RootCertStore, ServerConfig, SignatureScheme,
        client::{
            WebPkiServerVerifier,
            danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        },
        crypto::{self, WebPkiSupportedAlgorithms},
        pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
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
    /// The same two again, for game mode's own port.
    pub cert: CertificateDer<'static>,
    pub private: Arc<PrivatePkcs8KeyDer<'static>>,
    #[cfg(test)]
    pub leaf: Vec<u8>,
}

// Keep a single explicit TLS provider across all three desktop targets.
#[allow(deprecated)]
fn provider() -> Arc<crypto::CryptoProvider> {
    Arc::new(crypto::ring::default_provider())
}

/// For the TLS inside the UDP channel, which takes the provider of the process.
pub fn use_ring() {
    let _ = Arc::unwrap_or_clone(provider()).install_default();
}

pub fn server_config(
    cert: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
) -> Result<ServerConfig> {
    Ok(ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)?)
}

pub fn identity() -> Result<Identity> {
    let names = vec!["localhost".to_string(), "127.0.0.1".to_string()];
    let pair = rcgen::generate_simple_self_signed(names)?;
    let cert = pair.cert.der().clone();
    let key = public_key(&cert)?;
    let pin = Sha256::digest(&cert).into();
    #[cfg(test)]
    let leaf = cert.to_vec();
    let private = PrivatePkcs8KeyDer::from(pair.signing_key.serialize_der());
    let config = server_config(cert.clone(), private.clone_key().into())?;
    Ok(Identity {
        tls: TlsAcceptor::from(Arc::new(config)),
        key,
        pin,
        cert,
        private: Arc::new(private),
        #[cfg(test)]
        leaf,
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

pub const MISMATCH: &str = "Server certificate fingerprint mismatch";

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
            return Err(rustls::Error::General(MISMATCH.into()));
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

fn system_roots() -> RootCertStore {
    let mut roots = RootCertStore::empty();
    roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
    roots
}

fn client_config(verifier: Arc<dyn ServerCertVerifier>) -> Result<ClientConfig> {
    Ok(ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth())
}

/// Accepts exactly the certificate with this fingerprint.
pub fn pinned(pin: [u8; 32]) -> Result<ClientConfig> {
    let algorithms = provider().signature_verification_algorithms;
    client_config(Arc::new(Pinned(pin, algorithms)))
}

/// The connection that carries the password. Fails inside the TLS handshake
/// unless the certificate is the pinned one or the system trusts it.
pub fn connector(pin: Option<[u8; 32]>) -> Result<TlsConnector> {
    if let Some(pin) = pin {
        return Ok(TlsConnector::from(Arc::new(pinned(pin)?)));
    }
    let roots = system_roots();
    ensure!(!roots.is_empty(), "No trusted root certificates available");
    let verifier = WebPkiServerVerifier::builder_with_provider(roots.into(), provider()).build()?;
    Ok(TlsConnector::from(Arc::new(client_config(verifier)?)))
}

/// Accepts any certificate and remembers whether the system would have. Only
/// for the look at a computer before a person decides: never send a secret here.
#[derive(Debug)]
pub struct Observer {
    system: Option<Arc<WebPkiServerVerifier>>,
    trusted: Mutex<bool>,
    algorithms: WebPkiSupportedAlgorithms,
}

impl Observer {
    pub fn connector() -> Result<(TlsConnector, Arc<Self>)> {
        let roots = system_roots();
        let system = if roots.is_empty() {
            None
        } else {
            Some(WebPkiServerVerifier::builder_with_provider(roots.into(), provider()).build()?)
        };
        let observer = Arc::new(Self {
            system,
            trusted: Mutex::new(false),
            algorithms: provider().signature_verification_algorithms,
        });
        let connector = TlsConnector::from(Arc::new(client_config(observer.clone())?));
        Ok((connector, observer))
    }

    pub fn system_trust(&self) -> bool {
        *self.trusted.lock().unwrap()
    }
}

impl ServerCertVerifier for Observer {
    fn verify_server_cert(
        &self,
        leaf: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        *self.trusted.lock().unwrap() = self
            .system
            .as_ref()
            .is_some_and(|v| v.verify_server_cert(leaf, chain, name, ocsp, now).is_ok());
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        crypto::verify_tls12_signature(msg, cert, sig, &self.algorithms)
    }
    fn verify_tls13_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        crypto::verify_tls13_signature(msg, cert, sig, &self.algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

/// What a person needs to recognise a certificate.
#[derive(Clone, Debug, PartialEq)]
pub struct Certificate {
    pub pin: [u8; 32],
    pub name: String,
    pub issuer: String,
    pub from: String,
    pub until: String,
}

impl Certificate {
    pub fn read(der: &CertificateDer<'_>) -> Result<Self> {
        let parsed = x509_cert::Certificate::from_der(der)?;
        let cert = parsed.tbs_certificate();
        // The server chooses these texts. Keep them to one short plain line.
        let clean = |s: String| -> String {
            let s: String = s.chars().filter(|c| !c.is_control()).take(120).collect();
            if s.is_empty() { "(none)".into() } else { s }
        };
        let day = |t: &x509_cert::time::Time| {
            let t = t.to_date_time();
            format!("{:04}-{:02}-{:02}", t.year(), t.month(), t.day())
        };
        Ok(Self {
            pin: Sha256::digest(der).into(),
            name: clean(cert.subject().to_string()),
            issuer: clean(cert.issuer().to_string()),
            from: day(&cert.validity().not_before),
            until: day(&cert.validity().not_after),
        })
    }
}

#[test]
fn pin_roundtrip() {
    assert_eq!(parse_pin(&format_pin(&[0x4c; 32])).unwrap(), [0x4c; 32]);
    assert!(parse_pin(&"é".repeat(32)).is_err());
    assert!(parse_pin("00").is_err());
}
