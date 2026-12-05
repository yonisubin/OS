//! Certificate chain building and checking, and host-name matching.

use crate::x509::{verify_signature, Certificate};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

/// Why a server's certificate was not accepted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CertError {
    NoCertificate,
    BadEncoding,
    /// No trusted root issued the chain.
    UnknownIssuer,
    Expired,
    NotYetValid,
    /// The certificate is not for this host (names it holds).
    NameMismatch(String),
    BadSignature,
    /// An intermediate is not allowed to issue certificates.
    NotCa,
    ChainTooLong,
}

impl fmt::Display for CertError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            CertError::NoCertificate => write!(f, "the server sent no certificate"),
            CertError::BadEncoding => write!(f, "malformed certificate"),
            CertError::UnknownIssuer => {
                write!(f, "unknown issuer (unable to get local issuer certificate)")
            }
            CertError::Expired => write!(f, "certificate has expired"),
            CertError::NotYetValid => write!(f, "certificate is not yet valid"),
            CertError::NameMismatch(names) => {
                write!(f, "certificate name mismatch (it is for {names})")
            }
            CertError::BadSignature => write!(f, "certificate signature does not verify"),
            CertError::NotCa => write!(f, "issuer is not a certificate authority"),
            CertError::ChainTooLong => write!(f, "certificate chain too long"),
        }
    }
}

/// Trusted root certificates.
#[derive(Clone, Default)]
pub struct TrustStore {
    pub roots: Vec<Certificate>,
}

impl TrustStore {
    /// Parses every certificate in a PEM bundle; malformed ones are skipped.
    pub fn from_pem(text: &[u8]) -> TrustStore {
        let roots = crate::pem::decode_all(text, "CERTIFICATE")
            .iter()
            .filter_map(|d| Certificate::parse(d).ok())
            .collect();
        TrustStore { roots }
    }

    pub fn len(&self) -> usize {
        self.roots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.roots.is_empty()
    }

    pub fn add(&mut self, cert: Certificate) {
        self.roots.push(cert);
    }
}

fn parse_ipv4(host: &str) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    let mut parts = host.split('.');
    for o in out.iter_mut() {
        let p = parts.next()?;
        if p.is_empty() || p.len() > 3 || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *o = p.parse().ok()?;
    }
    parts.next().is_none().then_some(out)
}

/// Whether DNS name pattern `pat` (from a certificate) matches `host`.
/// A `*` is allowed only as the whole leftmost label.
pub fn dns_match(pat: &str, host: &str) -> bool {
    let pat = pat.trim_end_matches('.');
    if let Some(suffix) = pat.strip_prefix("*.") {
        match host.split_once('.') {
            Some((first, rest)) => {
                !first.is_empty() && rest.eq_ignore_ascii_case(suffix) && suffix.contains('.')
            }
            None => false,
        }
    } else {
        pat.eq_ignore_ascii_case(host)
    }
}

/// Whether `cert` is valid for `host` (a DNS name or an IPv4 address).
pub fn matches_host(cert: &Certificate, host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if let Some(ip) = parse_ipv4(&host) {
        return cert.ip_addrs.iter().any(|a| a[..] == ip[..]);
    }
    if cert.dns_names.is_empty() && cert.ip_addrs.is_empty() {
        return cert.common_name().is_some_and(|cn| dns_match(&cn, &host));
    }
    cert.dns_names.iter().any(|p| dns_match(p, &host))
}

fn names_of(cert: &Certificate) -> String {
    let mut v: Vec<String> = cert.dns_names.clone();
    for ip in &cert.ip_addrs {
        if ip.len() == 4 {
            v.push(alloc::format!("{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3]));
        }
    }
    if v.is_empty() {
        v.extend(cert.common_name());
    }
    if v.is_empty() {
        return String::from("no names");
    }
    v.join(", ")
}

fn check_time(cert: &Certificate, now: i64) -> Result<(), CertError> {
    if now < cert.not_before {
        Err(CertError::NotYetValid)
    } else if now > cert.not_after {
        Err(CertError::Expired)
    } else {
        Ok(())
    }
}

fn signed_by(child: &Certificate, issuer: &Certificate) -> bool {
    child.issuer == issuer.subject
        && verify_signature(&issuer.key, child.sig_alg, child.tbs(), &child.signature)
}

/// Checks a chain (leaf first, as sent by the server) for `host`.
pub fn verify_chain(
    chain: &[Certificate],
    store: &TrustStore,
    host: &str,
    now: i64,
) -> Result<(), CertError> {
    let leaf = chain.first().ok_or(CertError::NoCertificate)?;
    if !matches_host(leaf, host) {
        return Err(CertError::NameMismatch(names_of(leaf)));
    }
    let mut cur = leaf;
    let mut used = alloc::vec![false; chain.len()];
    used[0] = true;
    // `below`: intermediates passed so far, for pathLenConstraint.
    for below in 0..10u32 {
        check_time(cur, now)?;
        // A trusted root that issued (or is) the current certificate ends it.
        if store.roots.iter().any(|r| r.der == cur.der) {
            return Ok(());
        }
        let mut name_seen = false;
        for root in &store.roots {
            if root.subject == cur.issuer {
                name_seen = true;
                if signed_by(cur, root) {
                    return check_time(root, now);
                }
            }
        }
        // Otherwise an intermediate sent by the server.
        let next = (1..chain.len()).find(|&i| !used[i] && signed_by(cur, &chain[i]));
        let Some(i) = next else {
            // An issuer we were sent (not yet used) whose signature fails is
            // a bad signature; a self-signed root we do not trust is not.
            let sent = (1..chain.len()).any(|i| !used[i] && chain[i].subject == cur.issuer);
            return Err(if name_seen || sent {
                CertError::BadSignature
            } else {
                CertError::UnknownIssuer
            });
        };
        let issuer = &chain[i];
        match issuer.basic {
            Some((true, len)) => {
                if len.is_some_and(|l| below > l) {
                    return Err(CertError::NotCa);
                }
            }
            _ => return Err(CertError::NotCa),
        }
        if issuer.key_usage.is_some_and(|k| k & (1 << 5) == 0) {
            return Err(CertError::NotCa);
        }
        used[i] = true;
        cur = issuer;
    }
    Err(CertError::ChainTooLong)
}
