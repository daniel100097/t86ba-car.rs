//! The phone's side of Android Auto, for tests without a phone.
//!
//! It shares no protocol code with the receiver except the protobuf helpers:
//! framing is written again and TLS uses ring, so that both sides cannot agree
//! on the same mistake. Its certificate comes from a root made for tests, which
//! the released program does not accept.
#![expect(
    dead_code,
    deprecated,
    clippy::panic_in_result_fn,
    clippy::unreachable,
    reason = "test code stops at the first surprise, and no test needs all of it"
)]

use car_projection::wire::{Out, bytes, int};
use rustls::{
    DigitallySignedStruct, DistinguishedName, Error, ServerConfig, ServerConnection,
    SignatureScheme,
    client::danger::HandshakeSignatureValid,
    crypto::{CryptoProvider, ring as provider},
    pki_types::{CertificateDer, PrivateKeyDer, UnixTime, pem::PemObject},
    server::{
        ClientHello, ResolvesServerCert,
        danger::{ClientCertVerified, ClientCertVerifier},
    },
    sign::CertifiedKey,
};
use std::{
    collections::HashMap,
    io::{ErrorKind, Read, Result, Write},
    net::{TcpStream, ToSocketAddrs},
    sync::Arc,
    time::{Duration, Instant},
};

pub const ROOT: &str = include_str!("../data/root.pem");
pub const HEAD_UNIT: &str = include_str!("../data/headunit.pem");
pub const PHONE: &str = include_str!("../data/phone.pem");
pub const STRANGER: &str = include_str!("../data/stranger.pem");
pub const VIDEO: &[u8] = include_bytes!("../data/video.h264");

pub const CONTROL: u8 = 4;

#[derive(Debug)]
struct Certificate(Arc<CertifiedKey>);

impl ResolvesServerCert for Certificate {
    fn resolve(&self, _: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(Arc::clone(&self.0))
    }
}

/// Accepts exactly the test head unit, and only with a valid signature.
#[derive(Debug)]
struct HeadUnitCheck {
    certificate: CertificateDer<'static>,
    public_key: Vec<u8>,
}

impl HeadUnitCheck {
    fn new() -> Self {
        let key = PrivateKeyDer::from_pem_slice(HEAD_UNIT.as_bytes()).unwrap();
        let pair = ring::signature::RsaKeyPair::from_pkcs8(key.secret_der()).unwrap();
        let certificate = CertificateDer::from_pem_slice(HEAD_UNIT.as_bytes()).unwrap();
        let public_key = pair.public().as_ref().to_vec();
        assert!(
            certificate
                .windows(public_key.len())
                .any(|w| w == public_key)
        );
        Self {
            certificate,
            public_key,
        }
    }
}

impl ClientCertVerifier for HeadUnitCheck {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }
    fn verify_client_cert(
        &self,
        leaf: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> std::result::Result<ClientCertVerified, Error> {
        assert_eq!(leaf, &self.certificate);
        Ok(ClientCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        _: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        assert_eq!(signed.scheme, SignatureScheme::RSA_PKCS1_SHA256);
        let algorithm = &ring::signature::RSA_PKCS1_2048_8192_SHA256;
        ring::signature::UnparsedPublicKey::new(algorithm, &self.public_key)
            .verify(message, signed.signature())
            .map_err(|_| Error::General("head unit signature".into()))?;
        Ok(HandshakeSignatureValid::assertion())
    }
    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        unreachable!("TLS 1.3")
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::RSA_PKCS1_SHA256]
    }
}

pub struct Options {
    /// Certificate and key as PEM.
    pub identity: &'static str,
    /// Part of the name of the only cipher suite to offer, or empty.
    pub suite: &'static str,
    /// Key exchange group to offer, likewise.
    pub group: &'static str,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            identity: PHONE,
            suite: "",
            group: "",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub channel: u8,
    pub control: bool,
    pub kind: u16,
    pub body: Vec<u8>,
}

pub struct Phone {
    pub stream: TcpStream,
    tls: ServerConnection,
    pub secure: bool,
    partial: HashMap<u8, Vec<u8>>,
    /// Everything received so far.
    pub log: Vec<Message>,
    /// The part of it that `expect` has not returned yet.
    unread: Vec<Message>,
}

