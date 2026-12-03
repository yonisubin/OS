//! Ed25519 signatures (RFC 8032), following TweetNaCl's arithmetic.

use crate::field25519::*;
use crate::sha2::Sha512;

type P = [Gf; 4];

fn padd(p: &mut P, q: &P) {
    let a = mul(&sub(&p[1], &p[0]), &sub(&q[1], &q[0]));
    let b = mul(&add(&p[0], &p[1]), &add(&q[0], &q[1]));
    let c = mul(&mul(&p[3], &q[3]), &D2);
    let d0 = mul(&p[2], &q[2]);
    let d = add(&d0, &d0);
    let e = sub(&b, &a);
    let f = sub(&d, &c);
    let g = add(&d, &c);
    let h = add(&b, &a);
    p[0] = mul(&e, &f);
    p[1] = mul(&h, &g);
    p[2] = mul(&g, &f);
    p[3] = mul(&e, &h);
}

fn cswap(p: &mut P, q: &mut P, b: i64) {
    for i in 0..4 {
        sel(&mut p[i], &mut q[i], b);
    }
}

fn pack_point(p: &P) -> [u8; 32] {
    let zi = inv(&p[2]);
    let tx = mul(&p[0], &zi);
    let ty = mul(&p[1], &zi);
    let mut r = pack(&ty);
    r[31] ^= parity(&tx) << 7;
    r
}

fn scalarmult(q: &P, s: &[u8; 32]) -> P {
    let mut p: P = [ZERO, ONE, ONE, ZERO];
    let mut q = *q;
    for i in (0..256).rev() {
        let b = ((s[i / 8] >> (i & 7)) & 1) as i64;
        cswap(&mut p, &mut q, b);
        padd(&mut q, &p);
        let pp = p;
        padd(&mut p, &pp);
        cswap(&mut p, &mut q, b);
    }
    p
}

fn scalarbase(s: &[u8; 32]) -> P {
    let q: P = [X, Y, ONE, mul(&X, &Y)];
    scalarmult(&q, s)
}

const L: [i64; 32] = [
    0xed, 0xd3, 0xf5, 0x5c, 0x1a, 0x63, 0x12, 0x58, 0xd6, 0x9c, 0xf7, 0xa2, 0xde, 0xf9, 0xde, 0x14,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x10,
];

/// Reduces a 64-limb little-endian number modulo l.
fn mod_l(x: &mut [i64; 64]) -> [u8; 32] {
    for i in (32..64).rev() {
        let mut carry = 0i64;
        let mut j = i - 32;
        while j < i - 12 {
            x[j] += carry - 16 * x[i] * L[j - (i - 32)];
            carry = (x[j] + 128) >> 8;
            x[j] -= carry << 8;
            j += 1;
        }
        x[j] += carry;
        x[i] = 0;
    }
    let mut carry = 0i64;
    for j in 0..32 {
        x[j] += carry - (x[31] >> 4) * L[j];
        carry = x[j] >> 8;
        x[j] &= 255;
    }
    for j in 0..32 {
        x[j] -= carry * L[j];
    }
    let mut r = [0u8; 32];
    for i in 0..32 {
        x[i + 1] += x[i] >> 8;
        r[i] = (x[i] & 255) as u8;
    }
    r
}

fn reduce(h: &[u8; 64]) -> [u8; 32] {
    let mut x = [0i64; 64];
    for i in 0..64 {
        x[i] = h[i] as i64;
    }
    mod_l(&mut x)
}

fn expand(seed: &[u8; 32]) -> ([u8; 32], [u8; 32]) {
    let d = crate::sha2::sha512(seed);
    let mut a = [0u8; 32];
    a.copy_from_slice(&d[..32]);
    a[0] &= 248;
    a[31] &= 127;
    a[31] |= 64;
    let mut prefix = [0u8; 32];
    prefix.copy_from_slice(&d[32..]);
    (a, prefix)
}

/// The public key of a 32-byte secret seed.
pub fn public_key(seed: &[u8; 32]) -> [u8; 32] {
    let (a, _) = expand(seed);
    pack_point(&scalarbase(&a))
}

/// Signs `msg` with a secret seed; returns R || S.
pub fn sign(seed: &[u8; 32], msg: &[u8]) -> [u8; 64] {
    let (a, prefix) = expand(seed);
    let pk = pack_point(&scalarbase(&a));
    let mut h = Sha512::new();
    h.update(&prefix);
    h.update(msg);
    let r = reduce(&h.finish());
    let big_r = pack_point(&scalarbase(&r));
    let mut h = Sha512::new();
    h.update(&big_r);
    h.update(&pk);
    h.update(msg);
    let k = reduce(&h.finish());
    // S = r + k * a mod l
    let mut x = [0i64; 64];
    for i in 0..32 {
        x[i] = r[i] as i64;
    }
    for i in 0..32 {
        for j in 0..32 {
            x[i + j] += k[i] as i64 * a[j] as i64;
        }
    }
    let s = mod_l(&mut x);
    let mut sig = [0u8; 64];
    sig[..32].copy_from_slice(&big_r);
    sig[32..].copy_from_slice(&s);
    sig
}

/// Decodes a point, negated (as TweetNaCl's `unpackneg`).
fn unpack_neg(p: &[u8; 32]) -> Option<P> {
    let y = unpack(p);
    let mut r: P = [ZERO, y, ONE, ZERO];
    let num0 = sq(&y);
    let den0 = mul(&num0, &D);
    let num = sub(&num0, &ONE);
    let den = add(&den0, &ONE);
    let den2 = sq(&den);
    let den4 = sq(&den2);
    let den6 = mul(&den4, &den2);
    let mut t = mul(&den6, &num);
    t = mul(&t, &den);
    t = pow2523(&t);
    t = mul(&t, &num);
    t = mul(&t, &den);
    t = mul(&t, &den);
    let mut x = mul(&t, &den);
    let chk = mul(&sq(&x), &den);
    if !eq(&chk, &num) {
        x = mul(&x, &I);
    }
    let chk = mul(&sq(&x), &den);
    if !eq(&chk, &num) {
        return None;
    }
    if parity(&x) == (p[31] >> 7) {
        x = sub(&ZERO, &x);
    }
    r[0] = x;
    r[3] = mul(&r[0], &r[1]);
    Some(r)
}

/// Whether the 32-byte value is below the group order l (canonical S).
fn below_l(s: &[u8]) -> bool {
    for i in (0..32).rev() {
        let (a, b) = (s[i] as i64, L[i]);
        if a != b {
            return a < b;
        }
    }
    false
}

/// Verifies an R || S signature of `msg` by `public_key`.
pub fn verify(public_key: &[u8; 32], msg: &[u8], sig: &[u8; 64]) -> bool {
    if !below_l(&sig[32..]) {
        return false;
    }
    let Some(neg_a) = unpack_neg(public_key) else {
        return false;
    };
    let mut h = Sha512::new();
    h.update(&sig[..32]);
    h.update(public_key);
    h.update(msg);
    let k = reduce(&h.finish());
    let mut p = scalarmult(&neg_a, &k);
    let mut s = [0u8; 32];
    s.copy_from_slice(&sig[32..]);
    let q = scalarbase(&s);
    padd(&mut p, &q);
    let r = pack_point(&p);
    crate::ct::eq(&r, &sig[..32])
}
