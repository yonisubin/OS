//! X.509 v3 certificates (RFC 5280): the fields TLS needs.

use crate::der::{self, Reader, Result};
use alloc::string::String;
use alloc::vec::Vec;
use crypto::rsa::HashAlg;

/// A subject public key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PublicKey {
    Rsa {
        n: Vec<u8>,
        e: Vec<u8>,
    },
    /// Uncompressed point (65 bytes).
    P256(Vec<u8>),
    /// Uncompressed point (97 bytes).
    P384(Vec<u8>),
    Ed25519([u8; 32]),
    Unsupported,
}

impl PublicKey {
    pub fn describe(&self) -> String {
        match self {
            PublicKey::Rsa { n, .. } => alloc::format!("RSA {} bits", rsa_bits(n)),
            PublicKey::P256(_) => String::from("ECDSA P-256"),
            PublicKey::P384(_) => String::from("ECDSA P-384"),
            PublicKey::Ed25519(_) => String::from("Ed25519"),
            PublicKey::Unsupported => String::from("unsupported key type"),
        }
    }
}

fn rsa_bits(n: &[u8]) -> usize {
    let n = der::uint(n);
    if n.is_empty() {
        0
    } else {
        8 * n.len() - n[0].leading_zeros() as usize
    }
}

/// A certificate signature algorithm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SigAlg {
    RsaPkcs1(HashAlg),
    RsaPss(HashAlg),
    Ecdsa(HashAlg),
    Ed25519,
    Unsupported,
}

const OID_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
const OID_RSA_SHA256: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0b];
const OID_RSA_SHA384: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0c];
const OID_RSA_SHA512: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0d];
const OID_RSA_PSS: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0a];
const OID_EC: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
const OID_P256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];
const OID_P384: &[u8] = &[0x2b, 0x81, 0x04, 0x00, 0x22];
const OID_ECDSA_SHA256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02];
const OID_ECDSA_SHA384: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x03];
const OID_ECDSA_SHA512: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x04];
const OID_ED25519: &[u8] = &[0x2b, 0x65, 0x70];
const OID_SHA256: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01];
const OID_SHA384: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x02];
const OID_SHA512: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x03];
const OID_CN: &[u8] = &[0x55, 0x04, 0x03];
const OID_O: &[u8] = &[0x55, 0x04, 0x0a];
const OID_SAN: &[u8] = &[0x55, 0x1d, 0x11];
const OID_BASIC: &[u8] = &[0x55, 0x1d, 0x13];
const OID_KEY_USAGE: &[u8] = &[0x55, 0x1d, 0x0f];

/// A parsed certificate. Names are kept as raw DER for exact matching.
#[derive(Clone, Debug)]
pub struct Certificate {
    pub der: Vec<u8>,
    tbs: (usize, usize),
    pub sig_alg: SigAlg,
    pub signature: Vec<u8>,
    pub issuer: Vec<u8>,
    pub subject: Vec<u8>,
    pub not_before: i64,
    pub not_after: i64,
    pub key: PublicKey,
    pub dns_names: Vec<String>,
    pub ip_addrs: Vec<Vec<u8>>,
    /// basicConstraints: (cA, pathLenConstraint), if present.
    pub basic: Option<(bool, Option<u32>)>,
    /// keyUsage bits (bit 0 = digitalSignature ... bit 5 = keyCertSign).
    pub key_usage: Option<u16>,
}

fn sig_alg(alg: &[u8]) -> Result<SigAlg> {
    let mut r = Reader::new(alg);
    let oid = r.expect(der::OID)?;
    Ok(match oid {
        OID_RSA_SHA256 => SigAlg::RsaPkcs1(HashAlg::Sha256),
        OID_RSA_SHA384 => SigAlg::RsaPkcs1(HashAlg::Sha384),
        OID_RSA_SHA512 => SigAlg::RsaPkcs1(HashAlg::Sha512),
        OID_ECDSA_SHA256 => SigAlg::Ecdsa(HashAlg::Sha256),
        OID_ECDSA_SHA384 => SigAlg::Ecdsa(HashAlg::Sha384),
        OID_ECDSA_SHA512 => SigAlg::Ecdsa(HashAlg::Sha512),
        OID_ED25519 => SigAlg::Ed25519,
        OID_RSA_PSS => {
            // RSASSA-PSS-params: [0] hashAlgorithm (default SHA-1).
            let mut p = r.sequence()?;
            let mut hash = None;
            if p.peek_tag() == Some(0xa0) {
                let h = p.expect(0xa0)?;
                let mut h = Reader::new(h).sequence()?;
                hash = Some(match h.expect(der::OID)? {
                    OID_SHA256 => HashAlg::Sha256,
                    OID_SHA384 => HashAlg::Sha384,
                    OID_SHA512 => HashAlg::Sha512,
                    _ => return Ok(SigAlg::Unsupported),
                });
            }
            match hash {
                Some(h) => SigAlg::RsaPss(h),
                None => SigAlg::Unsupported,
            }
        }
        _ => SigAlg::Unsupported,
    })
}

