//! TLS 1.2 cipher suites for rustls from pure Rust crates. No C or assembly
//! is needed, so the static ARM build works with rust-lld alone.
use crate::x509::{self, Hash};
use aes_gcm::{Aes128Gcm, Aes256Gcm};
use chacha20poly1305::{
    ChaCha20Poly1305, KeyInit,
    aead::{AeadInOut, consts::U12, consts::U16, inout::InOutBuf},
};
use hmac::{Hmac, Mac};
use p256::{ecdsa::signature::hazmat::PrehashVerifier, elliptic_curve::Generate};
use rustls::{
    CipherSuite, CipherSuiteCommon, ConnectionTrafficSecrets, Error, NamedGroup, PeerMisbehaved,
    SignatureAlgorithm, SignatureScheme, SupportedCipherSuite, Tls12CipherSuite,
    crypto::{
        self, ActiveKeyExchange, CryptoProvider, GetRandomFailed, KeyExchangeAlgorithm,
        KeyProvider, SecureRandom, SharedSecret, SupportedKxGroup, WebPkiSupportedAlgorithms,
        cipher::{
            AeadKey, InboundOpaqueMessage, InboundPlainMessage, Iv, KeyBlockShape,
            MessageDecrypter, MessageEncrypter, Nonce, OutboundOpaqueMessage, OutboundPlainMessage,
            PrefixedPayload, Tls12AeadAlgorithm, UnsupportedOperationError, make_tls12_aad,
        },
        hash::HashAlgorithm,
        tls12::PrfUsingHmac,
    },
    pki_types::{
        AlgorithmIdentifier, InvalidSignature, PrivateKeyDer, SignatureVerificationAlgorithm,
        alg_id,
    },
    sign::{Signer, SigningKey},
};
use sha2::{Digest, Sha256, Sha384};
use std::{marker::PhantomData, sync::Arc};

pub const fn rng() -> getrandom::rand_core::UnwrapErr<getrandom::SysRng> {
    getrandom::rand_core::UnwrapErr(getrandom::SysRng)
}

pub fn provider() -> CryptoProvider {
    CryptoProvider {
        // ChaCha20 first: a Cortex-A7 has no AES instructions.
        cipher_suites: vec![CHACHA20, AES128, AES256],
        kx_groups: vec![&X25519, &P256],
        // Certificates are only ever checked by `x509`.
        signature_verification_algorithms: WebPkiSupportedAlgorithms {
            all: &[],
            mapping: &[],
        },
        secure_random: &System,
        key_provider: &System,
    }
}

/// For servers on the internet, whose certificates lead to a public root.
pub fn internet() -> CryptoProvider {
    CryptoProvider {
        cipher_suites: vec![EC_CHACHA20, EC_AES128, CHACHA20, AES128],
        kx_groups: vec![&X25519, &P256, &P384],
        signature_verification_algorithms: PUBLIC,
        ..provider()
    }
}

static PUBLIC: WebPkiSupportedAlgorithms = WebPkiSupportedAlgorithms {
    all: &[
        &P256_SHA256,
        &P256_SHA384,
        &P384_SHA256,
        &P384_SHA384,
        &RSA_SHA256,
        &RSA_SHA384,
        &RSA_SHA512,
    ],
    // TLS 1.2 names the hash, but does not fix the curve.
    mapping: &[
        (
            SignatureScheme::ECDSA_NISTP256_SHA256,
            &[&P256_SHA256, &P384_SHA256],
        ),
        (
            SignatureScheme::ECDSA_NISTP384_SHA384,
            &[&P384_SHA384, &P256_SHA384],
        ),
        (SignatureScheme::RSA_PKCS1_SHA256, &[&RSA_SHA256]),
        (SignatureScheme::RSA_PKCS1_SHA384, &[&RSA_SHA384]),
        (SignatureScheme::RSA_PKCS1_SHA512, &[&RSA_SHA512]),
    ],
};

#[derive(Clone, Copy, Debug)]
enum Key {
    P256,
    P384,
    Rsa,
}

/// How a certificate can be signed.
#[derive(Debug)]
struct Algorithm(Key, Hash);

