//! sleep: pause for a number of seconds (fractions allowed).
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let Some(arg) = env::args().get(1) else {
        eprintln!("usage: sleep seconds");
        return 1;
    };
    let (whole, frac) = arg.split_once('.').unwrap_or((arg.as_str(), ""));
    let secs: u64 = whole.parse().unwrap_or(0);
    let mut frac_ms: u64 = 0;
    for (i, c) in frac.chars().take(3).enumerate() {
        frac_ms += c.to_digit(10).unwrap_or(0) as u64 * [100, 10, 1][i];
    }
    match ulib::time::sleep_ms(secs * 1000 + frac_ms) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}
