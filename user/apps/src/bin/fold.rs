//! fold: wrap lines to a width (-w N, default 80); -s breaks at spaces.
#![no_std]
#![no_main]

use apps::{getopt, Out};
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let (opts, mut files) = match getopt(env::args(), "bsw:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("fold: {e}");
            return 1;
        }
    };
    let width: usize = opts
        .iter()
        .find(|(o, _)| *o == 'w')
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(80)
        .max(1);
    let spaces = opts.iter().any(|(o, _)| *o == 's');
    if files.is_empty() {
        files.push(String::from("-"));
    }
    let mut out = Out::new();
    for f in &files {
        let Ok(data) = apps::read_input(f) else {
            continue;
        };
        for l in apps::lines(&data) {
            let mut chars: Vec<char> = String::from_utf8_lossy(l).chars().collect();
            while chars.len() > width {
                let mut cut = width;
                if spaces {
                    if let Some(p) = chars[..width].iter().rposition(|&c| c == ' ') {
                        cut = p + 1;
                    }
                }
                let head: String = chars.drain(..cut).collect();
                out.line(&head);
            }
            let rest: String = chars.into_iter().collect();
            out.line(&rest);
        }
    }
    0
}