static P256_SHA256: Algorithm = Algorithm(Key::P256, Hash::Sha256);
static P256_SHA384: Algorithm = Algorithm(Key::P256, Hash::Sha384);
static P384_SHA256: Algorithm = Algorithm(Key::P384, Hash::Sha256);
static P384_SHA384: Algorithm = Algorithm(Key::P384, Hash::Sha384);
static RSA_SHA256: Algorithm = Algorithm(Key::Rsa, Hash::Sha256);
static RSA_SHA384: Algorithm = Algorithm(Key::Rsa, Hash::Sha384);
static RSA_SHA512: Algorithm = Algorithm(Key::Rsa, Hash::Sha512);

macro_rules! ecdsa {
    ($curve:ident, $key:ident, $digest:ident, $signature:ident) => {{
        let key = $curve::ecdsa::VerifyingKey::from_sec1_bytes($key).ok()?;
        let signature = $curve::ecdsa::Signature::from_der($signature).ok()?;
        key.verify_prehash(&$digest, &signature).ok()
    }};
}

impl Algorithm {
    fn verify(&self, key: &[u8], message: &[u8], signature: &[u8]) -> Option<()> {
        let (_, digest) = self.1.digest(message);
        match self.0 {
            Key::P256 => ecdsa!(p256, key, digest, signature),
            Key::P384 => ecdsa!(p384, key, digest, signature),
            Key::Rsa => {
                let key = x509::Key::parse(key).ok()?;
                key.verify(self.1, message, signature).ok()
            }
        }
    }
}

impl SignatureVerificationAlgorithm for Algorithm {
    fn verify_signature(
        &self,
        key: &[u8],
        message: &[u8],
        signature: &[u8],
    ) -> Result<(), InvalidSignature> {
        self.verify(key, message, signature).ok_or(InvalidSignature)
    }
    fn public_key_alg_id(&self) -> AlgorithmIdentifier {
        match self.0 {
            Key::P256 => alg_id::ECDSA_P256,
            Key::P384 => alg_id::ECDSA_P384,
            Key::Rsa => alg_id::RSA_ENCRYPTION,
        }
    }
    fn signature_alg_id(&self) -> AlgorithmIdentifier {
        match (self.0, self.1) {
            (Key::Rsa, Hash::Sha256) => alg_id::RSA_PKCS1_SHA256,
            (Key::Rsa, Hash::Sha384) => alg_id::RSA_PKCS1_SHA384,
            (Key::Rsa, Hash::Sha512) => alg_id::RSA_PKCS1_SHA512,
            (_, Hash::Sha256) => alg_id::ECDSA_SHA256,
            (_, Hash::Sha384) => alg_id::ECDSA_SHA384,
            (_, Hash::Sha512) => alg_id::ECDSA_SHA512,
        }
    }
}

static EC_SCHEMES: &[SignatureScheme] = &[
    SignatureScheme::ECDSA_NISTP256_SHA256,
    SignatureScheme::ECDSA_NISTP384_SHA384,
];
/// RSA with PKCS #1 v1.5 padding, which every TLS 1.2 peer supports.
pub static SCHEMES: &[SignatureScheme] = &[
    SignatureScheme::RSA_PKCS1_SHA256,
    SignatureScheme::RSA_PKCS1_SHA384,
    SignatureScheme::RSA_PKCS1_SHA512,
];

pub const fn scheme(scheme: SignatureScheme) -> Option<Hash> {
    Some(match scheme {
        SignatureScheme::RSA_PKCS1_SHA256 => Hash::Sha256,
        SignatureScheme::RSA_PKCS1_SHA384 => Hash::Sha384,
        SignatureScheme::RSA_PKCS1_SHA512 => Hash::Sha512,
        _ => return None,
    })
}

macro_rules! suite {
    ($suite:ident, $sign:ident, $hash:ident, $aead:ty) => {
        SupportedCipherSuite::Tls12(&Tls12CipherSuite {
            common: CipherSuiteCommon {
                suite: CipherSuite::$suite,
                hash_provider: &HashOf::<$hash>(PhantomData),
                confidentiality_limit: 1 << 24,
            },
            kx: KeyExchangeAlgorithm::ECDHE,
            sign: $sign,
            aead_alg: &AeadOf::<$aead>(PhantomData),
            prf_provider: &PrfUsingHmac(&HashOf::<$hash>(PhantomData)),
        })
    };
}

