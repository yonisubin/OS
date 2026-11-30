//! hexdump: canonical hex+ASCII dump (like hexdump -C).
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let (_, files) = parse_flags(env::args());
    let f = files.first().cloned().unwrap_or_else(|| String::from("-"));
    let data = match read_input(&f) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("hexdump: {f}: {e}");
            return 1;
        }
    };
    let mut out = String::new();
    for (i, chunk) in data.chunks(16).enumerate() {
        out.push_str(&format!("{:08x}  ", i * 16));
        for j in 0..16 {
            match chunk.get(j) {
                Some(b) => out.push_str(&format!("{b:02x} ")),
                None => out.push_str("   "),
            }
            if j == 7 {
                out.push(' ');
            }
        }
        out.push_str(" |");
        for &b in chunk {
            out.push(if (0x20..0x7f).contains(&b) {
                b as char
            } else {
                '.'
            });
        }
        out.push_str("|\n");
    }
    out.push_str(&format!("{:08x}\n", data.len()));
    let _ = io::write_all(1, out.as_bytes());
    0
}
