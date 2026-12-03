//! Unsigned big integers (little-endian 32-bit limbs) and Montgomery
//! arithmetic modulo an odd number, for RSA and P-256 signature
//! verification. Not constant-time: used on public values only.

use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Ordering;

/// Limbs from big-endian bytes, padded to `limbs` limbs (at least).
pub fn from_be(b: &[u8], limbs: usize) -> Vec<u32> {
    let n = limbs.max(b.len().div_ceil(4));
    let mut v = vec![0u32; n];
    for (i, byte) in b.iter().rev().enumerate() {
        v[i / 4] |= (*byte as u32) << (8 * (i % 4));
    }
    v
}

/// Big-endian bytes of exactly `len` bytes (high bytes dropped).
pub fn to_be(a: &[u32], len: usize) -> Vec<u8> {
    let mut out = vec![0u8; len];
    for i in 0..len {
        let limb = a.get(i / 4).copied().unwrap_or(0);
        out[len - 1 - i] = (limb >> (8 * (i % 4))) as u8;
    }
    out
}

pub fn is_zero(a: &[u32]) -> bool {
    a.iter().all(|&x| x == 0)
}

pub fn cmp(a: &[u32], b: &[u32]) -> Ordering {
    let n = a.len().max(b.len());
    for i in (0..n).rev() {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return x.cmp(&y);
        }
    }
    Ordering::Equal
}

/// a -= b (requires a >= b; same length as a).
fn sub_in(a: &mut [u32], b: &[u32]) {
    let mut borrow = 0i64;
    for i in 0..a.len() {
        let d = a[i] as i64 - b.get(i).copied().unwrap_or(0) as i64 + borrow;
        a[i] = d as u32;
        borrow = d >> 32;
    }
}

/// a += b; returns the carry.
fn add_in(a: &mut [u32], b: &[u32]) -> u32 {
    let mut carry = 0u64;
    for i in 0..a.len() {
        let s = a[i] as u64 + b.get(i).copied().unwrap_or(0) as u64 + carry;
        a[i] = s as u32;
        carry = s >> 32;
    }
    carry as u32
}

/// Arithmetic modulo an odd `n` in Montgomery form (R = 2^(32k)).
#[derive(Clone)]
pub struct Mont {
    pub n: Vec<u32>,
    n0inv: u32,
    r2: Vec<u32>,
    one: Vec<u32>,
}

impl Mont {
    pub fn new(n: &[u32]) -> Mont {
        let mut n = n.to_vec();
        while n.len() > 1 && *n.last().unwrap() == 0 {
            n.pop();
        }
        assert!(n[0] & 1 == 1, "Montgomery modulus must be odd");
        let k = n.len();
        // -n^-1 mod 2^32 by Newton iteration.
        let mut inv: u32 = 1;
        for _ in 0..5 {
            inv = inv.wrapping_mul(2u32.wrapping_sub(n[0].wrapping_mul(inv)));
        }
        let n0inv = inv.wrapping_neg();
        // R mod n and R^2 mod n by doubling.
        let mut x = vec![0u32; k];
        x[0] = 1;
        let dbl = |x: &mut Vec<u32>| {
            let y = x.clone();
            let c = add_in(x, &y);
            if c != 0 || cmp(x, &n) != Ordering::Less {
                sub_in(x, &n);
            }
        };
        if cmp(&x, &n) != Ordering::Less {
            x = vec![0; k];
        }
        for _ in 0..32 * k {
            dbl(&mut x);
        }
        let one = x.clone();
        for _ in 0..32 * k {
            dbl(&mut x);
        }
        Mont {
            n,
            n0inv,
            r2: x,
            one,
        }
    }

    pub fn len(&self) -> usize {
        self.n.len()
    }

    pub fn is_empty(&self) -> bool {
        self.n.is_empty()
    }