static CHACHA20: SupportedCipherSuite = suite!(
    TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256,
    SCHEMES,
    Sha256,
    ChaCha20Poly1305
);
static AES128: SupportedCipherSuite = suite!(
    TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256,
    SCHEMES,
    Sha256,
    Aes128Gcm
);
static AES256: SupportedCipherSuite = suite!(
    TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384,
    SCHEMES,
    Sha384,
    Aes256Gcm
);
static EC_CHACHA20: SupportedCipherSuite = suite!(
    TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256,
    EC_SCHEMES,
    Sha256,
    ChaCha20Poly1305
);
static EC_AES128: SupportedCipherSuite = suite!(
    TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256,
    EC_SCHEMES,
    Sha256,
    Aes128Gcm
);

struct HashOf<H>(PhantomData<H>);
struct HashState<H>(H);

trait Sha: Digest + Clone + Send + Sync + 'static {
    const ALGORITHM: HashAlgorithm;
    fn hmac(key: &[u8]) -> Box<dyn crypto::hmac::Key>;
}

struct HmacKey<M>(M);

macro_rules! sha {
    ($sha:ident, $algorithm:ident) => {
        impl Sha for $sha {
            const ALGORITHM: HashAlgorithm = HashAlgorithm::$algorithm;
            fn hmac(key: &[u8]) -> Box<dyn crypto::hmac::Key> {
                // Takes keys of any length.
                Box::new(HmacKey(Hmac::<$sha>::new_from_slice(key).expect("key")))
            }
        }
        impl crypto::hmac::Key for HmacKey<Hmac<$sha>> {
            fn sign_concat(&self, a: &[u8], b: &[&[u8]], c: &[u8]) -> crypto::hmac::Tag {
                let mut mac = self.0.clone();
                mac.update(a);
                for part in b {
                    mac.update(part);
                }
                mac.update(c);
                crypto::hmac::Tag::new(&mac.finalize().into_bytes())
            }
            fn tag_len(&self) -> usize {
                <$sha as Digest>::output_size()
            }
        }
    };
}
sha!(Sha256, SHA256);
sha!(Sha384, SHA384);

impl<H: Sha> crypto::hmac::Hmac for HashOf<H> {
    fn with_key(&self, key: &[u8]) -> Box<dyn crypto::hmac::Key> {
        H::hmac(key)
    }
    fn hash_output_len(&self) -> usize {
        <H as Digest>::output_size()
    }
}

impl<H: Sha> crypto::hash::Hash for HashOf<H> {
    fn start(&self) -> Box<dyn crypto::hash::Context> {
        Box::new(HashState(H::new()))
    }
    fn hash(&self, data: &[u8]) -> crypto::hash::Output {
        crypto::hash::Output::new(&H::digest(data))
    }
    fn output_len(&self) -> usize {
        <H as Digest>::output_size()
    }
    fn algorithm(&self) -> HashAlgorithm {
        H::ALGORITHM
    }
}

impl<H: Sha> crypto::hash::Context for HashState<H> {
    fn fork_finish(&self) -> crypto::hash::Output {
        crypto::hash::Output::new(&self.0.clone().finalize())
    }
    fn fork(&self) -> Box<dyn crypto::hash::Context> {
        Box::new(Self(self.0.clone()))
    }
    fn finish(self: Box<Self>) -> crypto::hash::Output {
        crypto::hash::Output::new(&self.0.finalize())
    }
    fn update(&mut self, data: &[u8]) {
        self.0.update(data);
    }
}

struct AeadOf<A>(PhantomData<A>);

/// Both kinds use a 96 bit nonce. GCM sends 64 bits of it with every record.
trait Cipher: AeadInOut<NonceSize = U12, TagSize = U16> + KeyInit + Send + Sync + 'static {
    const EXPLICIT: usize;
    fn secrets(key: AeadKey, iv: Iv) -> ConnectionTrafficSecrets;
}
impl Cipher for ChaCha20Poly1305 {
    const EXPLICIT: usize = 0;
    fn secrets(key: AeadKey, iv: Iv) -> ConnectionTrafficSecrets {
        ConnectionTrafficSecrets::Chacha20Poly1305 { key, iv }
    }
}
impl Cipher for Aes128Gcm {
    const EXPLICIT: usize = 8;
    fn secrets(key: AeadKey, iv: Iv) -> ConnectionTrafficSecrets {
        ConnectionTrafficSecrets::Aes128Gcm { key, iv }
    }
}
impl Cipher for Aes256Gcm {
    const EXPLICIT: usize = 8;
    fn secrets(key: AeadKey, iv: Iv) -> ConnectionTrafficSecrets {
        ConnectionTrafficSecrets::Aes256Gcm { key, iv }
    }
}

