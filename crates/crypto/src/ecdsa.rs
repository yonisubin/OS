//! ECDSA signature verification on NIST P-256 and P-384 (FIPS 186-4),
//! with Jacobian coordinates over Montgomery arithmetic.

use crate::bignum::{cmp, from_be, is_zero, Mont};
use alloc::vec::Vec;
use core::cmp::Ordering;

fn hexn(s: &str) -> Vec<u32> {
    let b: Vec<u8> = (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
        .collect();
    from_be(&b, b.len() / 4)
}

/// A short-Weierstrass curve y^2 = x^3 - 3x + b over a prime field.
struct Curve {
    /// Field element size in bytes (32 or 48).
    size: usize,
    p: Mont,
    n: Mont,
    b: Vec<u32>,
    g: (Vec<u32>, Vec<u32>),
}

/// Curve constants (hex): p, n, b, Gx, Gy.
type Params = [&'static str; 5];

const P256: Params = [
    "ffffffff00000001000000000000000000000000ffffffffffffffffffffffff",
    "ffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551",
    "5ac635d8aa3a93e7b3ebbd55769886bc651d06b0cc53b0f63bce3c3e27d2604b",
    "6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296",
    "4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5",
];

const P384: Params = [
    "fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffeffffffff0000000000000000ffffffff",
    "ffffffffffffffffffffffffffffffffffffffffffffffffc7634d81f4372ddf581a0db248b0a77aecec196accc52973",
    "b3312fa7e23ee7e4988e056be3f82d19181d9c6efe8141120314088f5013875ac656398d8a2ed19d2a85c8edd3ec2aef",
    "aa87ca22be8b05378eb1c71ef320ad746e1d3b628ba79b9859f741e082542a385502f25dbf55296c3a545e3872760ab7",
    "3617de4a96262c6f5d9e98bf9292dc29f8f41dbd289a147ce9da3113b5f0b8c00a60b1ce1d7e819d7a431d7c90ea0e5f",
];

fn curve(c: &Params) -> Curve {
    let p = Mont::new(&hexn(c[0]));
    let n = Mont::new(&hexn(c[1]));
    let b = p.to_mont(&hexn(c[2]));
    let gx = p.to_mont(&hexn(c[3]));
    let gy = p.to_mont(&hexn(c[4]));
    Curve {
        size: c[0].len() / 2,
        p,
        n,
        b,
        g: (gx, gy),
    }
}

/// A Jacobian point (X, Y, Z) in Montgomery form; Z = 0 is infinity.
#[derive(Clone)]
struct Pt {
    x: Vec<u32>,
    y: Vec<u32>,
    z: Vec<u32>,
}

impl Curve {
    fn inf(&self) -> Pt {
        Pt {
            x: self.p.one(),
            y: self.p.one(),
            z: alloc::vec![0; self.size / 4],
        }
    }

    fn affine(&self, x: &[u32], y: &[u32]) -> Pt {
        Pt {
            x: x.to_vec(),
            y: y.to_vec(),
            z: self.p.one(),
        }
    }

    fn double(&self, a: &Pt) -> Pt {
        let f = &self.p;
        if is_zero(&a.z) || is_zero(&a.y) {
            return self.inf();
        }
        let delta = f.mul(&a.z, &a.z);
        let gamma = f.mul(&a.y, &a.y);
        let beta = f.mul(&a.x, &gamma);
        let t = f.mul(&f.sub(&a.x, &delta), &f.add(&a.x, &delta));
        let alpha = f.add(&f.add(&t, &t), &t);
        let beta4 = f.add(&f.add(&beta, &beta), &f.add(&beta, &beta));
        let x3 = f.sub(&f.mul(&alpha, &alpha), &f.add(&beta4, &beta4));
        let yz = f.add(&a.y, &a.z);
        let z3 = f.sub(&f.sub(&f.mul(&yz, &yz), &gamma), &delta);
        let g2 = f.mul(&gamma, &gamma);
        let g8 = {
            let g4 = f.add(&f.add(&g2, &g2), &f.add(&g2, &g2));
            f.add(&g4, &g4)
        };
        let y3 = f.sub(&f.mul(&alpha, &f.sub(&beta4, &x3)), &g8);
        Pt {
            x: x3,
            y: y3,
            z: z3,
        }
    }

    fn add(&self, a: &Pt, b: &Pt) -> Pt {
        let f = &self.p;
        if is_zero(&a.z) {
            return b.clone();
        }
        if is_zero(&b.z) {
            return a.clone();
        }
        let z1z1 = f.mul(&a.z, &a.z);
        let z2z2 = f.mul(&b.z, &b.z);
        let u1 = f.mul(&a.x, &z2z2);
        let u2 = f.mul(&b.x, &z1z1);
        let s1 = f.mul(&f.mul(&a.y, &b.z), &z2z2);
        let s2 = f.mul(&f.mul(&b.y, &a.z), &z1z1);
        let h = f.sub(&u2, &u1);
        let rr = f.sub(&s2, &s1);
        if is_zero(&h) {
            return if is_zero(&rr) {
                self.double(a)
            } else {
                self.inf()
            };
        }
        let h2 = f.add(&h, &h);
        let i = f.mul(&h2, &h2);
        let j = f.mul(&h, &i);
        let r = f.add(&rr, &rr);
        let v = f.mul(&u1, &i);
        let x3 = f.sub(&f.sub(&f.mul(&r, &r), &j), &f.add(&v, &v));
        let s1j = f.mul(&s1, &j);
        let y3 = f.sub(&f.mul(&r, &f.sub(&v, &x3)), &f.add(&s1j, &s1j));
        let zz = f.add(&a.z, &b.z);
        let z3 = f.mul(&f.sub(&f.sub(&f.mul(&zz, &zz), &z1z1), &z2z2), &h);
        Pt {
            x: x3,
            y: y3,
            z: z3,
        }
    }

    /// Whether (x, y) (Montgomery form) satisfies y^2 = x^3 - 3x + b.
    fn on_curve(&self, x: &[u32], y: &[u32]) -> bool {
        let f = &self.p;
        let x3 = f.mul(&f.mul(x, x), x);
        let three_x = f.add(&f.add(x, x), x);
        let rhs = f.add(&f.sub(&x3, &three_x), &self.b);
        cmp(&f.mul(y, y), &rhs) == Ordering::Equal
    }
}

fn bit(a: &[u32], i: usize) -> bool {
    (a[i / 32] >> (i % 32)) & 1 == 1
}

/// Verifies a P-256 ECDSA signature (r, s big-endian) over a message
/// hash, for the uncompressed public key `04 || X || Y`.
pub fn verify(public_key: &[u8], hash: &[u8], r: &[u8], s: &[u8]) -> bool {
    verify_curve(&P256, public_key, hash, r, s)
}

/// Verifies a P-384 ECDSA signature (see `verify`).
pub fn verify_p384(public_key: &[u8], hash: &[u8], r: &[u8], s: &[u8]) -> bool {
    verify_curve(&P384, public_key, hash, r, s)
}

fn verify_curve(params: &Params, public_key: &[u8], hash: &[u8], r: &[u8], s: &[u8]) -> bool {
    let c = curve(params);
    let (sz, limbs) = (c.size, c.size / 4);
    if public_key.len() != 1 + 2 * sz || public_key[0] != 4 || r.len() > sz || s.len() > sz {
        return false;
    }
    let (r, s) = (from_be(r, limbs), from_be(s, limbs));
    let in_range = |v: &[u32]| !is_zero(v) && cmp(v, &c.n.n) == Ordering::Less;
    if !in_range(&r) || !in_range(&s) {
        return false;
    }
    let qx_raw = from_be(&public_key[1..1 + sz], limbs);
    let qy_raw = from_be(&public_key[1 + sz..], limbs);
    if cmp(&qx_raw, &c.p.n) != Ordering::Less || cmp(&qy_raw, &c.p.n) != Ordering::Less {
        return false;
    }
    let (qx, qy) = (c.p.to_mont(&qx_raw), c.p.to_mont(&qy_raw));
    if !c.on_curve(&qx, &qy) {
        return false;
    }
    // e: the leftmost bits of the hash (as many as the order has), mod n.
    let mut hb = alloc::vec![0u8; sz];
    let hl = hash.len().min(sz);
    hb[sz - hl..].copy_from_slice(&hash[..hl]);
    let e = c.n.reduce_once(&from_be(&hb, limbs));
    let n = &c.n;
    let w = n.inv_prime(&n.to_mont(&s));
    let u1 = n.from_mont(&n.mul(&n.to_mont(&e), &w));
    let u2 = n.from_mont(&n.mul(&n.to_mont(&r), &w));
    // u1*G + u2*Q by Shamir's trick.
    let g = c.affine(&c.g.0, &c.g.1);
    let q = c.affine(&qx, &qy);
    let gq = c.add(&g, &q);
    let mut acc = c.inf();
    for i in (0..8 * sz).rev() {
        acc = c.double(&acc);
        match (bit(&u1, i), bit(&u2, i)) {
            (true, true) => acc = c.add(&acc, &gq),
            (true, false) => acc = c.add(&acc, &g),
            (false, true) => acc = c.add(&acc, &q),
            _ => {}
        }
    }
    if is_zero(&acc.z) {
        return false;
    }
    // x = X / Z^2, compared with r mod n.
    let f = &c.p;
    let zinv = f.inv_prime(&acc.z);
    let x = f.from_mont(&f.mul(&acc.x, &f.mul(&zinv, &zinv)));
    let xn = n.reduce_once(&x);
    cmp(&xn, &r) == Ordering::Equal
}
