//! Just enough X.509 to check that the Android Auto root signed the phone's
//! certificate. The certificates in use are version 1, which webpki refuses.
use crate::{Result, bad, number};
use rsa::{Pkcs1v15Sign, PublicKey, traits::PublicKeyParts};
use rustls::pki_types::{PrivateKeyDer, UnixTime};
use sha2::{Digest, Sha256, Sha384, Sha512};

const INTEGER: u8 = 0x02;
const BIT_STRING: u8 = 0x03;
const OCTET_STRING: u8 = 0x04;
const SEQUENCE: u8 = 0x30;
const RSA: [u8; 9] = [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 1];

struct Der<'a>(&'a [u8]);

impl<'a> Der<'a> {
    /// Returns tag, content and the complete element.
    fn next(&mut self) -> Result<(u8, &'a [u8], &'a [u8])> {
        let short = || bad("truncated certificate");
        let (&[tag, first], rest) = self.0.split_first_chunk().ok_or_else(short)?;
        let (size, rest) = if first < 0x80 {
            (usize::from(first), rest)
        } else {
            let (digits, rest) = rest
                .split_at_checked(usize::from(first & 0x7f))
                .filter(|(digits, _)| (1..=3).contains(&digits.len()))
                .ok_or_else(short)?;
            (digits.iter().fold(0, |n, &d| n << 8 | usize::from(d)), rest)
        };
        let (content, rest) = rest.split_at_checked(size).ok_or_else(short)?;
        let whole = self.0.len() - rest.len();
        let whole = self.0.get(..whole).ok_or_else(short)?;
        self.0 = rest;
        Ok((tag, content, whole))
    }

    fn expect(&mut self, wanted: u8) -> Result<&'a [u8]> {
        match self.next()? {
            (tag, content, _) if tag == wanted => Ok(content),
            _ => Err(bad("unexpected certificate field")),
        }
    }

    fn integer(&mut self) -> Result<rsa::BoxedUint> {
        let bytes = self.expect(INTEGER)?;
        let bytes = match bytes {
            [0, rest @ ..] => rest,
            _ => bytes,
        };
        let bits = (number::size(bytes.len()) * 8).next_multiple_of(64);
        rsa::BoxedUint::from_be_slice(bytes, bits).map_err(|_| bad("invalid key"))
    }
}

/// An RSA key of at least 2048 bits.
pub struct Key(PublicKey);

impl Key {
    /// Takes modulus and exponent, as they are in certificates.
    pub fn parse(der: &[u8]) -> Result<Self> {
        let mut key = Der(Der(der).expect(SEQUENCE)?);
        PublicKey::new(key.integer()?, key.integer()?)
            .ok()
            .filter(|key| key.size() >= 256)
            .map(Self)
            .ok_or_else(|| bad("unsuitable certificate key"))
    }

    /// PKCS #1 v1.5, as TLS 1.2 and certificates use it.
    pub fn verify(&self, hash: Hash, message: &[u8], signature: &[u8]) -> Result<()> {
        let (padding, digest) = hash.digest(message);
        self.0
            .verify(padding, &digest, signature)
            .map_err(|_| bad("wrong signature"))
    }
}

pub struct Certificate<'a> {
    signed: &'a [u8],
    issuer: &'a [u8],
    subject: &'a [u8],
    validity: &'a [u8],
    algorithm: &'a [u8],
    signature: &'a [u8],
    key: Key,
}

impl<'a> Certificate<'a> {
    pub fn parse(der: &'a [u8]) -> Result<Self> {
        let mut outer = Der(Der(der).expect(SEQUENCE)?);
        let (_, body, signed) = outer.next()?;
        let algorithm = outer.expect(SEQUENCE)?;
        let signature = bits(outer.expect(BIT_STRING)?)?;

        let mut body = Der(body);
        if body.0.first() == Some(&0xa0) {
            body.next()?; // version, absent in version 1
        }
        body.expect(INTEGER)?; // serial number
        if body.expect(SEQUENCE)? != algorithm {
            return Err(bad("certificate names two signature algorithms"));
        }
        let issuer = body.expect(SEQUENCE)?;
        let validity = body.expect(SEQUENCE)?;
        let subject = body.expect(SEQUENCE)?;
        let mut key = Der(body.expect(SEQUENCE)?);
        if Der(key.expect(SEQUENCE)?).expect(6)? != RSA {
            return Err(bad("certificate key is not RSA"));
        }
        let key = Key::parse(bits(key.expect(BIT_STRING)?)?)?;
        Ok(Self {
            signed,
            issuer,
            subject,
            validity,
            algorithm,
            signature,
            key,
        })
    }

    /// Direct issuance only: a version 1 certificate cannot say whether it may
    /// sign others, so nothing but the root itself is accepted as an issuer.
    pub fn check_issuer(&self, root: &Certificate<'_>) -> Result<()> {
        let scheme = match Der(self.algorithm).expect(6)? {
            [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 11] => Hash::Sha256,
            [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 12] => Hash::Sha384,
            [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 13] => Hash::Sha512,
            other => {
                return Err(bad(format!("unsupported certificate signature {other:x?}")));
            }
        };
        if self.issuer != root.subject {
            return Err(bad("the certificate has a different issuer"));
        }
        root.verify(scheme, self.signed, self.signature)
    }

    pub fn verify(&self, hash: Hash, message: &[u8], signature: &[u8]) -> Result<()> {
        self.key.verify(hash, message, signature)
    }