struct Keyed<A> {
    cipher: A,
    iv: [u8; 12],
}

impl<A: Cipher> Keyed<A> {
    #[expect(
        clippy::expect_used,
        clippy::indexing_slicing,
        reason = "rustls passes exactly the lengths in `key_block_shape`"
    )]
    fn new(key: &AeadKey, fixed: &[u8], explicit: &[u8]) -> Box<Self> {
        let mut iv = [0; 12];
        iv[..fixed.len()].copy_from_slice(fixed);
        iv[fixed.len()..][..explicit.len()].copy_from_slice(explicit);
        let cipher = A::new_from_slice(key.as_ref()).expect("key size");
        Box::new(Self { cipher, iv })
    }
}

impl<A: Cipher> Tls12AeadAlgorithm for AeadOf<A> {
    fn encrypter(&self, key: AeadKey, iv: &[u8], explicit: &[u8]) -> Box<dyn MessageEncrypter> {
        Keyed::<A>::new(&key, iv, explicit)
    }
    fn decrypter(&self, key: AeadKey, iv: &[u8]) -> Box<dyn MessageDecrypter> {
        Keyed::<A>::new(&key, iv, &[])
    }
    fn key_block_shape(&self) -> KeyBlockShape {
        KeyBlockShape {
            enc_key_len: A::key_size(),
            fixed_iv_len: 12 - A::EXPLICIT,
            explicit_nonce_len: A::EXPLICIT,
        }
    }
    fn extract_keys(
        &self,
        key: AeadKey,
        iv: &[u8],
        explicit: &[u8],
    ) -> Result<ConnectionTrafficSecrets, UnsupportedOperationError> {
        let iv = [iv, explicit].concat();
        let iv = iv.try_into().map_err(|_| UnsupportedOperationError)?;
        Ok(A::secrets(key, Iv::new(iv)))
    }
}

impl<A: Cipher> MessageEncrypter for Keyed<A> {
    fn encrypt(
        &mut self,
        message: OutboundPlainMessage<'_>,
        seq: u64,
    ) -> Result<OutboundOpaqueMessage, Error> {
        let size = message.payload.len();
        let nonce = Nonce::new(&Iv::new(self.iv), seq).0;
        let aad = make_tls12_aad(seq, message.typ, message.version, size);
        let mut payload = PrefixedPayload::with_capacity(self.encrypted_payload_len(size));
        let (_, explicit) = nonce.split_at(12 - A::EXPLICIT);
        payload.extend_from_slice(explicit);
        payload.extend_from_chunks(&message.payload);
        let (_, text) = payload
            .as_mut()
            .split_at_mut_checked(A::EXPLICIT)
            .ok_or(Error::EncryptError)?;
        let tag = self
            .cipher
            .encrypt_inout_detached(&nonce.into(), &aad, InOutBuf::from(text))
            .map_err(|_| Error::EncryptError)?;
        payload.extend_from_slice(&tag);
        Ok(OutboundOpaqueMessage::new(
            message.typ,
            message.version,
            payload,
        ))
    }

    fn encrypted_payload_len(&self, size: usize) -> usize {
        size + A::EXPLICIT + 16
    }
}

impl<A: Cipher> MessageDecrypter for Keyed<A> {
    fn decrypt<'a>(
        &mut self,
        mut message: InboundOpaqueMessage<'a>,
        seq: u64,
    ) -> Result<InboundPlainMessage<'a>, Error> {
        let payload = &mut message.payload;
        let size = payload
            .len()
            .checked_sub(A::EXPLICIT + 16)
            .ok_or(Error::DecryptError)?;
        if size > 0x4000 {
            return Err(Error::PeerSentOversizedRecord);
        }
        let aad = make_tls12_aad(seq, message.typ, message.version, size);
        let (explicit, rest) = payload.split_at_mut(A::EXPLICIT);
        let nonce = if explicit.is_empty() {
            Nonce::new(&Iv::new(self.iv), seq).0
        } else {
            let mut nonce = self.iv;
            let (_, tail) = nonce.split_at_mut(12 - A::EXPLICIT);
            tail.copy_from_slice(explicit);
            nonce
        };
        let (text, tag) = rest.split_at_mut(size);
        let tag: [u8; 16] = (&*tag).try_into().map_err(|_| Error::DecryptError)?;
        self.cipher
            .decrypt_inout_detached(&nonce.into(), &aad, InOutBuf::from(text), &tag.into())
            .map_err(|_| Error::DecryptError)?;
        Ok(message.into_plain_message_range(A::EXPLICIT..A::EXPLICIT + size))
    }
}

