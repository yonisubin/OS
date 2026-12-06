//! gzip / gunzip / zcat: compress or expand files.
//! -d decompress, -c to stdout, -k keep input, -f force, -l list,
//! -t test, -1..-9 level, -v verbose, -p N compress with N threads.
#![no_std]
#![no_main]

extern crate alloc;

use textkit::deflate;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let prog = env::program_name();
    let mut decompress = prog == "gunzip" || prog == "zcat";
    let mut stdout = prog == "zcat";
    let (mut keep, mut force, mut list, mut test, mut verbose) =
        (false, false, false, false, false);
    let mut level = 6;
    let mut threads = 1usize;
    let mut files = Vec::new();
    let mut i = 0;
    let rest = &args[1..];
    while i < rest.len() {
        let a = &rest[i];
        i += 1;
        // -p N / -pN / --processes=N: the number of compression threads.
        let p = if a == "-p" {
            i += 1;
            rest.get(i - 1).map(|s| s.as_str())
        } else if let Some(n) = a.strip_prefix("--processes=") {
            Some(n)
        } else if a.len() > 2 && a.starts_with("-p") {
            Some(&a[2..])
        } else {
            None
        };
        if a == "-p" || a.starts_with("--processes=") || (a.len() > 2 && a.starts_with("-p")) {
            match p.and_then(|n| n.parse::<usize>().ok()) {
                Some(n) if n >= 1 => threads = n.min(64),
                _ => {
                    eprintln!("{prog}: invalid -p value");
                    return 1;
                }
            }
            continue;
        }
        if a.len() > 1 && a.starts_with('-') && !a.starts_with("--") {
            for c in a[1..].chars() {
                match c {
                    'd' => decompress = true,
                    'c' => stdout = true,
                    'k' => keep = true,
                    'f' => force = true,
                    'l' => list = true,
                    't' => test = true,
                    'v' => verbose = true,
                    'n' | 'N' | 'q' => {}
                    d if d.is_ascii_digit() => level = d as u32 - '0' as u32,
                    _ => {
                        eprintln!("{prog}: invalid option -- '{c}'");
                        return 1;
                    }
                }
            }
        } else if a == "--stdout" {
            stdout = true;
        } else if a == "--decompress" {
            decompress = true;
        } else if a == "--keep" {
            keep = true;
        } else {
            files.push(a.clone());
        }
    }
    if files.is_empty() {
        files.push(String::from("-"));
    }
    let mut st = 0;
    if list {
        println!("  compressed uncompressed  ratio uncompressed_name");
    }
    for f in &files {
        let data = match apps::read_input(f) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("{prog}: {f}: {e}");
                st = 1;
                continue;
            }
        };
        let to_stdout = stdout || f == "-";
        if decompress || list || test {
            let out = match deflate::gunzip(&data) {
                Ok(o) => o,
                Err(e) => {
                    eprintln!("{prog}: {f}: {e}");
                    st = 1;
                    continue;
                }
            };
            if test {
                if verbose {
                    eprintln!("{f}: OK");
                }
                continue;
            }
            let name = f
                .strip_suffix(".gz")
                .or_else(|| f.strip_suffix(".tgz").map(|_| f.as_str()))
                .unwrap_or(f);
            let name = if f.ends_with(".tgz") {
                format!("{}.tar", &f[..f.len() - 4])
            } else {
                String::from(name)
            };
            if list {
                let ratio = if out.is_empty() {
                    0
                } else {
                    1000 - data.len() as i64 * 1000 / out.len() as i64
                };
                println!(
                    "{:>12} {:>13} {:>5}.{}% {name}",
                    data.len(),
                    out.len(),
                    ratio / 10,
                    (ratio % 10).abs()
                );
                continue;
            }
            if to_stdout {
                let _ = io::write_all(1, &out);
                continue;
            }
            if !f.ends_with(".gz") && !f.ends_with(".tgz") {
                eprintln!("{prog}: {f}: unknown suffix -- ignored");
                st = 1;
                continue;
            }
            if fs::exists(&name) && !force {
                eprintln!("{prog}: {name} already exists; use -f to overwrite");
                st = 1;
                continue;
            }
            if let Err(e) = fs::write(&name, &out) {
                eprintln!("{prog}: {name}: {e}");
                st = 1;
                continue;
            }
            if verbose {
                eprintln!("{f}: replaced with {name}");
            }
            if !keep {
                let _ = fs::remove_file(f);
            }
        } else {
            let mtime = fs::stat(f).map(|s| s.mtime as u32).unwrap_or(0);
            let base = if f == "-" {
                None
            } else {
                Some(fs::basename(f))
            };
            let out = if threads > 1 {
                parallel_gzip(data.clone(), level, base, mtime, threads)
            } else {
                deflate::gzip(&data, level, base, mtime)
            };
            if to_stdout {
                let _ = io::write_all(1, &out);
                continue;
            }
            if f.ends_with(".gz") && !force {
                eprintln!("{prog}: {f} already has .gz suffix -- unchanged");
                continue;
            }
            let name = format!("{f}.gz");
            if fs::exists(&name) && !force {
                eprintln!("{prog}: {name} already exists; use -f to overwrite");
                st = 1;
                continue;
            }
            if let Err(e) = fs::write(&name, &out) {
                eprintln!("{prog}: {name}: {e}");
                st = 1;
                continue;
            }
            if verbose {
                let pct = if data.is_empty() {
                    0
                } else {
                    100 - out.len() * 100 / data.len().max(1)
                };
                eprintln!("{f}:\t{pct}% -- replaced with {name}");
            }
            if !keep {
                let _ = fs::remove_file(f);
            }
        }
    }
    st
}

/// Size of the pieces compressed independently by `-p`.
const PIECE: usize = 128 * 1024;

/// Compresses `data` in pieces with `n` threads, pigz-style: each piece
/// is a separate DEFLATE block sequence ending on a byte boundary, so the
/// pieces join into one ordinary gzip stream.
fn parallel_gzip(data: Vec<u8>, level: u32, name: Option<&str>, mtime: u32, n: usize) -> Vec<u8> {
    use alloc::sync::Arc;
    let data = Arc::new(data);
    let pieces = data.len().div_ceil(PIECE).max(1);
    let workers = n.min(pieces);
    let mut handles = Vec::new();
    for w in 0..workers {
        let mine = data.clone();
        let job = move || {
            let mut out = Vec::new();
            for k in (w..pieces).step_by(workers) {
                let end = ((k + 1) * PIECE).min(mine.len());
                let piece = &mine[(k * PIECE).min(end)..end];
                out.push((k, deflate::deflate_chunk(piece, level, k + 1 == pieces)));
            }
            out
        };
        match ulib::thread::spawn(job) {
            Ok(h) => handles.push(h),
            Err(_) => return deflate::gzip(&data, level, name, mtime),
        }
    }
    let mut parts: Vec<(usize, Vec<u8>)> = Vec::new();
    for h in handles {
        parts.extend(h.join().unwrap_or_default());
    }
    parts.sort_by_key(|p| p.0);
    let raw: Vec<u8> = parts.into_iter().flat_map(|p| p.1).collect();
    deflate::gzip_member(&raw, &data, level, name, mtime)
}
