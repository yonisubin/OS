//! Host tests: published vectors (FIPS 180-4, RFC 7748, RFC 8032) and
//! known answers generated with Python's hashlib and `cryptography`
//! (see `vectors.rs`).

use crate::vectors::*;
use crate::*;
use alloc::vec::Vec;

fn hex(s: &str) -> Vec<u8> {
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

fn arr<const N: usize>(s: &str) -> [u8; N] {
    hex(s).try_into().unwrap()
}

/// The same deterministic filler as the vector generator.
fn data(n: usize, seed: usize) -> Vec<u8> {
    (0..n)
        .map(|i| ((i * 31 + seed * 7 + (i >> 3)) & 0xff) as u8)
        .collect()
}

#[test]
fn sha2_published() {
    assert_eq!(
        sha2::sha256(b"abc").to_vec(),
        hex("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
    );
    assert_eq!(
        sha2::sha512(b"abc").to_vec(),
        hex("ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f")
    );
    let mut h = sha2::Sha256::new();
    let chunk = [b'a'; 1000];
    for _ in 0..1000 {
        h.update(&chunk);
    }
    assert_eq!(
        h.finish().to_vec(),
        hex("cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0")
    );
}

#[test]
fn sha2_known_answers() {
    for &(n, h224, h256, h384, h512) in HASHES {
        let d = data(n, 1);
        assert_eq!(sha2::sha224(&d).to_vec(), hex(h224), "sha224 len {n}");
        assert_eq!(sha2::sha256(&d).to_vec(), hex(h256), "sha256 len {n}");
        assert_eq!(sha2::sha384(&d).to_vec(), hex(h384), "sha384 len {n}");
        assert_eq!(sha2::sha512(&d).to_vec(), hex(h512), "sha512 len {n}");
        // Streaming in uneven pieces gives the same digest.
        let mut s = sha2::Sha512::new();
        for piece in d.chunks(7) {
            s.update(piece);
        }
        assert_eq!(s.finish().to_vec(), hex(h512));
    }
}

#[test]
fn hmac_known_answers() {
    for &(kl, ml, a, b, c) in HMACS {
        let (k, m) = (data(kl, 2), data(ml, 3));
        assert_eq!(hmac::hmac_sha256(&k, &m).to_vec(), hex(a), "key {kl}");
        assert_eq!(hmac::hmac::<sha2::Sha384>(&k, &m), hex(b), "key {kl}");
        assert_eq!(hmac::hmac::<sha2::Sha512>(&k, &m), hex(c), "key {kl}");
    }
}

#[test]
fn hkdf_known_answers() {
    for &(sl, il, nl, ol, want) in HKDFS {
        let prk = hkdf::extract::<sha2::Sha256>(&data(sl, 4), &data(il, 6));
        assert_eq!(
            hkdf::expand::<sha2::Sha256>(&prk, &data(nl, 5), ol),
            hex(want)
        );
    }
}

#[test]
fn aead_known_answers() {
    let key: [u8; 32] = data(32, 7).try_into().unwrap();
    let nonce: [u8; 12] = data(12, 8).try_into().unwrap();
    let ciphers = [
        aead::Aead::ChaCha20Poly1305(aead::ChaCha20Poly1305::new(&key)),
        aead::Aead::AesGcm(alloc::boxed::Box::new(gcm::AesGcm::new(&key[..16]))),
        aead::Aead::AesGcm(alloc::boxed::Box::new(gcm::AesGcm::new(&key))),
    ];
    for &(al, pl, c1, c2, c3) in AEADS {
        let (a, p) = (data(al, 9), data(pl, 10));
        for (cipher, want) in ciphers.iter().zip([c1, c2, c3]) {
            let sealed = cipher.seal(&nonce, &a, &p);
            assert_eq!(sealed, hex(want), "aad {al} plain {pl}");
            assert_eq!(cipher.open(&nonce, &a, &sealed).as_deref(), Some(&p[..]));
            // Any flipped bit is rejected: in the tag, the text or the aad.
            let mut bad = sealed.clone();
            let last = bad.len() - 1;
            bad[last] ^= 1;
            assert!(cipher.open(&nonce, &a, &bad).is_none());
            if pl > 0 {
                let mut bad = sealed.clone();
                bad[0] ^= 0x80;
                assert!(cipher.open(&nonce, &a, &bad).is_none());
            }
            let mut a2 = a.clone();
            a2.push(0);
            assert!(cipher.open(&nonce, &a2, &sealed).is_none());
        }
    }
}

#[test]
fn x25519_published() {
    let k = arr::<32>("a546e36bf0527c9d3b16154b82465edd62144c0ac1fc5a18506a2244ba449ac4");
    let u = arr::<32>("e6db6867583030db3594c1a424b15f7c726624ec26b3353b10a903a6d0ab1c4c");
    assert_eq!(
        x25519::x25519(&k, &u).to_vec(),
        hex("c3da55379de9c6908e94ea4df28d084f32eccf03491c71f754b4075577a28552")
    );
    // RFC 7748 5.2, iterated.
    let (mut k, mut u) = (x25519::BASE, x25519::BASE);
    for i in 1..=1000 {
        let r = x25519::x25519(&k, &u);
        u = k;
        k = r;
        if i == 1 {
            assert_eq!(
                k.to_vec(),
                hex("422c8e7a6227d7bca1350b3e2bb7279f7897b87bb6854b783c60e80311ae3079")
            );
        }
    }
    assert_eq!(
        k.to_vec(),
        hex("684cf59ba83309552800ef566f2f4d3c1c3887c49360e3875f2eb94d99532c51")
    );
}

#[test]
fn x25519_known_answers() {
    for &(a, b, pub_a, shared) in X25519S {
        let sa: [u8; 32] = data(32, a as usize).try_into().unwrap();
        let sb: [u8; 32] = data(32, b as usize).try_into().unwrap();
        assert_eq!(x25519::public_key(&sa).to_vec(), hex(pub_a));
        let pb = x25519::public_key(&sb);
        assert_eq!(x25519::shared(&sa, &pb).unwrap().to_vec(), hex(shared));
        assert_eq!(
            x25519::shared(&sb, &x25519::public_key(&sa)),
            x25519::shared(&sa, &pb)
        );
    }
    assert!(x25519::shared(&[1; 32], &[0; 32]).is_none());
}

#[test]
fn ed25519_published() {
    let seed = arr::<32>("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60");
    let pk = ed25519::public_key(&seed);
    assert_eq!(
        pk.to_vec(),
        hex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
    );
    let sig = ed25519::sign(&seed, b"");
    assert_eq!(
        sig.to_vec(),
        hex("e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b")
    );
    assert!(ed25519::verify(&pk, b"", &sig));
}

#[test]
fn ed25519_known_answers() {
    for &(sd, ml, pk, sig) in ED25519S {
        let seed: [u8; 32] = data(32, sd as usize).try_into().unwrap();
        let m = data(ml, 19);
        let p = ed25519::public_key(&seed);
        assert_eq!(p.to_vec(), hex(pk));
        let s = ed25519::sign(&seed, &m);
        assert_eq!(s.to_vec(), hex(sig));
        assert!(ed25519::verify(&p, &m, &s));
        let mut bad = s;
        bad[5] ^= 4;
        assert!(!ed25519::verify(&p, &m, &bad));
        let mut m2 = m.clone();
        m2.push(1);
        assert!(!ed25519::verify(&p, &m2, &s));
        // S >= l is rejected (malleability).
        let mut big = s;
        big[63] |= 0xf0;
        assert!(!ed25519::verify(&p, &m, &big));
    }
}

#[test]
fn bignum_modpow() {
    assert_eq!(bignum::modpow(&[4], &[13], &[1, 241]), [1, 189]); // 4^13 mod 497 = 445
    assert_eq!(bignum::modpow(&[2], &[10], &[3, 233]), [0, 23]); // 1024 mod 1001
}

#[test]
fn rsa_signatures() {
    let key = rsa::PublicKey::new(&hex(RSA_N), &[1, 0, 1]);
    let m = hex(MSG);
    use rsa::HashAlg::*;
    let cases: [(rsa::HashAlg, &str, bool); 4] = [
        (Sha256, RSA_PKCS1_SHA256, false),
        (Sha512, RSA_PKCS1_SHA512, false),
        (Sha256, RSA_PSS_SHA256, true),
        (Sha384, RSA_PSS_SHA384, true),
    ];
    for (alg, sig, pss) in cases {
        let sig = hex(sig);
        let check = |s: &[u8], m: &[u8]| {
            if pss {
                key.verify_pss(alg, m, s)
            } else {
                key.verify_pkcs1v15(alg, m, s)
            }
        };
        assert!(check(&sig, &m), "{alg:?} pss={pss}");
        let mut bad = sig.clone();
        bad[100] ^= 1;
        assert!(!check(&bad, &m));
        assert!(!check(&sig, b"another message"));
    }
    // The wrong hash fails.
    assert!(!key.verify_pkcs1v15(Sha384, &m, &hex(RSA_PKCS1_SHA256)));
}

#[test]
fn p256_signatures() {
    let pk = hex(P256_PUB);
    let m = hex(MSG);
    let (r, s) = (hex(P256_R), hex(P256_S));
    let h = sha2::sha256(&m);
    assert!(p256::verify(&pk, &h, &r, &s));
    assert!(!p256::verify(&pk, &sha2::sha256(b"x"), &r, &s));
    let mut bad = s.clone();
    bad[31] ^= 1;
    assert!(!p256::verify(&pk, &h, &r, &bad));
    let mut badk = pk.clone();
    badk[40] ^= 1;
    assert!(!p256::verify(&badk, &h, &r, &s));
    // SHA-384 hashes are truncated to 256 bits.
    let h384 = sha2::sha384(&m);
    assert!(p256::verify(&pk, &h384, &hex(P256_R384), &hex(P256_S384)));
}

#[test]
fn chacha20_rfc8439_block() {
    // RFC 8439 2.3.2.
    let key: [u8; 32] = core::array::from_fn(|i| i as u8);
    let nonce = arr::<12>("000000090000004a00000000");
    let b = chacha20::block(&key, 1, &nonce);
    assert_eq!(b[..16].to_vec(), hex("10f1e7e4d13b5915500fdd1fa32071c4"));
}

#[test]
fn poly1305_rfc8439() {
    // RFC 8439 2.5.2.
    let key = arr::<32>("85d6be7857556d337f4452fe42d506a80103808afb0db2fd4abff6af4149f51b");
    assert_eq!(
        poly1305::mac(&key, b"Cryptographic Forum Research Group").to_vec(),
        hex("a8061dc1305136c6c22b8baf0c0127a9")
    );
}

#[test]
fn p384_signatures() {
    let pk = hex(P384_PUB);
    let m = hex(MSG);
    let h = sha2::sha384(&m);
    let (r, s) = (hex(P384_R), hex(P384_S));
    assert!(ecdsa::verify_p384(&pk, &h, &r, &s));
    assert!(!ecdsa::verify_p384(&pk, &sha2::sha384(b"x"), &r, &s));
    let mut bad = r.clone();
    bad[0] ^= 1;
    assert!(!ecdsa::verify_p384(&pk, &h, &bad, &s));
    // A SHA-256 hash is shorter than the order: used whole.
    assert!(ecdsa::verify_p384(
        &pk,
        &sha2::sha256(&m),
        &hex(P384_R_SHA256),
        &hex(P384_S_SHA256)
    ));
    // A P-384 key is not a P-256 key.
    assert!(!ecdsa::verify(&pk, &h, &r, &s));
}
