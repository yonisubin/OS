//! ls: list directory contents.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

fn fmt_time(t: i64) -> String {
    let (y, mo, d, h, mi, _, _) = ulib::time::civil(t);
    const M: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!("{} {:>2} {y} {h:02}:{mi:02}", M[(mo - 1) as usize], d)
}

fn show(path: &str, name: &str, long: bool, classify: bool) {
    let st = match fs::lstat(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("ls: {path}: {e}");
            return;
        }
    };
    let mut shown = String::from(name);
    if classify {
        match st.mode & abi::mode::S_IFMT {
            abi::mode::S_IFDIR => shown.push('/'),
            abi::mode::S_IFLNK => shown.push('@'),
            abi::mode::S_IFIFO => shown.push('|'),
            _ if st.mode & 0o111 != 0 => shown.push('*'),
            _ => {}
        }
    }
    if long {
        let size = if st.mode & abi::mode::S_IFMT == abi::mode::S_IFCHR {
            format!("{}, {}", st.rdev >> 8, st.rdev & 0xff)
        } else {
            format!("{}", st.size)
        };
        let mut line = format!(
            "{} {:>2} {:>4} {:>4} {:>8} {} {}",
            fs::mode_string(st.mode),
            st.nlink,
            st.uid,
            st.gid,
            size,
            fmt_time(st.mtime),
            shown
        );
        if st.mode & abi::mode::S_IFMT == abi::mode::S_IFLNK {
            if let Ok(t) = fs::read_link(path) {
                line.push_str(&format!(" -> {t}"));
            }
        }
        println!("{line}");
    } else {
        println!("{shown}");
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let (flags, mut paths) = parse_flags(env::args());
    let long = flags.contains(&'l');
    let all = flags.contains(&'a');
    let classify = flags.contains(&'F');
    let one_dir = flags.contains(&'d');
    if paths.is_empty() {
        paths.push(String::from("."));
    }
    let mut st = 0;
    let multi = paths.len() > 1;
    for (i, p) in paths.iter().enumerate() {
        if fs::is_dir(p) && !one_dir {
            if multi {
                if i > 0 {
                    println!();
                }
                println!("{p}:");
            }
            match fs::read_dir(p) {
                Ok(mut entries) => {
                    entries.sort_by(|a, b| a.name.cmp(&b.name));
                    for e in entries {
                        if !all && e.name.starts_with('.') {
                            continue;
                        }
                        show(&fs::join(p, &e.name), &e.name, long, classify);
                    }
                }
                Err(e) => {
                    eprintln!("ls: {p}: {e}");
                    st = 1;
                }
            }
        } else if fs::lstat(p).is_ok() {
            show(p, p, long, classify);
        } else {
            eprintln!("ls: {p}: No such file or directory");
            st = 1;
        }
    }
    st
}