fn public_key(spki: &[u8]) -> Result<PublicKey> {
    let mut r = Reader::new(spki);
    let mut alg = r.sequence()?;
    let oid = alg.expect(der::OID)?;
    let key = der::bits(r.expect(der::BIT_STRING)?)?;
    Ok(match oid {
        OID_RSA => {
            let mut k = Reader::new(key).sequence()?;
            let n = der::uint(k.expect(der::INTEGER)?).to_vec();
            let e = der::uint(k.expect(der::INTEGER)?).to_vec();
            PublicKey::Rsa { n, e }
        }
        OID_EC => match alg.expect(der::OID)? {
            OID_P256 if key.len() == 65 => PublicKey::P256(key.to_vec()),
            OID_P384 if key.len() == 97 => PublicKey::P384(key.to_vec()),
            _ => PublicKey::Unsupported,
        },
        OID_ED25519 if key.len() == 32 => PublicKey::Ed25519(key.try_into().unwrap()),
        _ => PublicKey::Unsupported,
    })
}

/// A directory string as text (UTF-8 and Latin-1-ish types; BMP decoded).
fn dir_string(tag: u8, c: &[u8]) -> String {
    if tag == der::BMP_STRING {
        let units: Vec<u16> = c
            .chunks_exact(2)
            .map(|p| u16::from_be_bytes([p[0], p[1]]))
            .collect();
        return char::decode_utf16(units)
            .map(|r| r.unwrap_or('?'))
            .collect();
    }
    String::from_utf8_lossy(c).into_owned()
}

/// The value of attribute `oid` in a Name (the last one, as is usual).
pub fn name_attr(name: &[u8], oid: &[u8]) -> Option<String> {
    let mut found = None;
    let mut rdns = Reader::new(name).sequence().ok()?;
    while !rdns.is_empty() {
        let mut set = Reader::new(rdns.expect(der::SET).ok()?);
        while !set.is_empty() {
            let mut atv = set.sequence().ok()?;
            let o = atv.expect(der::OID).ok()?;
            let (tag, v) = atv.element().ok()?;
            if o == oid {
                found = Some(dir_string(tag, v));
            }
        }
    }
    found
}

/// A short display form of a Name: "CN=..., O=...".
pub fn name_text(name: &[u8]) -> String {
    let mut parts = Vec::new();
    if let Some(cn) = name_attr(name, OID_CN) {
        parts.push(alloc::format!("CN={cn}"));
    }
    if let Some(o) = name_attr(name, OID_O) {
        parts.push(alloc::format!("O={o}"));
    }
    if parts.is_empty() {
        return String::from("(no name)");
    }
    parts.join(", ")
}

impl Certificate {
    pub fn parse(der_bytes: &[u8]) -> Result<Certificate> {
        let mut outer = Reader::new(der_bytes);
        let (cert, _) = outer.expect_full(der::SEQUENCE)?;
        let mut c = Reader::new(cert);
        let (tbs, tbs_full) = c.expect_full(der::SEQUENCE)?;
        let off = tbs_full.as_ptr() as usize - der_bytes.as_ptr() as usize;
        let alg = c.expect(der::SEQUENCE)?;
        let signature = der::bits(c.expect(der::BIT_STRING)?)?.to_vec();
        let mut t = Reader::new(tbs);
        t.optional(0xa0)?; // version
        t.expect(der::INTEGER)?; // serial
        t.expect(der::SEQUENCE)?; // signature algorithm (repeated)
        let (_, issuer) = t.expect_full(der::SEQUENCE)?;
        let mut validity = t.sequence()?;
        let (tag, v) = validity.element()?;
        let not_before = der::time(tag, v)?;
        let (tag, v) = validity.element()?;
        let not_after = der::time(tag, v)?;
        let (_, subject) = t.expect_full(der::SEQUENCE)?;
        let key = public_key(t.expect(der::SEQUENCE)?)?;
        let mut cert = Certificate {
            der: der_bytes.to_vec(),
            tbs: (off, tbs_full.len()),
            sig_alg: sig_alg(alg)?,
            signature,
            issuer: issuer.to_vec(),
            subject: subject.to_vec(),
            not_before,
            not_after,
            key,
            dns_names: Vec::new(),
            ip_addrs: Vec::new(),
            basic: None,
            key_usage: None,
        };
        t.optional(0x81)?; // issuerUniqueID
        t.optional(0x82)?; // subjectUniqueID
        if let Some(ext) = t.optional(0xa3)? {
            let mut list = Reader::new(ext).sequence()?;
            while !list.is_empty() {
                let mut e = list.sequence()?;
                let oid = e.expect(der::OID)?;
                e.optional(der::BOOLEAN)?; // critical
                let value = e.expect(der::OCTET_STRING)?;
                cert.extension(oid, value)?;
            }
        }
        Ok(cert)
    }

