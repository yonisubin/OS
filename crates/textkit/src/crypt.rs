//! SHA-256 based password hashing (`$5$`), compatible with glibc
//! `crypt(3)` (Ulrich Drepper's SHA-crypt specification).

use crate::hash::Sha256;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

const ITOA64: &[u8; 64] = b"./0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

fn b64(out: &mut String, b2: u8, b1: u8, b0: u8, n: usize) {
    let mut w = (b2 as u32) << 16 | (b1 as u32) << 8 | b0 as u32;
    for _ in 0..n {
        out.push(ITOA64[(w & 0x3f) as usize] as char);
        w >>= 6;
    }
}

fn digest(parts: &[&[u8]]) -> [u8; 32] {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p);
    }
    h.finish()
}

/// Hashes `password` with `salt` (at most 16 characters used) and
/// `rounds` (clamped to 1000..=999_999_999; 5000 is the default and is
/// not written into the result).
pub fn sha256_crypt(password: &str, salt: &str, rounds: u32) -> String {
    let pw = password.as_bytes();
    let salt: &[u8] = &salt.as_bytes()[..salt.len().min(16)];
    let rounds = rounds.clamp(1000, 999_999_999);
    let b = digest(&[pw, salt, pw]);
    let mut a = Sha256::new();
    a.update(pw);
    a.update(salt);
    let mut n = pw.len();
    while n > 32 {
        a.update(&b);
        n -= 32;
    }
    a.update(&b[..n]);
    let mut n = pw.len();
    while n > 0 {
        if n & 1 == 1 {
            a.update(&b);
        } else {
            a.update(pw);
        }
        n >>= 1;
    }
    let a = a.finish();
    let mut dp = Sha256::new();
    for _ in 0..pw.len() {
        dp.update(pw);
    }
    let dp = dp.finish();
    let p: Vec<u8> = (0..pw.len()).map(|i| dp[i % 32]).collect();
    let mut ds = Sha256::new();
    for _ in 0..16 + a[0] as usize {
        ds.update(salt);
    }
    let ds = ds.finish();
    let s: Vec<u8> = (0..salt.len()).map(|i| ds[i % 32]).collect();
    let mut c = a;
    for i in 0..rounds {
        let mut h = Sha256::new();
        if i & 1 == 1 {
            h.update(&p);
        } else {
            h.update(&c);
        }
        if i % 3 != 0 {
            h.update(&s);
        }
        if i % 7 != 0 {
            h.update(&p);
        }
        if i & 1 == 1 {
            h.update(&c);
        } else {
            h.update(&p);
        }
        c = h.finish();
    }
    let mut out = String::from("$5$");
    if rounds != 5000 {
        out.push_str(&format!("rounds={rounds}$"));
    }
    out.push_str(core::str::from_utf8(salt).unwrap_or(""));
    out.push('$');
    let order: [(usize, usize, usize); 10] = [
        (0, 10, 20),
        (21, 1, 11),
        (12, 22, 2),
        (3, 13, 23),
        (24, 4, 14),
        (15, 25, 5),
        (6, 16, 26),
        (27, 7, 17),
        (18, 28, 8),
        (9, 19, 29),
    ];
    for (x, y, z) in order {
        b64(&mut out, c[x], c[y], c[z], 4);
    }
    b64(&mut out, 0, c[31], c[30], 3);
    out
}

/// Checks `password` against a stored `$5$` hash.
pub fn verify(password: &str, stored: &str) -> bool {
    let Some(rest) = stored.strip_prefix("$5$") else {
        return false;
    };
    let (rounds, rest) = match rest.strip_prefix("rounds=") {
        Some(r) => match r.split_once('$') {
            Some((n, rest)) => (n.parse().unwrap_or(5000), rest),
            None => return false,
        },
        None => (5000, rest),
    };
    let Some((salt, _)) = rest.split_once('$') else {
        return false;
    };
    let h = sha256_crypt(password, salt, rounds);
    // Constant-time comparison.
    h.len() == stored.len()
        && h.bytes()
            .zip(stored.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// A random salt from `random` bytes (16 characters of ./0-9A-Za-z).
pub fn make_salt(random: &[u8; 16]) -> String {
    random
        .iter()
        .map(|b| ITOA64[(b & 63) as usize] as char)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_vectors() {
        assert_eq!(
            sha256_crypt("Hello world!", "saltstring", 5000),
            "$5$saltstring$5B8vYYiY.CVt1RlTTf8KbXBH3hsxY/GNooZaBBGWEc5"
        );
        assert_eq!(
            sha256_crypt("Hello world!", "saltstringsaltstring", 10000),
            "$5$rounds=10000$saltstringsaltst$3xv.VbSHBb41AL9AvLeujZkZRBAwqFMz2.opqey6IcA"
        );
        assert_eq!(
            sha256_crypt(
                "we have a short salt string but not a short password",
                "roundstoolow",
                10
            ),
            "$5$rounds=1000$roundstoolow$p20OiWa5GmKDHyeQuvXKgAXjYozUMLD5yQL6RzRpZCC"
        );
        // Cross-checked with `openssl passwd -5`.
        assert_eq!(
            sha256_crypt("rux32", "abcdefgh", 5000),
            "$5$abcdefgh$rwTc3sHArUhdkhLmUFl7IuG08ohzLIRyZMSrZzmwesC"
        );
        let h = sha256_crypt("rux32", "abcdefgh", 1000);
        assert!(verify("rux32", &h));
        assert!(!verify("rux33", &h));
    }
}
