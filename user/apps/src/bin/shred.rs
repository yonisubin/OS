//! shred: overwrite files with random data (-n PASSES, -z final zeros,
//! -u remove afterwards).
#![no_std]
#![no_main]

use apps::getopt;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let (opts, files) = match getopt(env::args(), "uzvn:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("shred: {e}");
            return 1;
        }
    };
    let has = |c| opts.iter().any(|(o, _)| *o == c);
    let passes: usize = opts
        .iter()
        .find(|(o, _)| *o == 'n')
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(3);
    let mut st = 0;
    for f in &files {
        let Ok(s) = fs::stat(f) else {
            eprintln!("shred: {f}: cannot stat");
            st = 1;
            continue;
        };
        let n = s.size as usize;
        let mut buf = vec![0u8; n];
        for _ in 0..passes {
            let _ = sys::getrandom(&mut buf);
            if let Err(e) = fs::write(f, &buf) {
                eprintln!("shred: {f}: {e}");
                st = 1;
            }
        }
        if has('z') {
            buf.fill(0);
            let _ = fs::write(f, &buf);
        }
        sys::sync();
        if has('u') {
            let _ = fs::remove_file(f);
        }
    }
    st
}
