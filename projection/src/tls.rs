//! TLS 1.2 inside protocol messages. The head unit is the client, both sides
//! present a certificate.
//!
//! What is authenticated: the phone must hold a key that the "Google Automotive
//! Link" root certified directly, and must prove it in the handshake. That root
//! also signs head units, and the phone key is the same in every Android Auto
//! installation. So this proves "speaks for the Android Auto app", never "is the
//! owner's phone". Which phone may connect is decided by Bluetooth pairing and
//! by the Wi-Fi key it hands out.
use crate::{Result, bad, crypto, x509::Certificate};
use rustls::{
    CertificateError, ClientConfig, ClientConnection, Connection, DigitallySignedStruct, Error,
    SignatureScheme,
    client::{
        ResolvesClientCert,
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    },
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime, pem::PemObject},
    sign::CertifiedKey,
};
use std::{
    io::{Read, Write},
    sync::Arc,
};

/// Public certificate that signs phones and head units, valid until 2044.
pub const ROOT: &str = include_str!("../certs/google-automotive-link.pem");
/// 2026-01-01. A clock before this was never set, so it says nothing.
const PLAUSIBLE: u64 = 1_767_225_600;

/// The head unit's certificate and private key.
pub struct Identity(Arc<CertifiedKey>);

impl Identity {
    /// Takes PEM text with one RSA key and the certificate chain, leaf first.
    pub fn from_pem(pem: &[u8]) -> Result<Self> {
        let chain: Vec<_> = CertificateDer::pem_slice_iter(pem)
            .collect::<std::result::Result<_, _>>()
            .map_err(|_| bad("invalid certificate in the identity file"))?;
        let key = PrivateKeyDer::from_pem_slice(pem)
            .map_err(|_| bad("no private key in the identity file"))?;
        if chain.is_empty() {
            return Err(bad("no certificate in the identity file"));
        }
        let key = crypto::provider()
            .key_provider
            .load_private_key(key)
            .map_err(bad)?;
        // CertifiedKey::from_der would refuse version 1 certificates.
        Ok(Self(Arc::new(CertifiedKey::new(chain, key))))
    }
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Identity")
    }
}

#[derive(Debug)]
struct Resolver(Arc<CertifiedKey>);

impl ResolvesClientCert for Resolver {
    fn resolve(&self, _: &[&[u8]], _: &[SignatureScheme]) -> Option<Arc<CertifiedKey>> {
        Some(Arc::clone(&self.0))
    }
    fn has_certs(&self) -> bool {
        true
    }
}

#[derive(Debug)]
pub struct Verifier {
    root: CertificateDer<'static>,
}

impl Verifier {
    pub fn new(root_pem: &[u8]) -> Result<Self> {
        let root = CertificateDer::from_pem_slice(root_pem)
            .map_err(|_| bad("invalid root certificate"))?;
        Certificate::parse(&root)?;
        Ok(Self { root })
    }

    pub fn check(&self, leaf: &[u8], now: UnixTime) -> Result<()> {
        let leaf = Certificate::parse(leaf)?;
        leaf.check_issuer(&Certificate::parse(&self.root)?)?;
        // Expiry is only reported. The key is public knowledge in every copy of
        // the app, so its age carries no information, while the car's clock is
        // often wrong and Google lets the shared certificate lapse at times.
        if now.as_secs() > PLAUSIBLE && leaf.valid_at(now) != Some(true) {
            eprintln!("warning: the phone's certificate is outside its validity period");
        }
        Ok(())
    }

    pub fn signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        let hash = crypto::scheme(signed.scheme).ok_or(CertificateError::BadSignature)?;
        Certificate::parse(cert)
            .and_then(|cert| cert.verify(hash, message, signed.signature()))
            .map_err(|_| CertificateError::BadSignature)?;
        Ok(HandshakeSignatureValid::assertion())
    }
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        leaf: &CertificateDer<'_>,
        _chain: &[CertificateDer<'_>],
        _name: &ServerName<'_>,
        _ocsp: &[u8],
        now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, Error> {
        self.check(leaf, now).map_err(|e| {
            eprintln!("phone certificate refused: {e}");
            CertificateError::UnknownIssuer
        })?;
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        self.signature(message, cert, signed)
    }

    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        Err(Error::General("TLS 1.3 is not used".into()))
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        crypto::SCHEMES.to_vec()
    }
}

/// A TLS connection whose records travel in protocol messages.
pub struct Tls(pub Connection);

impl Tls {
    pub fn client(identity: &Identity, verifier: Arc<Verifier>) -> Result<Self> {
        let mut config = ClientConfig::builder_with_provider(Arc::new(crypto::provider()))
            .with_protocol_versions(&[&rustls::version::TLS12])
            .map_err(bad)?
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_client_cert_resolver(Arc::new(Resolver(Arc::clone(&identity.0))));
        config.enable_sni = false;
        config.resumption = rustls::client::Resumption::disabled();
        let name = ServerName::try_from("android-auto").map_err(bad)?;
        let connection = ClientConnection::new(Arc::new(config), name).map_err(bad)?;
        Ok(Self(connection.into()))
    }

    pub fn is_handshaking(&self) -> bool {
        self.0.is_handshaking()
    }

    /// Consumes handshake records. Call [`Tls::pending`] afterwards, also after
    /// an error, for the reply or alert.
    pub fn handshake(&mut self, mut records: &[u8]) -> Result<()> {
        while !records.is_empty() {
            self.0.read_tls(&mut records)?;
            self.0.process_new_packets().map_err(bad)?;
        }
        Ok(())
    }

    pub fn pending(&mut self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        while self.0.wants_write() {
            self.0.write_tls(&mut out)?;
        }
        Ok(out)
    }

    pub fn seal(&mut self, plain: &[u8], out: &mut Vec<u8>) -> Result<()> {
        self.0.writer().write_all(plain)?;
        while self.0.wants_write() {
            self.0.write_tls(out)?;
        }
        Ok(())
    }

    /// Decrypts the records of one frame.
    pub fn open(&mut self, mut records: &[u8]) -> Result<Vec<u8>> {
        let mut plain = Vec::with_capacity(records.len());
        while !records.is_empty() {
            self.0.read_tls(&mut records)?;
            let state = self.0.process_new_packets().map_err(bad)?;
            let ready = state.plaintext_bytes_to_read();
            let start = plain.len();
            plain.resize(start + ready, 0);
            if let Some(space) = plain.get_mut(start..) {
                self.0.reader().read_exact(space)?;
            }
            if state.peer_has_closed() {
                return Err(bad("the phone closed the TLS connection"));
            }
        }
        Ok(plain)
    }
}