impl Phone {
    /// Connects, retrying while the receiver starts. No handshake yet.
    pub fn connect(address: impl ToSocketAddrs, options: &Options) -> Result<Self> {
        let end = Instant::now() + Duration::from_secs(5);
        let stream = loop {
            match TcpStream::connect(&address) {
                Err(_) if Instant::now() < end => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                stream => break stream?,
            }
        };
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;

        let all = provider::default_provider();
        let named = |name: &dyn std::fmt::Debug, part: &str| format!("{name:?}").contains(part);
        let suites = all.cipher_suites.iter().copied();
        let groups = all.kx_groups.iter().copied();
        let provider = CryptoProvider {
            cipher_suites: suites
                .filter(|s| named(&s.suite(), options.suite))
                .collect(),
            kx_groups: groups.filter(|g| named(&g.name(), options.group)).collect(),
            ..all
        };
        let pem = options.identity.as_bytes();
        let key = PrivateKeyDer::from_pem_slice(pem).unwrap();
        let key = provider::sign::any_supported_type(&key).unwrap();
        // Real phones send their root as well.
        let chain = [pem, ROOT.as_bytes()]
            .into_iter()
            .map(|pem| CertificateDer::from_pem_slice(pem).unwrap());
        let config = ServerConfig::builder_with_provider(Arc::new(provider))
            .with_protocol_versions(&[&rustls::version::TLS12])
            .unwrap()
            .with_client_cert_verifier(Arc::new(HeadUnitCheck::new()))
            .with_cert_resolver(Arc::new(Certificate(Arc::new(CertifiedKey::new(
                chain.collect(),
                key,
            )))));
        Ok(Self {
            stream,
            tls: ServerConnection::new(Arc::new(config)).unwrap(),
            secure: false,
            partial: HashMap::new(),
            log: Vec::new(),
            unread: Vec::new(),
        })
    }

    pub fn send(&mut self, channel: u8, kind: u16, body: impl AsRef<[u8]>) {
        self.send_as(channel, 0, kind, body.as_ref());
    }

    pub fn send_as(&mut self, channel: u8, flags: u8, kind: u16, body: &[u8]) {
        let message = [&kind.to_be_bytes(), body].concat();
        // Phones use fragments of 16128 bytes including their header.
        let parts: Vec<&[u8]> = message.chunks(16120).collect();
        for (i, part) in parts.iter().enumerate() {
            let first = i == 0;
            let last = i + 1 == parts.len();
            let mut payload = part.to_vec();
            let mut flags = flags | u8::from(first) | u8::from(last) << 1;
            if self.secure {
                flags |= 8;
                self.tls.writer().write_all(part).unwrap();
                payload.clear();
                while self.tls.wants_write() {
                    self.tls.write_tls(&mut payload).unwrap();
                }
            }
            let mut frame = vec![channel, flags];
            frame.extend((payload.len() as u16).to_be_bytes());
            if first && !last {
                frame.extend((message.len() as u32).to_be_bytes());
            }
            frame.extend(payload);
            self.stream.write_all(&frame).unwrap();
        }
    }

    /// Reads until one message is complete.
    pub fn receive(&mut self) -> Result<Message> {
        loop {
            let mut head = [0; 4];
            self.stream.read_exact(&mut head)?;
            let [channel, flags, a, b] = head;
            if flags & 3 == 1 {
                self.stream.read_exact(&mut [0; 4])?;
            }
            let mut payload = vec![0; usize::from(u16::from_be_bytes([a, b]))];
            self.stream.read_exact(&mut payload)?;
            assert_eq!(flags & 8 != 0, self.secure, "encryption");
            if self.secure {
                let mut records = &payload[..];
                let mut plain = Vec::new();
                while !records.is_empty() {
                    self.tls.read_tls(&mut records)?;
                    self.tls.process_new_packets().unwrap();
                    match self.tls.reader().read_to_end(&mut plain) {
                        Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                        other => drop(other?),
                    }
                }
                payload = plain;
            }
            let data = self.partial.entry(channel).or_default();
            data.extend(payload);
            if flags & 2 == 0 {
                continue;
            }
            let data = self.partial.remove(&channel).unwrap();
            let message = Message {
                channel,
                control: flags & CONTROL != 0,
                kind: u16::from_be_bytes([data[0], data[1]]),
                body: data[2..].to_vec(),
            };
            self.log.push(message.clone());
            self.unread.push(message.clone());
            if (channel, message.kind) == (0, 11) {
                let time = int(&message.body, 1).unwrap().unwrap();
                self.send(0, 12, Out::new().int(1, time).0);
            }
            return Ok(message);
        }
    }

    /// The next message of a kind. Others stay for later calls.
    pub fn expect(&mut self, channel: u8, kind: u16) -> Message {
        loop {
            let wanted = |m: &Message| (m.channel, m.kind) == (channel, kind);
            if let Some(i) = self.unread.iter().position(wanted) {
                return self.unread.remove(i);
            }
            if let Err(e) = self.receive() {
                panic!("no message {kind:#x} on channel {channel}: {e}");
            }
        }
    }

    pub fn version(&mut self) {
        assert_eq!(self.expect(0, 1).body, [0, 1, 0, 7]);
        self.send(0, 2, [0, 1, 0, 7, 0, 0]);
    }

