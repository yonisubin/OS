//! mkdir: make directories.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

fn mkdir_p(path: &str) -> SysResult<()> {
    let mut cur = String::new();
    if path.starts_with('/') {
        cur.push('/');
    }
    for c in path.split('/').filter(|c| !c.is_empty()) {
        cur = if cur.is_empty() {
            String::from(c)
        } else {
            fs::join(&cur, c)
        };
        match fs::mkdir(&cur, 0o755) {
            Ok(()) => {}
            Err(Errno(abi::errno::EEXIST)) if fs::is_dir(&cur) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[no_mangle]
pub fn main() -> i32 {
    let (flags, dirs) = parse_flags(env::args());
    if dirs.is_empty() {
        eprintln!("usage: mkdir [-p] dir...");
        return 1;
    }
    let mut st = 0;
    for d in &dirs {
        let r = if flags.contains(&'p') {
            mkdir_p(d)
        } else {
            fs::mkdir(d, 0o755)
        };
        if let Err(e) = r {
            eprintln!("mkdir: {d}: {e}");
            st = 1;
        }
    }
    st
}