    /// Whether `now` lies in the validity period. None if the certificate uses
    /// a date format that RFC 5280 does not allow.
    pub fn valid_at(&self, now: UnixTime) -> Option<bool> {
        let mut period = Der(self.validity);
        let mut next = || {
            period
                .next()
                .ok()
                .and_then(|(tag, text, _)| time(tag, text))
        };
        let (from, until) = (next()?, next()?);
        Some((from..=until).contains(&now.as_secs()))
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Hash {
    Sha256,
    Sha384,
    Sha512,
}

impl Hash {
    pub fn digest(self, message: &[u8]) -> (Pkcs1v15Sign, Vec<u8>) {
        match self {
            Self::Sha256 => (
                Pkcs1v15Sign::new::<Sha256>(),
                Sha256::digest(message).to_vec(),
            ),
            Self::Sha384 => (
                Pkcs1v15Sign::new::<Sha384>(),
                Sha384::digest(message).to_vec(),
            ),
            Self::Sha512 => (
                Pkcs1v15Sign::new::<Sha512>(),
                Sha512::digest(message).to_vec(),
            ),
        }
    }

    pub fn sign(self, key: &rsa::PrivateKey, message: &[u8]) -> Result<Vec<u8>> {
        let (padding, digest) = self.digest(message);
        key.sign_with_rng(&mut crate::crypto::rng(), padding, &digest)
            .map_err(|_| bad("signing failed"))
    }
}

fn bits(content: &[u8]) -> Result<&[u8]> {
    match content {
        [0, rest @ ..] => Ok(rest),
        _ => Err(bad("partial byte in certificate")),
    }
}

/// `UTCTime` YYMMDDHHMMSSZ or `GeneralizedTime` YYYYMMDDHHMMSSZ in Unix seconds.
fn time(tag: u8, text: &[u8]) -> Option<u64> {
    let (digits, b"Z") = text.split_at_checked(if tag == 0x18 { 14 } else { 12 })? else {
        return None;
    };
    let mut pairs = digits.chunks(2).map(|p| match p {
        [a @ b'0'..=b'9', b @ b'0'..=b'9'] => Some(i64::from((a - b'0') * 10 + (b - b'0'))),
        _ => None,
    });
    let mut next = || pairs.next().flatten();
    let mut year = next()?;
    if tag == 0x18 {
        year = year * 100 + next()?;
    } else {
        year += if year < 50 { 2000 } else { 1900 };
    }
    let (month, day, hour, minute, second) = (next()?, next()?, next()?, next()?, next()?);
    // Days since 1970, counting years from March so leap days come last.
    let (y, m) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let days = 365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + day - 1 - 719_468;
    u64::try_from(((days * 24 + hour) * 60 + minute) * 60 + second).ok()
}

/// Reads an RSA private key in PKCS #1 or PKCS #8 form.
pub fn private_key(key: &PrivateKeyDer<'_>) -> Result<rsa::PrivateKey> {
    let der = match key {
        PrivateKeyDer::Pkcs1(key) => key.secret_pkcs1_der(),
        PrivateKeyDer::Pkcs8(key) => {
            let mut outer = Der(Der(key.secret_pkcs8_der()).expect(SEQUENCE)?);
            outer.expect(INTEGER)?;
            outer.expect(SEQUENCE)?;
            outer.expect(OCTET_STRING)?
        }
        _ => return Err(bad("the private key is not RSA")),
    };
    let mut fields = Der(Der(der).expect(SEQUENCE)?);
    fields.integer()?;
    let (n, e, d) = (fields.integer()?, fields.integer()?, fields.integer()?);
    let primes = vec![fields.integer()?, fields.integer()?];
    rsa::PrivateKey::from_components(n, e, d, primes).map_err(|_| bad("invalid private key"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::pki_types::{CertificateDer, pem::PemObject};
    use std::time::Duration;

    fn load(pem: &str) -> Vec<CertificateDer<'static>> {
        CertificateDer::pem_slice_iter(pem.as_bytes())
            .map(|c| c.unwrap())
            .collect()
    }

    #[test]
    fn the_built_in_root_is_the_published_one() {
        let der = &load(crate::tls::ROOT)[0];
        let digest: [u8; 32] = Sha256::digest(der).into();
        assert_eq!(digest[..6], [0x49, 0xe5, 0x2e, 0xfc, 0x13, 0xad]);
        let root = Certificate::parse(der).unwrap();
        assert_eq!(root.issuer, root.subject);
        let at = |s| root.valid_at(UnixTime::since_unix_epoch(Duration::from_secs(s)));
        // 2014-06-06 18:28:19 to 2044-06-05 18:28:19
        assert_eq!(at(1_402_079_298), Some(false));
        assert_eq!(at(1_402_079_299), Some(true));
        assert_eq!(at(2_348_764_099), Some(true));
        assert_eq!(at(2_348_764_100), Some(false));
        // Its own signature uses SHA-1, which must stay unsupported.
        assert!(root.check_issuer(&root).is_err());
    }

    #[test]
    fn checks_the_issuer_of_version_1_certificates() {
        let root = load(include_str!("../tests/data/root.pem"));
        let phone = load(include_str!("../tests/data/phone.pem"));
        let root = Certificate::parse(&root[0]).unwrap();
        let google = load(crate::tls::ROOT);
        let google = Certificate::parse(&google[0]).unwrap();
        let cert = Certificate::parse(&phone[0]).unwrap();
        cert.check_issuer(&root).unwrap();
        assert!(cert.check_issuer(&google).is_err());
        assert!(cert.check_issuer(&cert).is_err());

        // No single flipped bit in the signed part or signature goes unnoticed.
        for i in 0..phone[0].len() {
            let mut der = phone[0].to_vec();
            der[i] ^= 1 << (i % 8);
            assert!(
                Certificate::parse(&der)
                    .and_then(|c| c.check_issuer(&root))
                    .is_err(),
                "byte {i}"
            );
            assert!(Certificate::parse(&phone[0][..i]).is_err());
        }
    }
}
