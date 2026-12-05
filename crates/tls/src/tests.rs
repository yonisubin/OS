//! Unit tests; handshakes with OpenSSL are in tests/openssl.rs.

use crate::der;
use crate::keys::{Schedule, Suite, OFFERED};
use crate::record::{self, Keys};
use alloc::vec::Vec;

#[test]
fn record_round_trip() {
    for suite in OFFERED {
        let secret = alloc::vec![7u8; suite.hash_len()];
        let (mut tx, mut rx) = (Keys::new(suite, secret.clone()), Keys::new(suite, secret));
        for msg in [&b""[..], b"x", &[0u8; 100], &[9u8; record::MAX_FRAGMENT]] {
            let mut buf = tx.seal(record::APPLICATION_DATA, msg);
            let (hdr, body) = record::take(&mut buf).unwrap();
            assert!(buf.is_empty());
            let (t, pt) = rx.open(&hdr, &body).unwrap();
            assert_eq!(t, record::APPLICATION_DATA);
            // Trailing zeros of the content survive only before the type byte.
            assert_eq!(pt.len(), msg.len());
        }
        // A replayed record (wrong sequence number) does not open.
        let mut a = tx.seal(record::APPLICATION_DATA, b"one");
        let (hdr, body) = record::take(&mut a).unwrap();
        assert!(rx.open(&hdr, &body).is_some());
        assert!(rx.open(&hdr, &body).is_none());
        // Updated keys differ from the old ones.
        let mut up = tx.update();
        let mut b = up.seal(record::APPLICATION_DATA, b"two");
        let (hdr, body) = record::take(&mut b).unwrap();
        assert!(rx.update().open(&hdr, &body).is_some());
    }
}

#[test]
fn padding_is_stripped() {
    let suite = Suite::Aes128GcmSha256;
    let secret = alloc::vec![1u8; 32];
    let mut rx = Keys::new(suite, secret.clone());
    // Build a padded record by hand: content, type, zeros.
    let keys_key = suite.expand_label(&secret, "key", &[], 16);
    let iv = suite.expand_label(&secret, "iv", &[], 12);
    let inner: Vec<u8> = [&b"hi"[..], &[record::HANDSHAKE], &[0u8; 20]].concat();
    let len = inner.len() + 16;
    let hdr = [23, 3, 3, (len >> 8) as u8, len as u8];
    let body = suite
        .aead(&keys_key)
        .seal(&iv.try_into().unwrap(), &hdr, &inner);
    assert_eq!(
        rx.open(&hdr, &body),
        Some((record::HANDSHAKE, b"hi".to_vec()))
    );
}

#[test]
fn partial_records_wait() {
    let mut buf = alloc::vec![22, 3, 3, 0, 5, 1, 2];
    assert!(record::take(&mut buf).is_none());
    buf.extend_from_slice(&[3, 4, 5, 22]);
    let (hdr, body) = record::take(&mut buf).unwrap();
    assert_eq!((hdr[0], body), (22, alloc::vec![1, 2, 3, 4, 5]));
    assert_eq!(buf, [22]);
}

#[test]
fn key_schedule_lengths() {
    for suite in OFFERED {
        let s = Schedule::new(suite, &[3u8; 32]);
        assert_eq!(s.handshake.len(), suite.hash_len());
        assert_eq!(s.master.len(), suite.hash_len());
        assert_ne!(s.handshake, s.master);
        assert_eq!(
            s.finished(&s.master, &suite.hash(b"t")).len(),
            suite.hash_len()
        );
    }
}

#[test]
fn der_times() {
    assert_eq!(der::time(der::UTC_TIME, b"700101000000Z"), Ok(0));
    assert_eq!(der::time(der::UTC_TIME, b"491231235959Z"), Ok(2524607999));
    assert_eq!(
        der::time(der::GENERALIZED_TIME, b"20380119031408Z"),
        Ok(1 << 31)
    );
    assert!(der::time(der::UTC_TIME, b"701301000000Z").is_err());
    assert!(der::time(der::UTC_TIME, b"7001010000Z").is_err());
}

#[test]
fn pem_and_base64() {
    assert_eq!(
        crate::pem::base64_decode(b"aGVs\nbG8="),
        Some(b"hello".to_vec())
    );
    assert_eq!(crate::pem::base64_decode(b"aGk="), Some(b"hi".to_vec()));
    assert_eq!(crate::pem::base64_decode(b"a$=="), None);
    let pem = b"junk\n-----BEGIN CERTIFICATE-----\nAQID\n-----END CERTIFICATE-----\n\
-----BEGIN X-----\nBAU=\n-----END X-----\n-----BEGIN CERTIFICATE-----\nBAUG\n-----END CERTIFICATE-----";
    assert_eq!(
        crate::pem::decode_all(pem, "CERTIFICATE"),
        alloc::vec![alloc::vec![1, 2, 3], alloc::vec![4, 5, 6]]
    );
}