    /// Runs the TLS handshake up to the head unit's verdict and returns it.
    pub fn authenticate(&mut self) -> i64 {
        loop {
            let message = self.receive().expect("handshake message");
            match (message.channel, message.kind) {
                (0, 3) => {
                    let mut records = &message.body[..];
                    while !records.is_empty() {
                        self.tls.read_tls(&mut records).unwrap();
                        // Refusal alerts are errors here.
                        let _ = self.tls.process_new_packets();
                    }
                    let mut reply = Vec::new();
                    while self.tls.wants_write() {
                        self.tls.write_tls(&mut reply).unwrap();
                    }
                    if !reply.is_empty() {
                        self.send(0, 3, reply);
                    }
                }
                (0, 4) => {
                    let status = int(&message.body, 1).unwrap().unwrap();
                    self.secure = status == 0;
                    assert_eq!(self.secure, !self.tls.is_handshaking());
                    self.unread.clear();
                    return status;
                }
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    pub fn suite(&self) -> String {
        format!("{:?}", self.tls.negotiated_cipher_suite().unwrap().suite())
    }

    /// Asks for the services and returns them by channel.
    pub fn discover(&mut self) -> HashMap<u8, Vec<u8>> {
        let request = Out::new().bytes(4, "Android").bytes(5, "Mock Phone");
        self.send(0, 5, request.0);
        let answer = self.expect(0, 6).body;
        repeated(&answer, 1)
            .into_iter()
            .map(|service| (int(service, 1).unwrap().unwrap() as u8, service.to_vec()))
            .collect()
    }

    pub fn open(&mut self, channel: u8) -> i64 {
        // Priority 0 as sint32, then the service.
        let request = Out::new().int(1, 0).int(2, channel.into());
        self.send_as(channel, CONTROL, 7, &request.0);
        let answer = self.expect(channel, 8);
        assert!(answer.control);
        int(&answer.body, 1).unwrap().unwrap()
    }

    /// Opens a media channel and starts a stream. Returns the window.
    pub fn start(&mut self, channel: u8, codec: i64, session: i64) -> i64 {
        assert_eq!(self.open(channel), 0);
        self.send(channel, 0x8000, Out::new().int(1, codec).0);
        let config = self.expect(channel, 0x8003).body;
        assert_eq!(int(&config, 1).unwrap(), Some(2), "ready");
        assert_eq!(int(&config, 3).unwrap(), Some(0), "configuration 0");
        self.send(channel, 0x8001, Out::new().int(1, session).int(2, 0).0);
        int(&config, 2).unwrap().unwrap()
    }

    pub fn media(&mut self, channel: u8, data: &[u8]) {
        let time = 123_456i64.to_be_bytes();
        self.send(channel, 0, [&time, data].concat());
    }
}

/// All values of a repeated message field, with a separate small decoder.
pub fn repeated(mut data: &[u8], field: u64) -> Vec<&[u8]> {
    fn varint(data: &mut &[u8]) -> u64 {
        let mut value = 0;
        for shift in (0..).step_by(7) {
            let byte = data[0];
            *data = &data[1..];
            value |= u64::from(byte & 127) << shift;
            if byte < 128 {
                break;
            }
        }
        value
    }
    let mut found = Vec::new();
    while !data.is_empty() {
        let key = varint(&mut data);
        let value = varint(&mut data);
        if key & 7 == 2 {
            let (content, rest) = data.split_at(value as usize);
            data = rest;
            if key >> 3 == field {
                found.push(content);
            }
        }
    }
    found
}

/// Splits an H.264 file into parameter sets (`true`) and access units, the way
/// a phone sends them.
pub fn units(stream: &[u8]) -> Vec<(bool, Vec<u8>)> {
    let mut starts: Vec<usize> = (0..stream.len().saturating_sub(3))
        .filter(|&i| stream[i..i + 3] == [0, 0, 1])
        .collect();
    starts.push(stream.len());
    let mut units: Vec<(bool, Vec<u8>)> = Vec::new();
    for range in starts.windows(2) {
        let nal = &stream[range[0]..range[1]];
        let kind = nal[3] & 31;
        let parameters = matches!(kind, 7 | 8);
        let first_slice = nal[4] & 0x80 != 0;
        let joins = match units.last() {
            Some((true, _)) => parameters,
            Some((false, _)) => !parameters && matches!(kind, 1 | 5) && !first_slice,
            None => false,
        };
        if !joins {
            units.push((parameters, Vec::new()));
        }
        units.last_mut().unwrap().1.extend([0]);
        units.last_mut().unwrap().1.extend(nal);
    }
    units
}

/// The single embedded message `field`.
pub fn part(data: &[u8], field: u64) -> &[u8] {
    bytes(data, field).unwrap().expect("missing field")
}

pub fn number(data: &[u8], field: u64) -> i64 {
    int(data, field).unwrap().expect("missing field")
}
