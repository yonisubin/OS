//! rm: remove files or directories.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

fn remove(path: &str, recursive: bool, force: bool) -> bool {
    let st = match fs::lstat(path) {
        Ok(s) => s,
        Err(e) => {
            if !force {
                eprintln!("rm: {path}: {e}");
            }
            return force;
        }
    };
    if st.mode & abi::mode::S_IFMT == abi::mode::S_IFDIR {
        if !recursive {
            eprintln!("rm: {path}: is a directory");
            return false;
        }
        let mut ok = true;
        if let Ok(entries) = fs::read_dir(path) {
            for e in entries {
                if e.name != "." && e.name != ".." {
                    ok &= remove(&fs::join(path, &e.name), true, force);
                }
            }
        }
        if let Err(e) = fs::remove_dir(path) {
            eprintln!("rm: {path}: {e}");
            return false;
        }
        ok
    } else if let Err(e) = fs::remove_file(path) {
        eprintln!("rm: {path}: {e}");
        false
    } else {
        true
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let (flags, paths) = parse_flags(env::args());
    let recursive = flags.contains(&'r') || flags.contains(&'R');
    let force = flags.contains(&'f');
    if paths.is_empty() && !force {
        eprintln!("usage: rm [-rf] file...");
        return 1;
    }
    let mut ok = true;
    for p in &paths {
        ok &= remove(p, recursive, force);
    }
    if ok {
        0
    } else {
        1
    }
}
