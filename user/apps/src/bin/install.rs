//! install: copy files and set modes (-m MODE, -d make directories, -D
//! create leading directories, -o/-g owner and group).
#![no_std]
#![no_main]

use apps::getopt;
use ulib::prelude::*;

fn mkdir_p(p: &str) -> SysResult<()> {
    let mut cur = String::new();
    for c in p.split('/') {
        if c.is_empty() {
            cur.push('/');
            continue;
        }
        if !cur.is_empty() && !cur.ends_with('/') {
            cur.push('/');
        }
        cur.push_str(c);
        if !fs::is_dir(&cur) {
            fs::mkdir(&cur, 0o755)?;
        }
    }
    Ok(())
}

fn owner_of(file: &str, v: &str) -> Option<u32> {
    v.parse().ok().or_else(|| {
        fs::read_to_string(file).ok()?.lines().find_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            (f[0] == v).then(|| f.get(2)?.parse().ok()).flatten()
        })
    })
}

#[no_mangle]
pub fn main() -> i32 {
    let (opts, args) = match getopt(env::args(), "dDcsvpm:o:g:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("install: {e}");
            return 1;
        }
    };
    let has = |c| opts.iter().any(|(o, _)| *o == c);
    let get = |c| {
        opts.iter()
            .rev()
            .find(|(o, _)| *o == c)
            .map(|(_, v)| v.clone())
    };
    let mode = get('m')
        .map(|m| u32::from_str_radix(&m, 8).unwrap_or(0o755))
        .unwrap_or(0o755);
    let uid = get('o').and_then(|v| owner_of("/etc/passwd", &v));
    let gid = get('g').and_then(|v| owner_of("/etc/group", &v));
    let fix = |p: &str| {
        let _ = fs::chmod(p, mode);
        if uid.is_some() || gid.is_some() {
            let _ = fs::chown(p, uid.unwrap_or(u32::MAX), gid.unwrap_or(u32::MAX));
        }
    };
    if has('d') {
        for d in &args {
            if let Err(e) = mkdir_p(d) {
                eprintln!("install: {d}: {e}");
                return 1;
            }
            fix(d);
        }
        return 0;
    }
    if args.len() < 2 {
        eprintln!("usage: install [-m MODE] [-D] SRC... DEST | install -d DIR...");
        return 1;
    }
    let dest = &args[args.len() - 1];
    let srcs = &args[..args.len() - 1];
    if has('D') {
        let parent = if srcs.len() > 1 {
            dest.as_str()
        } else {
            fs::dirname(dest)
        };
        let _ = mkdir_p(parent);
    }
    for s in srcs {
        let target = if fs::is_dir(dest) {
            fs::join(dest, fs::basename(s))
        } else {
            dest.clone()
        };
        let data = match fs::read(s) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("install: {s}: {e}");
                return 1;
            }
        };
        let _ = fs::remove_file(&target);
        if let Err(e) = fs::write(&target, &data) {
            eprintln!("install: {target}: {e}");
            return 1;
        }
        fix(&target);
        if has('v') {
            println!("'{s}' -> '{target}'");
        }
    }
    0
}
