//! mv: move (rename) files.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let (_, paths) = parse_flags(env::args());
    if paths.len() < 2 {
        eprintln!("usage: mv src... dst");
        return 1;
    }
    let (srcs, dst) = paths.split_at(paths.len() - 1);
    let dst = &dst[0];
    let into_dir = fs::is_dir(dst);
    let mut st = 0;
    for s in srcs {
        let target = if into_dir {
            fs::join(dst, fs::basename(s))
        } else {
            dst.clone()
        };
        match fs::rename(s, &target) {
            Ok(()) => {}
            Err(Errno(abi::errno::EXDEV)) => {
                // Across file systems: copy then remove.
                let r = process::run("cp", &["cp", "-r", s, &target]).and_then(|c| {
                    if c == 0 {
                        process::run("rm", &["rm", "-r", s])
                    } else {
                        Ok(c)
                    }
                });
                if r != Ok(0) {
                    eprintln!("mv: {s}: cannot move across file systems");
                    st = 1;
                }
            }
            Err(e) => {
                eprintln!("mv: {s}: {e}");
                st = 1;
            }
        }
    }
    st
}