const BAD_SHARE: Error = Error::PeerMisbehaved(PeerMisbehaved::InvalidKeyShare);

#[derive(Debug)]
struct X25519;
struct X25519Share(x25519_dalek::EphemeralSecret, x25519_dalek::PublicKey);

impl SupportedKxGroup for X25519 {
    fn start(&self) -> Result<Box<dyn ActiveKeyExchange>, Error> {
        let secret = x25519_dalek::EphemeralSecret::random_from_rng(&mut rng());
        let public = (&secret).into();
        Ok(Box::new(X25519Share(secret, public)))
    }
    fn name(&self) -> NamedGroup {
        NamedGroup::X25519
    }
}

impl ActiveKeyExchange for X25519Share {
    fn complete(self: Box<Self>, peer: &[u8]) -> Result<SharedSecret, Error> {
        let peer: [u8; 32] = peer.try_into().map_err(|_| BAD_SHARE)?;
        let secret = self.0.diffie_hellman(&peer.into());
        // RFC 7748: a low order point would make the secret predictable.
        if !secret.was_contributory() {
            return Err(BAD_SHARE);
        }
        Ok(secret.as_bytes()[..].into())
    }
    fn pub_key(&self) -> &[u8] {
        self.1.as_bytes()
    }
    fn group(&self) -> NamedGroup {
        NamedGroup::X25519
    }
}

/// Key exchange on a NIST curve.
macro_rules! curve {
    ($group:ident, $share:ident, $curve:ident, $name:ident) => {
        #[derive(Debug)]
        struct $group;
        struct $share($curve::ecdh::EphemeralSecret, Box<[u8]>);

        impl SupportedKxGroup for $group {
            fn start(&self) -> Result<Box<dyn ActiveKeyExchange>, Error> {
                let secret = $curve::ecdh::EphemeralSecret::generate_from_rng(&mut rng());
                let public = secret.public_key().to_sec1_bytes();
                Ok(Box::new($share(secret, public)))
            }
            fn name(&self) -> NamedGroup {
                NamedGroup::$name
            }
        }

        impl ActiveKeyExchange for $share {
            fn complete(self: Box<Self>, peer: &[u8]) -> Result<SharedSecret, Error> {
                let peer = $curve::PublicKey::from_sec1_bytes(peer).map_err(|_| BAD_SHARE)?;
                Ok(self.0.diffie_hellman(&peer).raw_secret_bytes()[..].into())
            }
            fn pub_key(&self) -> &[u8] {
                &self.1
            }
            fn group(&self) -> NamedGroup {
                NamedGroup::$name
            }
        }
    };
}
curve!(P256, P256Share, p256, secp256r1);
curve!(P384, P384Share, p384, secp384r1);

#[derive(Debug)]
struct System;

impl SecureRandom for System {
    fn fill(&self, buffer: &mut [u8]) -> Result<(), GetRandomFailed> {
        getrandom::fill(buffer).map_err(|_| GetRandomFailed)
    }
}

impl KeyProvider for System {
    fn load_private_key(&self, key: PrivateKeyDer<'static>) -> Result<Arc<dyn SigningKey>, Error> {
        let key = x509::private_key(&key).map_err(|e| Error::General(e.to_string()))?;
        Ok(Arc::new(RsaKey(Arc::new(key))))
    }
}

#[derive(Debug)]
struct RsaKey(Arc<rsa::PrivateKey>);

#[derive(Debug)]
struct RsaSigner(Arc<rsa::PrivateKey>, SignatureScheme, Hash);

impl SigningKey for RsaKey {
    fn choose_scheme(&self, offered: &[SignatureScheme]) -> Option<Box<dyn Signer>> {
        let chosen = SCHEMES.iter().find(|s| offered.contains(s))?;
        Some(Box::new(RsaSigner(
            Arc::clone(&self.0),
            *chosen,
            scheme(*chosen)?,
        )))
    }
    fn algorithm(&self) -> SignatureAlgorithm {
        SignatureAlgorithm::RSA
    }
}

impl Signer for RsaSigner {
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, Error> {
        self.2
            .sign(&self.0, message)
            .map_err(|e| Error::General(e.to_string()))
    }
    fn scheme(&self) -> SignatureScheme {
        self.1
    }
}
