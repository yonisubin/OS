//! tee: copy standard input to standard output and files.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let (flags, files) = parse_flags(env::args());
    let mut outs = Vec::new();
    for f in &files {
        let r = if flags.contains(&'a') {
            fs::File::append(f)
        } else {
            fs::File::create(f)
        };
        match r {
            Ok(file) => outs.push(file),
            Err(e) => eprintln!("tee: {f}: {e}"),
        }
    }
    let mut buf = [0u8; 4096];
    loop {
        match sys::read(0, &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let _ = io::write_all(1, &buf[..n]);
                for o in &outs {
                    let _ = o.write_all(&buf[..n]);
                }
            }
        }
    }
    0
}
