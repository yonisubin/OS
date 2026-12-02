//! logrotate: rotate log files that have grown too large.
//!
//! Usage: logrotate [-f] [-z] [-s SIZE] [-n COUNT] FILE...
//!
//! When FILE is at least SIZE bytes (default 64k; suffixes k and M) or -f
//! is given, FILE.1 becomes FILE.2 and so on up to COUNT old copies
//! (default 4), FILE becomes FILE.1 and FILE starts again empty with the
//! same permissions. -z compresses the old copies with gzip.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

fn rotate(path: &str, keep: u32, gz: bool) -> Result<(), String> {
    let st = fs::stat(path).map_err(|e| format!("{path}: {e}"))?;
    let ext = if gz { ".gz" } else { "" };
    let name = |i: u32| format!("{path}.{i}{ext}");
    let _ = fs::remove_file(&name(keep));
    for i in (1..keep).rev() {
        if fs::exists(&name(i)) {
            fs::rename(&name(i), &name(i + 1)).map_err(|e| format!("{}: {e}", name(i)))?;
        }
    }
    let data = fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let out = if gz {
        textkit::deflate::gzip(&data, 6, Some(fs::basename(path)), st.mtime.max(0) as u32)
    } else {
        data
    };
    fs::write(&name(1), &out).map_err(|e| format!("{}: {e}", name(1)))?;
    let _ = fs::chmod(&name(1), st.mode & 0o7777);
    let _ = fs::chown(&name(1), st.uid, st.gid);
    // Truncate in place, so programs appending to the file carry on.
    fs::write(path, b"").map_err(|e| format!("{path}: {e}"))?;
    Ok(())
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let (opts, files) = match getopt(args, "fzs:n:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("logrotate: {e}");
            return 2;
        }
    };
    let force = opts.iter().any(|o| o.0 == 'f');
    let gz = opts.iter().any(|o| o.0 == 'z');
    let size = opts
        .iter()
        .find(|o| o.0 == 's')
        .and_then(|o| parse_size(&o.1))
        .unwrap_or(64 * 1024);
    let keep = opts
        .iter()
        .find(|o| o.0 == 'n')
        .and_then(|o| o.1.parse().ok())
        .unwrap_or(4u32)
        .max(1);
    if files.is_empty() {
        eprintln!("usage: logrotate [-f] [-z] [-s size] [-n count] file...");
        return 2;
    }
    let mut status = 0;
    for f in &files {
        let Ok(st) = fs::stat(f) else {
            continue; // nothing to rotate
        };
        if !force && st.size < size {
            continue;
        }
        if let Err(e) = rotate(f, keep, gz) {
            eprintln!("logrotate: {e}");
            status = 1;
        }
    }
    status
}
