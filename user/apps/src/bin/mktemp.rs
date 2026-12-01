//! mktemp: create a unique temporary file or directory (-d), from a
//! template ending in XXX (default /tmp/tmp.XXXXXXXXXX); -p DIR, -u dry run.
#![no_std]
#![no_main]

use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let (mut dir, mut dry, mut base) = (false, false, None::<String>);
    let mut template = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "-d" => dir = true,
            "-u" => dry = true,
            "-q" => {}
            "-p" | "--tmpdir" => {
                i += 1;
                base = args.get(i).cloned();
            }
            "-t" => {}
            a => template = Some(String::from(a)),
        }
        i += 1;
    }
    let t = template.unwrap_or_else(|| String::from("tmp.XXXXXXXXXX"));
    let t = if t.contains('/') {
        t
    } else {
        fs::join(base.as_deref().unwrap_or("/tmp"), &t)
    };
    let xs = t.len() - t.trim_end_matches('X').len();
    if xs < 3 {
        eprintln!("mktemp: too few X's in template '{t}'");
        return 1;
    }
    const C: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    for _ in 0..100 {
        let mut r = vec![0u8; xs];
        let _ = sys::getrandom(&mut r);
        let suffix: String = r.iter().map(|b| C[*b as usize % C.len()] as char).collect();
        let p = format!("{}{suffix}", &t[..t.len() - xs]);
        if dry {
            if !fs::exists(&p) {
                println!("{p}");
                return 0;
            }
            continue;
        }
        let ok = if dir {
            fs::mkdir(&p, 0o700).is_ok()
        } else {
            use abi::fcntl::*;
            sys::openat(AT_FDCWD, &fs::cstr(&p), O_WRONLY | O_CREAT | O_EXCL, 0o600)
                .map(sys::close)
                .is_ok()
        };
        if ok {
            println!("{p}");
            return 0;
        }
    }
    eprintln!("mktemp: failed to create file via template '{t}'");
    1
}