    /// a * b * R^-1 mod n (CIOS).
    pub fn mul(&self, a: &[u32], b: &[u32]) -> Vec<u32> {
        let k = self.n.len();
        let mut t = vec![0u32; k + 2];
        for i in 0..k {
            let ai = a.get(i).copied().unwrap_or(0) as u64;
            let mut c = 0u64;
            for j in 0..k {
                let s = t[j] as u64 + ai * b.get(j).copied().unwrap_or(0) as u64 + c;
                t[j] = s as u32;
                c = s >> 32;
            }
            let s = t[k] as u64 + c;
            t[k] = s as u32;
            t[k + 1] = (s >> 32) as u32;
            let m = t[0].wrapping_mul(self.n0inv) as u64;
            let s = t[0] as u64 + m * self.n[0] as u64;
            let mut c = s >> 32;
            for j in 1..k {
                let s = t[j] as u64 + m * self.n[j] as u64 + c;
                t[j - 1] = s as u32;
                c = s >> 32;
            }
            let s = t[k] as u64 + c;
            t[k - 1] = s as u32;
            t[k] = t[k + 1] + (s >> 32) as u32;
            t[k + 1] = 0;
        }
        let mut r: Vec<u32> = t[..k].to_vec();
        if t[k] != 0 || cmp(&r, &self.n) != Ordering::Less {
            sub_in(&mut r, &self.n);
        }
        r
    }

    /// Into Montgomery form (`a` must be below n).
    pub fn to_mont(&self, a: &[u32]) -> Vec<u32> {
        self.mul(a, &self.r2)
    }

    pub fn from_mont(&self, a: &[u32]) -> Vec<u32> {
        let mut one = vec![0u32; self.n.len()];
        one[0] = 1;
        self.mul(a, &one)
    }

    /// 1 in Montgomery form.
    pub fn one(&self) -> Vec<u32> {
        self.one.clone()
    }

    pub fn add(&self, a: &[u32], b: &[u32]) -> Vec<u32> {
        let mut r = a.to_vec();
        r.resize(self.n.len(), 0);
        let c = add_in(&mut r, b);
        if c != 0 || cmp(&r, &self.n) != Ordering::Less {
            sub_in(&mut r, &self.n);
        }
        r
    }

    pub fn sub(&self, a: &[u32], b: &[u32]) -> Vec<u32> {
        let mut r = a.to_vec();
        r.resize(self.n.len(), 0);
        if cmp(a, b) == Ordering::Less {
            add_in(&mut r, &self.n);
        }
        sub_in(&mut r, b);
        r
    }

    /// base^exp (base in Montgomery form; result in Montgomery form);
    /// `exp` is big-endian bytes.
    pub fn pow(&self, base: &[u32], exp: &[u8]) -> Vec<u32> {
        let mut r = self.one();
        for byte in exp {
            for bit in (0..8).rev() {
                r = self.mul(&r, &r);
                if (byte >> bit) & 1 == 1 {
                    r = self.mul(&r, base);
                }
            }
        }
        r
    }

    /// Inverse modulo a prime n (Fermat), in Montgomery form.
    pub fn inv_prime(&self, a: &[u32]) -> Vec<u32> {
        let mut e = self.n.clone();
        sub_in(&mut e, &[2]);
        let bytes = to_be(&e, 4 * e.len());
        self.pow(a, &bytes)
    }

    /// x mod n for x with at most as many limbs as n (one subtraction).
    pub fn reduce_once(&self, x: &[u32]) -> Vec<u32> {
        let mut r = x.to_vec();
        r.resize(self.n.len(), 0);
        while cmp(&r, &self.n) != Ordering::Less {
            sub_in(&mut r, &self.n);
        }
        r
    }
}

/// base^exp mod n (all big-endian bytes); n must be odd.
pub fn modpow(base: &[u8], exp: &[u8], n: &[u8]) -> Vec<u8> {
    let m = Mont::new(&from_be(n, 0));
    let b = m.reduce_once(&from_be(base, m.len()));
    let r = m.from_mont(&m.pow(&m.to_mont(&b), exp));
    to_be(&r, n.len())
}
