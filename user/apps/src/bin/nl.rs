//! nl: number lines. -b a|t|n (all, non-empty, none), -w WIDTH, -s SEP,
//! -v START, -i INCR, -n ln|rn|rz.
#![no_std]
#![no_main]

use apps::{getopt, Out};
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let (opts, files) = match getopt(env::args(), "b:w:s:v:i:n:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("nl: {e}");
            return 1;
        }
    };
    let get = |c: char, d: &str| {
        opts.iter()
            .rev()
            .find(|(o, _)| *o == c)
            .map_or(String::from(d), |(_, v)| v.clone())
    };
    let style = get('b', "t");
    let width: usize = get('w', "6").parse().unwrap_or(6);
    let sep = get('s', "\t");
    let mut n: i64 = get('v', "1").parse().unwrap_or(1);
    let inc: i64 = get('i', "1").parse().unwrap_or(1);
    let fmt = get('n', "rn");
    let input = files.first().cloned().unwrap_or_else(|| String::from("-"));
    let data = match apps::read_input(&input) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("nl: {input}: {e}");
            return 1;
        }
    };
    let mut out = Out::new();
    for l in apps::lines(&data) {
        let l = String::from_utf8_lossy(l);
        let number = match style.as_str() {
            "a" => true,
            "n" => false,
            _ => !l.trim().is_empty(),
        };
        if number {
            let num = match fmt.as_str() {
                "ln" => format!("{n:<width$}"),
                "rz" => format!("{n:0width$}"),
                _ => format!("{n:>width$}"),
            };
            out.line(&format!("{num}{sep}{l}"));
            n += inc;
        } else {
            let pad = width + sep.chars().count();
            out.line(&format!("{:pad$}{l}", ""));
        }
    }
    0
}
