#![no_std]
#![no_main]

use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut newline = true;
    let mut escapes = false;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "-n" => newline = false,
            "-e" => escapes = true,
            "-ne" | "-en" => {
                newline = false;
                escapes = true;
            }
            _ => break,
        }
        i += 1;
    }
    let mut out = args[i..].join(" ");
    if escapes {
        out = out
            .replace("\\n", "\n")
            .replace("\\t", "\t")
            .replace("\\e", "\x1b")
            .replace("\\\\", "\\");
    }
    if newline {
        out.push('\n');
    }
    let _ = io::write_all(io::STDOUT, out.as_bytes());
    0
}
