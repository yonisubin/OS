//! md5sum / sha1sum / sha224sum / sha256sum / sha384sum / sha512sum: print or check (-c) message digests.
#![no_std]
#![no_main]

use apps::Out;
use crypto::sha2;
use textkit::hash;
use ulib::prelude::*;

fn digest(kind: &str, data: &[u8]) -> String {
    match kind {
        "md5sum" => hash::hex(&hash::md5(data)),
        "sha1sum" => hash::hex(&hash::sha1(data)),
        "sha224sum" => hash::hex(&sha2::sha224(data)),
        "sha384sum" => hash::hex(&sha2::sha384(data)),
        "sha512sum" => hash::hex(&sha2::sha512(data)),
        _ => hash::hex(&hash::sha256(data)),
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut kind = String::from(env::program_name());
    if kind == "hashsum" {
        kind = String::from("sha256sum");
    }
    let mut check = false;
    let mut files = Vec::new();
    for a in &args[1..] {
        match a.as_str() {
            "-c" | "--check" => check = true,
            "-b" | "-t" => {}
            s if s.starts_with("--algo=") => kind = format!("{}sum", &s[7..]),
            _ => files.push(a.clone()),
        }
    }
    if files.is_empty() {
        files.push(String::from("-"));
    }
    let mut out = Out::new();
    let mut st = 0;
    for f in &files {
        let data = match apps::read_input(f) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("{kind}: {f}: {e}");
                st = 1;
                continue;
            }
        };
        if check {
            for l in String::from_utf8_lossy(&data).lines() {
                let Some((sum, name)) = l.split_once("  ").or_else(|| l.split_once(" *")) else {
                    continue;
                };
                match apps::read_input(name) {
                    Ok(d) if digest(&kind, &d) == sum => out.line(&format!("{name}: OK")),
                    Ok(_) => {
                        out.line(&format!("{name}: FAILED"));
                        st = 1;
                    }
                    Err(e) => {
                        out.line(&format!("{name}: FAILED open or read ({e})"));
                        st = 1;
                    }
                }
            }
        } else {
            out.line(&format!("{}  {f}", digest(&kind, &data)));
        }
    }
    st
}
