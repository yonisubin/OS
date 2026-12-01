//! readlink / realpath: print a symlink target, or the canonical path
//! (-f, or when run as realpath; -e requires existence, -m allows missing).
#![no_std]
#![no_main]

use ulib::prelude::*;

/// Resolves `.`, `..` and symlinks in `path`.
fn canonical(path: &str, must_exist: bool) -> Option<String> {
    let cwd = fs::getcwd().unwrap_or_else(|_| String::from("/"));
    let mut todo: Vec<String> = if path.starts_with('/') {
        Vec::new()
    } else {
        cwd.split('/')
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect()
    };
    let mut comps: Vec<String> = path
        .split('/')
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    comps.reverse();
    let mut done: Vec<String> = Vec::new();
    done.append(&mut todo);
    let mut links = 0;
    while let Some(c) = comps.pop() {
        match c.as_str() {
            "." => continue,
            ".." => {
                done.pop();
                continue;
            }
            _ => {}
        }
        let cur = format!("/{}", {
            let mut v = done.clone();
            v.push(c.clone());
            v.join("/")
        });
        match fs::lstat(&cur) {
            Ok(st) if st.mode & abi::mode::S_IFMT == abi::mode::S_IFLNK => {
                links += 1;
                if links > 40 {
                    return None;
                }
                let t = fs::read_link(&cur).ok()?;
                if t.starts_with('/') {
                    done.clear();
                }
                let mut tc: Vec<String> = t
                    .split('/')
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect();
                tc.reverse();
                comps.extend(tc);
            }
            Ok(_) => done.push(c),
            Err(_) => {
                if must_exist || !comps.is_empty() && must_exist {
                    return None;
                }
                done.push(c);
            }
        }
    }
    Some(format!("/{}", done.join("/")))
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let realpath = env::program_name() == "realpath";
    let mut canon = realpath;
    let mut must = realpath;
    let mut newline = true;
    let mut files = Vec::new();
    for a in &args[1..] {
        match a.as_str() {
            "-f" => {
                canon = true;
                must = false;
            }
            "-e" => {
                canon = true;
                must = true;
            }
            "-m" => {
                canon = true;
                must = false;
            }
            "-n" => newline = false,
            "-s" | "-q" | "-v" => {}
            _ => files.push(a.clone()),
        }
    }
    let mut st = 0;
    for f in &files {
        let r = if canon {
            canonical(f, must)
        } else {
            fs::read_link(f).ok()
        };
        match r {
            Some(p) => {
                if newline {
                    println!("{p}");
                } else {
                    print!("{p}");
                }
            }
            None => {
                if realpath {
                    eprintln!("realpath: {f}: No such file or directory");
                }
                st = 1;
            }
        }
    }
    st
}
