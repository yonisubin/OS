//! Keys: ssh-ed25519 key pairs in OpenSSH formats, public keys of the
//! types users log in with (ed25519, RSA, ECDSA), fingerprints,
//! `authorized_keys` and `known_hosts`.

use crate::wire::{base64_decode, base64_encode, Reader, Writer};
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use crypto::rsa::{self, HashAlg};
use crypto::{ecdsa, ed25519, sha2};

pub const ED25519: &str = "ssh-ed25519";

/// Signature algorithms we verify, for `server-sig-algs`.
pub const SIG_ALGS: &str =
    "ssh-ed25519,ecdsa-sha2-nistp256,ecdsa-sha2-nistp384,rsa-sha2-256,rsa-sha2-512";

/// An ssh-ed25519 key pair.
#[derive(Clone)]
pub struct Ed25519Key {
    pub seed: [u8; 32],
    pub public: [u8; 32],
    pub comment: String,
}

impl Ed25519Key {
    pub fn from_seed(seed: [u8; 32], comment: &str) -> Ed25519Key {
        Ed25519Key {
            seed,
            public: ed25519::public_key(&seed),
            comment: comment.to_string(),
        }
    }

    /// The public key blob (`string "ssh-ed25519", string key`).
    pub fn public_blob(&self) -> Vec<u8> {
        let mut w = Writer::new();
        w.str(ED25519).string(&self.public);
        w.take()
    }

    /// A signature blob over `data`.
    pub fn sign(&self, data: &[u8]) -> Vec<u8> {
        let mut w = Writer::new();
        w.str(ED25519).string(&ed25519::sign(&self.seed, data));
        w.take()
    }

    pub fn public_key(&self) -> PublicKey {
        PublicKey::Ed25519(self.public)
    }

    /// The `id_ed25519.pub` line.
    pub fn public_line(&self) -> String {
        let mut s = alloc::format!("{ED25519} {}", base64_encode(&self.public_blob(), true));
        if !self.comment.is_empty() {
            s.push(' ');
            s.push_str(&self.comment);
        }
        s
    }

    /// The unencrypted `openssh-key-v1` private key file.
    pub fn to_pem(&self, check: u32) -> String {
        let mut private = Writer::new();
        private
            .u32(check)
            .u32(check)
            .str(ED25519)
            .string(&self.public);
        let mut both = [0u8; 64];
        both[..32].copy_from_slice(&self.seed);
        both[32..].copy_from_slice(&self.public);
        private.string(&both).str(&self.comment);
        let mut i = 1u8;
        while !private.0.len().is_multiple_of(8) {
            private.u8(i);
            i += 1;
        }
        let mut w = Writer::new();
        w.raw(b"openssh-key-v1\0")
            .str("none")
            .str("none")
            .string(b"")
            .u32(1)
            .string(&self.public_blob())
            .string(&private.0);
        let b = base64_encode(&w.0, true);
        let mut s = String::from("-----BEGIN OPENSSH PRIVATE KEY-----\n");
        for c in b.as_bytes().chunks(70) {
            s.push_str(core::str::from_utf8(c).unwrap());
            s.push('\n');
        }
        s.push_str("-----END OPENSSH PRIVATE KEY-----\n");
        s
    }

    /// Reads an `openssh-key-v1` private key (unencrypted ed25519 only).
    pub fn from_pem(text: &str) -> Result<Ed25519Key, &'static str> {
        let begin = "-----BEGIN OPENSSH PRIVATE KEY-----";
        let end = "-----END OPENSSH PRIVATE KEY-----";
        let a = text.find(begin).ok_or("not an OpenSSH private key")? + begin.len();
        let b = text[a..].find(end).ok_or("not an OpenSSH private key")? + a;
        let raw = base64_decode(&text.as_bytes()[a..b]).ok_or("bad base64")?;
        let bad = "malformed private key";
        let rest = raw.strip_prefix(b"openssh-key-v1\0").ok_or(bad)?;
        let mut r = Reader::new(rest);
        let cipher = r.str().map_err(|_| bad)?;
        let _kdf = r.str().map_err(|_| bad)?;
        let _opts = r.string().map_err(|_| bad)?;
        if cipher != "none" {
            return Err("encrypted private keys are not supported");
        }
        if r.u32().map_err(|_| bad)? != 1 {
            return Err(bad);
        }
        let _public = r.string().map_err(|_| bad)?;
        let mut p = Reader::new(r.string().map_err(|_| bad)?);
        let (c1, c2) = (p.u32().map_err(|_| bad)?, p.u32().map_err(|_| bad)?);
        if c1 != c2 {
            return Err(bad);
        }
        if p.str().map_err(|_| bad)? != ED25519 {
            return Err("only ssh-ed25519 keys are supported");
        }
        let public = p.string().map_err(|_| bad)?;
        let both = p.string().map_err(|_| bad)?;
        let comment = p.str().map_err(|_| bad)?;
        if public.len() != 32 || both.len() != 64 {
            return Err(bad);
        }
        let mut seed = [0u8; 32];
        seed.copy_from_slice(&both[..32]);
        let k = Ed25519Key::from_seed(seed, comment);
        if k.public[..] != public[..] {
            return Err(bad);
        }
        Ok(k)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Curve {
    P256,
    P384,
}

/// A public key someone may log in with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PublicKey {
    Ed25519([u8; 32]),
    Rsa { e: Vec<u8>, n: Vec<u8> },
    Ecdsa { curve: Curve, point: Vec<u8> },
}

