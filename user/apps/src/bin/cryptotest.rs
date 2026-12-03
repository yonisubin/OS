//! cryptotest: times the crypto crate's primitives on this machine.
//! `-v` prints each result; without it, one summary line.
#![no_std]
#![no_main]

use crypto::*;
use ulib::prelude::*;
use ulib::time::uptime_us;

fn time<F: FnMut()>(mut f: F, reps: u32) -> u64 {
    let t = uptime_us();
    for _ in 0..reps {
        f();
    }
    (uptime_us() - t) / reps as u64
}

#[no_mangle]
pub fn main() -> i32 {
    let verbose = env::args().iter().any(|a| a == "-v");
    let mut seed = [0u8; 32];
    ulib::rand::fill(&mut seed);
    let pk = ed25519::public_key(&seed);
    let sig = ed25519::sign(&seed, b"message");
    let mut big = vec![0u8; 1 << 20];
    let rows: [(&str, u64); 5] = [
        (
            "x25519",
            time(
                || {
                    core::hint::black_box(x25519::public_key(&seed));
                },
                3,
            ),
        ),
        (
            "ed25519-sign",
            time(
                || {
                    core::hint::black_box(ed25519::sign(&seed, b"message"));
                },
                3,
            ),
        ),
        (
            "ed25519-verify",
            time(|| assert!(ed25519::verify(&pk, b"message", &sig)), 3),
        ),
        (
            "chacha20-1MiB",
            time(|| chacha20::xor(&seed, 1, &[0; 12], &mut big), 1),
        ),
        (
            "sha256-1MiB",
            time(
                || {
                    core::hint::black_box(sha2::sha256(&big));
                },
                1,
            ),
        ),
    ];
    if verbose {
        for (name, us) in rows {
            println!("{name:<16} {:>8} us", us);
        }
    } else {
        let s: Vec<String> = rows
            .iter()
            .map(|(n, us)| format!("{n} {}ms", us / 1000))
            .collect();
        println!("{}", s.join(", "));
    }
    0
}