    fn extension(&mut self, oid: &[u8], value: &[u8]) -> Result<()> {
        match oid {
            OID_SAN => {
                let mut names = Reader::new(value).sequence()?;
                while !names.is_empty() {
                    match names.element()? {
                        (0x82, dns) => self
                            .dns_names
                            .push(String::from_utf8_lossy(dns).to_ascii_lowercase()),
                        (0x87, ip) => self.ip_addrs.push(ip.to_vec()),
                        _ => {}
                    }
                }
            }
            OID_BASIC => {
                let mut b = Reader::new(value).sequence()?;
                let ca = b
                    .optional(der::BOOLEAN)?
                    .is_some_and(|v| v.first() == Some(&0xff));
                let len = match b.optional(der::INTEGER)? {
                    Some(v) if v.len() <= 4 => {
                        Some(v.iter().fold(0u32, |a, &x| (a << 8) | x as u32))
                    }
                    _ => None,
                };
                self.basic = Some((ca, len));
            }
            OID_KEY_USAGE => {
                let c = Reader::new(value).expect(der::BIT_STRING)?;
                if let Some((_, rest)) = c.split_first() {
                    // Bit 0 is the most significant bit of the first byte.
                    let mut bits = 0u16;
                    for (i, b) in rest.iter().take(2).enumerate() {
                        for j in 0..8 {
                            if b & (0x80 >> j) != 0 {
                                bits |= 1 << (8 * i + j);
                            }
                        }
                    }
                    self.key_usage = Some(bits);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The signed part (tbsCertificate, whole encoding).
    pub fn tbs(&self) -> &[u8] {
        &self.der[self.tbs.0..self.tbs.0 + self.tbs.1]
    }

    pub fn subject_text(&self) -> String {
        name_text(&self.subject)
    }

    pub fn issuer_text(&self) -> String {
        name_text(&self.issuer)
    }

    pub fn common_name(&self) -> Option<String> {
        name_attr(&self.subject, OID_CN)
    }

    pub fn is_self_issued(&self) -> bool {
        self.subject == self.issuer
    }
}

/// Splits a DER `Ecdsa-Sig-Value` into r and s (leading zeros removed).
pub fn ecdsa_sig(sig: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut r = Reader::new(sig).sequence().ok()?;
    let a = der::uint(r.expect(der::INTEGER).ok()?).to_vec();
    let b = der::uint(r.expect(der::INTEGER).ok()?).to_vec();
    r.is_empty().then_some((a, b))
}

/// Verifies `sig` over `msg` by `key` with a certificate algorithm.
pub fn verify_signature(key: &PublicKey, alg: SigAlg, msg: &[u8], sig: &[u8]) -> bool {
    match (alg, key) {
        (SigAlg::RsaPkcs1(h), PublicKey::Rsa { n, e }) => {
            crypto::rsa::PublicKey::new(n, e).verify_pkcs1v15(h, msg, sig)
        }
        (SigAlg::RsaPss(h), PublicKey::Rsa { n, e }) => {
            crypto::rsa::PublicKey::new(n, e).verify_pss(h, msg, sig)
        }
        (SigAlg::Ecdsa(h), PublicKey::P256(q)) => {
            ecdsa_sig(sig).is_some_and(|(r, s)| crypto::ecdsa::verify(q, &h.digest(msg), &r, &s))
        }
        (SigAlg::Ecdsa(h), PublicKey::P384(q)) => ecdsa_sig(sig)
            .is_some_and(|(r, s)| crypto::ecdsa::verify_p384(q, &h.digest(msg), &r, &s)),
        (SigAlg::Ed25519, PublicKey::Ed25519(k)) => {
            sig.len() == 64 && crypto::ed25519::verify(k, msg, sig.try_into().unwrap())
        }
        _ => false,
    }
}
