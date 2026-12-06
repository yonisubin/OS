use crate::cipher::{Cipher, CHACHA};
use crate::conn::{Event, Request};
use crate::keys::{self, Ed25519Key, HostCheck, PublicKey};
use crate::wire::{base64_decode, base64_encode, Reader, Writer};
use crate::{Auth, Client, Error, Server};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

fn hex(s: &str) -> Vec<u8> {
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

#[test]
fn wire_types() {
    let mut w = Writer::new();
    w.u32(7).str("abc").name_list(&["a", "b"]).bool(true);
    w.mpint(&[0x80]).mpint(&[0, 0, 0x12]).mpint(&[]);
    assert_eq!(
        w.0,
        hex("000000070000000361626300000003612c6201000000020080000000011200000000")
    );
    let mut r = Reader::new(&w.0);
    assert_eq!(r.u32(), Ok(7));
    assert_eq!(r.str(), Ok("abc"));
    assert_eq!(r.name_list(), Ok(vec!["a", "b"]));
    assert_eq!(r.bool(), Ok(true));
    assert_eq!(r.mpint(), Ok(&[0x80][..]));
    assert_eq!(r.mpint(), Ok(&[0x12][..]));
    assert_eq!(r.mpint(), Ok(&[][..]));
    assert!(r.is_empty());
    assert_eq!(r.u8(), Err(Error::Decode));
    assert_eq!(base64_encode(b"hello", true), "aGVsbG8=");
    assert_eq!(base64_encode(b"hello", false), "aGVsbG8");
    assert_eq!(base64_decode(b"aGVs\nbG8="), Some(b"hello".to_vec()));
}

#[test]
fn chacha_poly_matches_reference() {
    // From Python `cryptography` (ChaCha20 with a 64-bit counter and
    // 64-bit IV, plus Poly1305), following PROTOCOL.chacha20poly1305.
    let key: Vec<u8> = (0..64).collect();
    let packet = hex("0000001c0a050000000c7373682d757365726175746800010203040506070809");
    let sealed = hex("a39afcb6224315434e8f592d0440ce83b2fdb25940da30377ce03986466d13d661c376fe98ddf9ee1dee5e2b1541d4c8");
    let mut c = Cipher::new(CHACHA, &key, &[]);
    assert_eq!(c.seal(7, &packet), sealed);
    let mut d = Cipher::new(CHACHA, &key, &[]);
    assert_eq!(d.length(7, &sealed), 0x1c);
    assert_eq!(d.open(7, &sealed).unwrap(), packet[4..].to_vec());
    let mut bad = sealed.clone();
    bad[10] ^= 1;
    assert!(d.open(7, &bad).is_none());
    assert!(d.open(8, &sealed).is_none());
}

#[test]
fn gcm_counter_advances() {
    let key = [9u8; 32];
    let iv = [1u8; 12];
    let mut a = Cipher::new(crate::cipher::AES256_GCM, &key, &iv);
    let mut b = Cipher::new(crate::cipher::AES256_GCM, &key, &iv);
    let p = hex("0000001c0a050000000c7373682d757365726175746800010203040506070809");
    let s1 = a.seal(0, &p);
    let s2 = a.seal(1, &p);
    assert_ne!(s1, s2);
    assert_eq!(b.open(0, &s1).unwrap(), p[4..].to_vec());
    assert_eq!(b.open(1, &s2).unwrap(), p[4..].to_vec());
}

#[test]
fn openssh_key_files() {
    let pem = include_str!("../tests/fixtures/id_ed25519");
    let public = include_str!("../tests/fixtures/id_ed25519.pub");
    let fp = include_str!("../tests/fixtures/id_ed25519.fp").trim();
    let k = Ed25519Key::from_pem(pem).unwrap();
    assert_eq!(k.comment, "fixture@test");
    assert_eq!(k.public_line(), public.trim());
    let (pk, comment) = keys::parse_public_line(public).unwrap();
    assert_eq!(comment, "fixture@test");
    assert_eq!(pk.fingerprint(), fp);
    // Our own writer round-trips.
    let again = Ed25519Key::from_pem(&k.to_pem(0x1234_5678)).unwrap();
    assert_eq!(again.seed, k.seed);
    assert_eq!(again.comment, k.comment);
    // Signatures verify through the public key type.
    let sig = k.sign(b"data");
    assert!(pk.verify(b"data", &sig));
    assert!(!pk.verify(b"datA", &sig));
    // authorized_keys options and known_hosts.
    let line = alloc::format!("from=\"10.0.2.2\",no-pty {}", public.trim());
    assert_eq!(keys::parse_public_line(&line).unwrap().0, pk);
    let kh = alloc::format!(
        "other {}\n[localhost]:2222 {}\n",
        pk.to_line(),
        pk.to_line()
    );
    assert_eq!(
        keys::check_known_host(&kh, "[localhost]:2222", &pk),
        HostCheck::Known
    );
    let other = Ed25519Key::from_seed([3; 32], "").public_key();
    assert_eq!(
        keys::check_known_host(&kh, "[localhost]:2222", &other),
        HostCheck::Changed
    );
    assert_eq!(
        keys::check_known_host(&kh, "localhost", &pk),
        HostCheck::Unknown
    );
    assert_eq!(keys::known_host_name("h", 22), "h");
}

struct TestAuth {
    key: PublicKey,
}

impl Auth for TestAuth {
    fn password(&mut self, user: &str, password: &str) -> bool {
        user == "user" && password == "secret"
    }
    fn key_allowed(&mut self, user: &str, key: &PublicKey) -> bool {
        user == "user" && *key == self.key
    }
}

/// Moves bytes both ways until nothing is left to send.
fn pump(c: &mut Client, s: &mut Server, auth: &mut TestAuth) -> Result<(), Error> {
    loop {
        let a = c.take_output();
        let b = s.take_output();
        if a.is_empty() && b.is_empty() {
            return Ok(());
        }
        // Feed in odd-sized pieces to exercise partial packets.
        for piece in a.chunks(37) {
            s.feed(piece, auth)?;
        }
        for piece in b.chunks(53) {
            c.feed(piece)?;
        }
    }
}

fn events_c(c: &mut Client) -> Vec<Event> {
    core::iter::from_fn(|| c.next_event()).collect()
}

fn events_s(s: &mut Server) -> Vec<Event> {
    core::iter::from_fn(|| s.next_event()).collect()
}

fn setup() -> (Client, Server, TestAuth, Ed25519Key, Ed25519Key) {
    let host = Ed25519Key::from_seed([1; 32], "host");
    let user = Ed25519Key::from_seed([2; 32], "user");
    let c = Client::new("user", [5; 32]);
    let s = Server::new(host.clone(), [6; 32]);
    let auth = TestAuth {
        key: user.public_key(),
    };
    (c, s, auth, host, user)
}

#[test]
fn session_with_key() {
    let (mut c, mut s, mut auth, host, user) = setup();
    pump(&mut c, &mut s, &mut auth).unwrap();
    assert_eq!(c.host_key(), Some(host.public_key()));
    assert_eq!(events_c(&mut c), vec![Event::AuthReady]);
    c.auth_publickey(&user);
    pump(&mut c, &mut s, &mut auth).unwrap();
    assert_eq!(events_c(&mut c), vec![Event::AuthOk]);
    assert_eq!(events_s(&mut s), vec![Event::LoggedIn("user".into())]);
    let ch = c.open_session();
    c.request(ch, &Request::Exec("uname".into()), true);
    pump(&mut c, &mut s, &mut auth).unwrap();
    let ev = events_s(&mut s);
    let Event::SessionOpened(sch) = ev[0] else {
        panic!("{ev:?}")
    };
    assert_eq!(ev[1], Event::Request(sch, Request::Exec("uname".into())));
    // A big reply exercises windows and packet splitting.
    let big: Vec<u8> = (0..5_000_000u32).map(|i| i as u8).collect();
    s.data(sch, &big);
    s.ext_data(sch, b"warning\n");
    let mut got = Vec::new();
    let mut err = Vec::new();
    let mut status = None;
    let mut closed = false;
    let mut sent_end = false;
    for _ in 0..1000 {
        pump(&mut c, &mut s, &mut auth).unwrap();
        for e in events_c(&mut c) {
            match e {
                Event::Data(_, d) => got.extend(d),
                Event::ExtData(_, d) => err.extend(d),
                Event::ExitStatus(_, code) => status = Some(code),
                Event::Eof(id) => c.close(id),
                Event::Closed(_) => closed = true,
                _ => {}
            }
        }
        if s.pending(sch) == 0 && !sent_end {
            s.exit_status(sch, 3);
            s.eof(sch);
            s.close(sch);
            sent_end = true;
        }
        if closed {
            break;
        }
    }
    assert_eq!(got.len(), big.len());
    assert!(got == big);
    assert_eq!(err, b"warning\n");
    assert_eq!(status, Some(3));
    assert!(closed);
}

#[test]
fn passwords_and_failures() {
    let (mut c, mut s, mut auth, _, _) = setup();
    pump(&mut c, &mut s, &mut auth).unwrap();
    events_c(&mut c);
    c.auth_none();
    pump(&mut c, &mut s, &mut auth).unwrap();
    assert_eq!(
        events_c(&mut c),
        vec![Event::AuthFailed(vec![
            "publickey".into(),
            "password".into()
        ])]
    );
    // A key that is not allowed.
    c.auth_publickey(&Ed25519Key::from_seed([9; 32], ""));
    c.auth_password("wrong");
    pump(&mut c, &mut s, &mut auth).unwrap();
    assert_eq!(events_c(&mut c).len(), 2);
    c.auth_password("secret");
    pump(&mut c, &mut s, &mut auth).unwrap();
    assert_eq!(events_c(&mut c), vec![Event::AuthOk]);
    // Too many failures disconnect.
    let (mut c, mut s, mut auth, _, _) = setup();
    pump(&mut c, &mut s, &mut auth).unwrap();
    for _ in 0..6 {
        c.auth_password("nope");
    }
    let r = pump(&mut c, &mut s, &mut auth);
    assert_eq!(r, Err(Error::Auth));
}

#[test]
fn rekey_keeps_session() {
    let (mut c, mut s, mut auth, _, user) = setup();
    pump(&mut c, &mut s, &mut auth).unwrap();
    c.auth_publickey(&user);
    pump(&mut c, &mut s, &mut auth).unwrap();
    let ch = c.open_session();
    c.request(
        ch,
        &Request::Pty {
            term: "xterm".into(),
            cols: 80,
            rows: 24,
            modes: vec![0],
        },
        true,
    );
    c.request(ch, &Request::Shell, true);
    pump(&mut c, &mut s, &mut auth).unwrap();
    events_c(&mut c);
    let ev = events_s(&mut s);
    let Event::SessionOpened(sch) = ev[1] else {
        panic!("{ev:?}")
    };
    assert!(matches!(
        ev[2],
        Event::Request(_, Request::Pty { cols: 80, .. })
    ));
    // Client-initiated re-key, with data sent while it runs.
    c.t.rekey();
    c.data(ch, b"echo hi\n");
    s.t.rekey();
    s.data(sch, b"$ ");
    pump(&mut c, &mut s, &mut auth).unwrap();
    assert_eq!(c.t.kex_count, 2);
    assert_eq!(s.t.kex_count, 2);
    assert!(events_s(&mut s).contains(&Event::Data(sch, b"echo hi\n".to_vec())));
    let evc = events_c(&mut c);
    assert!(evc.contains(&Event::Data(ch, b"$ ".to_vec())), "{evc:?}");
}

#[test]
fn tampering_is_detected() {
    let (mut c, mut s, mut auth, _, _) = setup();
    pump(&mut c, &mut s, &mut auth).unwrap();
    c.auth_password("secret");
    let mut out = c.take_output();
    let n = out.len();
    out[n - 20] ^= 0x40;
    let r = s.feed(&out, &mut auth);
    assert!(matches!(r, Err(Error::Protocol(_))), "{r:?}");
    let _ = String::new();
}
