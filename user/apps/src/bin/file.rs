//! file: guess file types from their contents.
#![no_std]
#![no_main]

use ulib::prelude::*;

fn kind(path: &str) -> String {
    use abi::mode::*;
    let st = match fs::lstat(path) {
        Ok(s) => s,
        Err(e) => return format!("cannot open ({e})"),
    };
    match st.mode & S_IFMT {
        S_IFDIR => return String::from("directory"),
        S_IFLNK => {
            return format!(
                "symbolic link to {}",
                fs::read_link(path).unwrap_or_default()
            )
        }
        S_IFCHR => return String::from("character special"),
        S_IFBLK => return String::from("block special"),
        S_IFIFO => return String::from("fifo (named pipe)"),
        S_IFSOCK => return String::from("socket"),
        _ => {}
    }
    if st.size == 0 {
        return String::from("empty");
    }
    let Ok(f) = fs::File::open(path) else {
        return String::from("regular file, no read permission");
    };
    let mut b = [0u8; 512];
    let n = f.read(&mut b).unwrap_or(0);
    let b = &b[..n];
    if b.starts_with(b"\x7fELF") {
        let class = if b.get(4) == Some(&1) {
            "32-bit"
        } else {
            "64-bit"
        };
        let machine = match b.get(18) {
            Some(0xf3) => "RISC-V",
            Some(0x3e) => "x86-64",
            Some(0xb7) => "ARM aarch64",
            _ => "unknown arch",
        };
        let ty = match b.get(16) {
            Some(2) => "executable",
            Some(3) => "shared object",
            Some(1) => "relocatable",
            _ => "file",
        };
        return format!("ELF {class} LSB {ty}, {machine}, statically linked");
    }
    let magic: &[(&[u8], &str)] = &[
        (b"\x1f\x8b", "gzip compressed data"),
        (b"PK\x03\x04", "Zip archive data"),
        (b"\x89PNG", "PNG image data"),
        (b"GIF8", "GIF image data"),
        (b"\xff\xd8\xff", "JPEG image data"),
        (b"%PDF", "PDF document"),
        (b"BZh", "bzip2 compressed data"),
        (b"\xfd7zXZ", "XZ compressed data"),
        (b"#!", "script"),
    ];
    for (m, d) in magic {
        if b.starts_with(m) {
            if *d == "script" {
                let line = b.split(|&c| c == b'\n').next().unwrap_or(b"");
                let interp = String::from_utf8_lossy(&line[2..]);
                let prog = interp
                    .split_whitespace()
                    .next()
                    .map(fs::basename)
                    .unwrap_or("sh");
                return format!("{prog} script, ASCII text executable");
            }
            return String::from(*d);
        }
    }
    if n >= 262 && &b[257..262] == b"ustar" {
        return String::from("POSIX tar archive");
    }
    if b.len() >= 1082 && b[1080..1082] == [0x53, 0xef] {
        return String::from("ext2 filesystem data");
    }
    match core::str::from_utf8(b) {
        Ok(s) if !s.contains('\0') => {
            if s.is_ascii() {
                String::from("ASCII text")
            } else {
                String::from("UTF-8 Unicode text")
            }
        }
        _ => {
            if b.iter().filter(|&&c| c == 0 || (c < 9)).count() * 10 < b.len()
                && core::str::from_utf8(b).is_err()
                && b.iter().all(|&c| c != 0)
            {
                String::from("ISO-8859 text")
            } else {
                String::from("data")
            }
        }
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let brief = args.iter().any(|a| a == "-b");
    let files: Vec<&String> = args[1..].iter().filter(|a| !a.starts_with('-')).collect();
    if files.is_empty() {
        eprintln!("usage: file [-b] FILE...");
        return 1;
    }
    for f in files {
        if brief {
            println!("{}", kind(f));
        } else {
            println!("{f}: {}", kind(f));
        }
    }
    0
}