impl PublicKey {
    pub fn from_blob(blob: &[u8]) -> Option<PublicKey> {
        let mut r = Reader::new(blob);
        let k = match r.str().ok()? {
            ED25519 => {
                let k = r.string().ok()?;
                PublicKey::Ed25519(k.try_into().ok()?)
            }
            "ssh-rsa" => {
                let e = r.mpint().ok()?.to_vec();
                let n = r.mpint().ok()?.to_vec();
                PublicKey::Rsa { e, n }
            }
            t @ ("ecdsa-sha2-nistp256" | "ecdsa-sha2-nistp384") => {
                let curve = if t.ends_with("256") {
                    Curve::P256
                } else {
                    Curve::P384
                };
                let _id = r.str().ok()?;
                PublicKey::Ecdsa {
                    curve,
                    point: r.string().ok()?.to_vec(),
                }
            }
            _ => return None,
        };
        r.is_empty().then_some(k)
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            PublicKey::Ed25519(_) => ED25519,
            PublicKey::Rsa { .. } => "ssh-rsa",
            PublicKey::Ecdsa {
                curve: Curve::P256, ..
            } => "ecdsa-sha2-nistp256",
            PublicKey::Ecdsa { .. } => "ecdsa-sha2-nistp384",
        }
    }

    pub fn blob(&self) -> Vec<u8> {
        let mut w = Writer::new();
        w.str(self.type_name());
        match self {
            PublicKey::Ed25519(k) => {
                w.string(k);
            }
            PublicKey::Rsa { e, n } => {
                w.mpint(e).mpint(n);
            }
            PublicKey::Ecdsa { curve, point } => {
                w.str(if *curve == Curve::P256 {
                    "nistp256"
                } else {
                    "nistp384"
                })
                .string(point);
            }
        }
        w.take()
    }

    /// Whether signature algorithm `alg` goes with this key.
    pub fn accepts(&self, alg: &str) -> bool {
        match self {
            PublicKey::Rsa { .. } => alg == "rsa-sha2-256" || alg == "rsa-sha2-512",
            k => alg == k.type_name(),
        }
    }

    /// Verifies a signature blob over `data`.
    pub fn verify(&self, data: &[u8], sig_blob: &[u8]) -> bool {
        let mut r = Reader::new(sig_blob);
        let (Ok(alg), Ok(sig)) = (r.str(), r.string()) else {
            return false;
        };
        if !self.accepts(alg) {
            return false;
        }
        match self {
            PublicKey::Ed25519(k) => sig
                .try_into()
                .is_ok_and(|s: [u8; 64]| ed25519::verify(k, data, &s)),
            PublicKey::Rsa { e, n } => {
                let h = if alg == "rsa-sha2-256" {
                    HashAlg::Sha256
                } else {
                    HashAlg::Sha512
                };
                n.len() >= 128 && rsa::PublicKey::new(n, e).verify_pkcs1v15(h, data, sig)
            }
            PublicKey::Ecdsa { curve, point } => {
                let mut s = Reader::new(sig);
                let (Ok(rr), Ok(ss)) = (s.mpint(), s.mpint()) else {
                    return false;
                };
                match curve {
                    Curve::P256 => ecdsa::verify(point, &sha2::sha256(data), rr, ss),
                    Curve::P384 => ecdsa::verify_p384(point, &sha2::sha384(data), rr, ss),
                }
            }
        }
    }

    /// `SHA256:...` as printed by ssh-keygen -l.
    pub fn fingerprint(&self) -> String {
        alloc::format!(
            "SHA256:{}",
            base64_encode(&sha2::sha256(&self.blob()), false)
        )
    }

    /// A one-line `type base64` form.
    pub fn to_line(&self) -> String {
        alloc::format!("{} {}", self.type_name(), base64_encode(&self.blob(), true))
    }
}

/// Parses `[options] type base64 [comment]` (authorized_keys or a .pub
/// file); returns the key and its comment.
pub fn parse_public_line(line: &str) -> Option<(PublicKey, String)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let words: Vec<&str> = line.split_whitespace().collect();
    // Skip a leading options field when the first word is not a key type.
    let start = (0..words.len().min(2)).find(|&i| is_key_type(words[i]))?;
    let blob = base64_decode(words.get(start + 1)?.as_bytes())?;
    let k = PublicKey::from_blob(&blob)?;
    if k.type_name() != words[start] {
        return None;
    }
    let comment = words[start + 2..].join(" ");
    Some((k, comment))
}

fn is_key_type(w: &str) -> bool {
    matches!(
        w,
        "ssh-ed25519" | "ssh-rsa" | "ecdsa-sha2-nistp256" | "ecdsa-sha2-nistp384"
    )
}

/// The host name as written in known_hosts.
pub fn known_host_name(host: &str, port: u16) -> String {
    if port == 22 {
        host.to_string()
    } else {
        alloc::format!("[{host}]:{port}")
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum HostCheck {
    /// The key is listed for this host.
    Known,
    /// The host has keys listed, none of which matches.
    Changed,
    /// Nothing is listed for this host.
    Unknown,
}

/// Checks `key` for `name` (from `known_host_name`) in known_hosts text.
/// Hashed (`|1|`) entries are skipped.
pub fn check_known_host(text: &str, name: &str, key: &PublicKey) -> HostCheck {
    let mut seen = false;
    for line in text.lines() {
        let mut w = line.split_whitespace();
        let (Some(hosts), Some(_)) = (w.next(), w.clone().next()) else {
            continue;
        };
        if hosts.starts_with('#') || hosts.starts_with('|') {
            continue;
        }
        if !hosts.split(',').any(|h| h == name) {
            continue;
        }
        let rest: Vec<&str> = w.collect();
        if let Some((k, _)) = parse_public_line(&rest.join(" ")) {
            if k.type_name() == key.type_name() {
                if &k == key {
                    return HostCheck::Known;
                }
                seen = true;
            }
        }
    }
    if seen {
        HostCheck::Changed
    } else {
        HostCheck::Unknown
    }
}
