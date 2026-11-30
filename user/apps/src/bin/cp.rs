//! cp: copy files and directories.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

fn copy_file(src: &str, dst: &str) -> SysResult<()> {
    let data = fs::read(src)?;
    let mode = fs::stat(src)?.mode & 0o7777;
    let f = fs::File::open_with(
        dst,
        abi::fcntl::O_WRONLY | abi::fcntl::O_CREAT | abi::fcntl::O_TRUNC,
        mode,
    )?;
    f.write_all(&data)
}

fn copy(src: &str, dst: &str, recursive: bool) -> bool {
    if fs::is_dir(src) {
        if !recursive {
            eprintln!("cp: {src}: is a directory (use -r)");
            return false;
        }
        if !fs::is_dir(dst) {
            if let Err(e) = fs::mkdir(dst, 0o755) {
                eprintln!("cp: {dst}: {e}");
                return false;
            }
        }
        let mut ok = true;
        for e in fs::read_dir(src).unwrap_or_default() {
            if e.name != "." && e.name != ".." {
                ok &= copy(&fs::join(src, &e.name), &fs::join(dst, &e.name), true);
            }
        }
        ok
    } else if let Err(e) = copy_file(src, dst) {
        eprintln!("cp: {src} -> {dst}: {e}");
        false
    } else {
        true
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let (flags, paths) = parse_flags(env::args());
    let recursive = flags.contains(&'r') || flags.contains(&'R');
    if paths.len() < 2 {
        eprintln!("usage: cp [-r] src... dst");
        return 1;
    }
    let (srcs, dst) = paths.split_at(paths.len() - 1);
    let dst = &dst[0];
    let into_dir = fs::is_dir(dst);
    if srcs.len() > 1 && !into_dir {
        eprintln!("cp: {dst}: not a directory");
        return 1;
    }
    let mut ok = true;
    for s in srcs {
        let target = if into_dir {
            fs::join(dst, fs::basename(s))
        } else {
            dst.clone()
        };
        ok &= copy(s, &target, recursive);
    }
    if ok {
        0
    } else {
        1
    }
}
