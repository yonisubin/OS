//! find: walk a directory tree (-name pattern, -type f|d).
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

fn glob(p: &[char], s: &[char]) -> bool {
    match p.first() {
        None => s.is_empty(),
        Some('*') => (0..=s.len()).any(|i| glob(&p[1..], &s[i..])),
        Some('?') => !s.is_empty() && glob(&p[1..], &s[1..]),
        Some(c) => !s.is_empty() && s[0] == *c && glob(&p[1..], &s[1..]),
    }
}

fn walk(path: &str, name: Option<&[char]>, kind: Option<char>, out: &mut String) {
    let Ok(st) = fs::lstat(path) else { return };
    let is_dir = st.mode & abi::mode::S_IFMT == abi::mode::S_IFDIR;
    let base: Vec<char> = fs::basename(path).chars().collect();
    let name_ok = name.is_none_or(|p| glob(p, &base));
    let kind_ok = match kind {
        Some('d') => is_dir,
        Some('f') => st.mode & abi::mode::S_IFMT == abi::mode::S_IFREG,
        Some('l') => st.mode & abi::mode::S_IFMT == abi::mode::S_IFLNK,
        _ => true,
    };
    if name_ok && kind_ok {
        out.push_str(path);
        out.push('\n');
    }
    if is_dir {
        let mut entries = fs::read_dir(path).unwrap_or_default();
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        for e in entries {
            if e.name != "." && e.name != ".." {
                walk(&fs::join(path, &e.name), name, kind, out);
            }
        }
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut roots = Vec::new();
    let mut name = None;
    let mut kind = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "-name" => {
                name = args.get(i + 1).map(|s| s.chars().collect::<Vec<char>>());
                i += 1;
            }
            "-type" => {
                kind = args.get(i + 1).and_then(|s| s.chars().next());
                i += 1;
            }
            p => roots.push(String::from(p)),
        }
        i += 1;
    }
    if roots.is_empty() {
        roots.push(String::from("."));
    }
    let mut out = String::new();
    for r in &roots {
        walk(r, name.as_deref(), kind, &mut out);
    }
    let _ = io::write_all(1, out.as_bytes());
    0
}
