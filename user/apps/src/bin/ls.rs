//! ls: list directory contents.
//! -l long, -a all, -A almost all, -d directories themselves, -F
//! classify, -h human sizes, -i inodes, -n numeric ids, -R recursive,
//! -r reverse, -t by time, -S by size, -U unsorted, -1 one per line,
//! -C columns, -m commas, -s blocks, --color[=auto|always|never].
#![no_std]
#![no_main]

use apps::{human_size, Out};
use ulib::prelude::*;

struct Opts {
    long: bool,
    all: bool,
    almost: bool,
    dirs: bool,
    classify: bool,
    human: bool,
    inode: bool,
    numeric: bool,
    recursive: bool,
    reverse: bool,
    by_time: bool,
    by_size: bool,
    unsorted: bool,
    one: bool,
    commas: bool,
    blocks: bool,
    color: bool,
    columns: bool,
}

/// One row of `ls -l`: inode, mode, links, owner, group, size, time, name.
type LongRow = (u32, String, u32, String, String, String, String, String);

struct Ent {
    name: String,
    path: String,
    st: Option<abi::Stat>,
}

fn fmt_time(t: i64) -> String {
    let (y, mo, d, h, mi, _, _) = ulib::time::civil(t);
    const M: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let now = ulib::time::now();
    if (now - t).abs() < 182 * 86400 {
        format!("{} {:>2} {h:02}:{mi:02}", M[(mo - 1) as usize], d)
    } else {
        format!("{} {:>2}  {y}", M[(mo - 1) as usize], d)
    }
}

fn color_of(st: &abi::Stat) -> &'static str {
    use abi::mode::*;
    match st.mode & S_IFMT {
        S_IFDIR => "1;34",
        S_IFLNK => "1;36",
        S_IFIFO => "33",
        S_IFSOCK => "1;35",
        S_IFCHR | S_IFBLK => "1;33",
        _ if st.mode & 0o111 != 0 => "1;32",
        _ => "",
    }
}

fn decorate(e: &Ent, o: &Opts) -> (String, usize) {
    let mut s = String::new();
    let mut w = e.name.chars().count();
    let st = e.st.as_ref();
    let col = if o.color { st.map_or("", color_of) } else { "" };
    if !col.is_empty() {
        s.push_str(&format!("\x1b[{col}m{}\x1b[0m", e.name));
    } else {
        s.push_str(&e.name);
    }
    if o.classify {
        if let Some(st) = st {
            use abi::mode::*;
            let c = match st.mode & S_IFMT {
                S_IFDIR => Some('/'),
                S_IFLNK => Some('@'),
                S_IFIFO => Some('|'),
                S_IFSOCK => Some('='),
                S_IFREG if st.mode & 0o111 != 0 => Some('*'),
                _ => None,
            };
            if let Some(c) = c {
                s.push(c);
                w += 1;
            }
        }
    }
    (s, w)
}

fn print_list(ents: &[Ent], o: &Opts, out: &mut Out) {
    if o.long {
        let mut rows = Vec::new();
        let mut total = 0u64;
        for e in ents {
            let Some(st) = &e.st else { continue };
            total += (st.size.div_ceil(1024)).max(if st.size > 0 { 1 } else { 0 });
            let owner = if o.numeric {
                format!("{}", st.uid)
            } else {
                apps::user_name(st.uid).unwrap_or_else(|| format!("{}", st.uid))
            };
            let group = if o.numeric {
                format!("{}", st.gid)
            } else {
                apps::group_name(st.gid).unwrap_or_else(|| format!("{}", st.gid))
            };
            let size = if st.mode & abi::mode::S_IFMT == abi::mode::S_IFCHR
                || st.mode & abi::mode::S_IFMT == abi::mode::S_IFBLK
            {
                format!("{}, {}", st.rdev >> 8, st.rdev & 0xff)
            } else if o.human {
                human_size(st.size)
            } else {
                format!("{}", st.size)
            };
            let (name, _) = decorate(e, o);
            let mut name = name;
            if st.mode & abi::mode::S_IFMT == abi::mode::S_IFLNK {
                if let Ok(t) = fs::read_link(&e.path) {
                    name.push_str(&format!(" -> {t}"));
                }
            }
            rows.push((
                st.ino,
                fs::mode_string(st.mode),
                st.nlink,
                owner,
                group,
                size,
                fmt_time(st.mtime),
                name,
            ));
        }
        if !o.dirs {
            out.line(&format!("total {total}"));
        }
        let w = |f: &dyn Fn(&LongRow) -> usize| rows.iter().map(f).max().unwrap_or(0);
        let (wl, wo, wg, ws, wi) = (
            w(&|r| format!("{}", r.2).len()),
            w(&|r| r.3.len()),
            w(&|r| r.4.len()),
            w(&|r| r.5.len()),
            w(&|r| format!("{}", r.0).len()),
        );
        for r in rows {
            let ino = if o.inode {
                format!("{:>wi$} ", r.0)
            } else {
                String::new()
            };
            out.line(&format!(
                "{ino}{} {:>wl$} {:<wo$} {:<wg$} {:>ws$} {} {}",
                r.1, r.2, r.3, r.4, r.5, r.6, r.7
            ));
        }
        return;
    }
    let items: Vec<(String, usize)> = ents
        .iter()
        .map(|e| {
            let (mut s, mut w) = decorate(e, o);
            if o.blocks {
                let b = e.st.map_or(0, |s| s.size.div_ceil(1024));
                s = format!("{b:>4} {s}");
                w += 5;
            }
            if o.inode {
                let i = e.st.map_or(0, |s| s.ino);
                s = format!("{i:>7} {s}");
                w += 8;
            }
            (s, w)
        })
        .collect();
    if o.commas {
        let v: Vec<&str> = items.iter().map(|(s, _)| s.as_str()).collect();
        out.line(&v.join(", "));
        return;
    }
    if o.one || !o.columns {
        for (s, _) in &items {
            out.line(s);
        }
        return;
    }
    let cols = ulib::term::size(1).1;
    let maxw = items.iter().map(|(_, w)| *w).max().unwrap_or(0) + 2;
    let ncol = (cols / maxw.max(1)).max(1);
    let nrow = items.len().div_ceil(ncol);
    for r in 0..nrow {
        let mut line = String::new();
        for c in 0..ncol {
            if let Some((s, w)) = items.get(c * nrow + r) {
                line.push_str(s);
                if c + 1 < ncol && (c + 1) * nrow + r < items.len() {
                    for _ in *w..maxw {
                        line.push(' ');
                    }
                }
            }
        }
        out.line(&line);
    }
}

fn sort(ents: &mut [Ent], o: &Opts) {
    if o.unsorted {
        return;
    }
    ents.sort_by(|a, b| {
        let (sa, sb) = (a.st.unwrap_or_default(), b.st.unwrap_or_default());
        let ord = if o.by_time {
            sb.mtime.cmp(&sa.mtime).then(a.name.cmp(&b.name))
        } else if o.by_size {
            sb.size.cmp(&sa.size).then(a.name.cmp(&b.name))
        } else {
            a.name.cmp(&b.name)
        };
        if o.reverse {
            ord.reverse()
        } else {
            ord
        }
    });
}

fn list_dir(path: &str, o: &Opts, out: &mut Out, header: bool, first: &mut bool) -> i32 {
    let entries = match fs::read_dir(path) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("ls: cannot open directory '{path}': {e}");
            return 2;
        }
    };
    let mut ents: Vec<Ent> = entries
        .into_iter()
        .filter(|e| {
            if e.name.starts_with('.') {
                o.all || (o.almost && e.name != "." && e.name != "..")
            } else {
                true
            }
        })
        .map(|e| {
            let p = fs::join(path, &e.name);
            Ent {
                st: fs::lstat(&p).ok(),
                name: e.name,
                path: p,
            }
        })
        .collect();
    sort(&mut ents, o);
    if header {
        if !*first {
            out.line("");
        }
        out.line(&format!("{path}:"));
    }
    *first = false;
    print_list(&ents, o, out);
    let mut st = 0;
    if o.recursive {
        for e in &ents {
            if e.name == "." || e.name == ".." {
                continue;
            }
            if e.st
                .is_some_and(|s| s.mode & abi::mode::S_IFMT == abi::mode::S_IFDIR)
            {
                st |= list_dir(&e.path, o, out, true, first);
            }
        }
    }
    st
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let tty = ulib::term::is_tty(1);
    let mut o = Opts {
        long: false,
        all: false,
        almost: false,
        dirs: false,
        classify: false,
        human: false,
        inode: false,
        numeric: false,
        recursive: false,
        reverse: false,
        by_time: false,
        by_size: false,
        unsorted: false,
        one: false,
        commas: false,
        blocks: false,
        color: false,
        columns: tty,
    };
    let mut paths = Vec::new();
    let mut only = false;
    for a in &args[1..] {
        if only || !a.starts_with('-') || a == "-" {
            paths.push(a.clone());
            continue;
        }
        if a == "--" {
            only = true;
            continue;
        }
        if let Some(c) = a.strip_prefix("--color") {
            o.color = match c.trim_start_matches('=') {
                "" | "always" | "yes" | "force" => true,
                "auto" | "tty" | "if-tty" => tty,
                _ => false,
            };
            continue;
        }
        match a.as_str() {
            "--all" => o.all = true,
            "--human-readable" => o.human = true,
            "--classify" => o.classify = true,
            "--recursive" => o.recursive = true,
            "--reverse" => o.reverse = true,
            _ if a.starts_with("--") => {
                eprintln!("ls: unrecognized option '{a}'");
                return 2;
            }
            _ => {
                for c in a[1..].chars() {
                    match c {
                        'l' => o.long = true,
                        'a' => o.all = true,
                        'A' => o.almost = true,
                        'd' => o.dirs = true,
                        'F' => o.classify = true,
                        'h' => o.human = true,
                        'i' => o.inode = true,
                        'n' => {
                            o.numeric = true;
                            o.long = true;
                        }
                        'R' => o.recursive = true,
                        'r' => o.reverse = true,
                        't' => o.by_time = true,
                        'S' => o.by_size = true,
                        'U' | 'f' => o.unsorted = true,
                        '1' => o.one = true,
                        'C' => o.columns = true,
                        'm' => o.commas = true,
                        's' => o.blocks = true,
                        'p' => o.classify = true,
                        _ => {
                            eprintln!("ls: invalid option -- '{c}'");
                            return 2;
                        }
                    }
                }
            }
        }
    }
    if paths.is_empty() {
        paths.push(String::from("."));
    }
    let mut out = Out::new();
    let mut st = 0;
    let mut files: Vec<Ent> = Vec::new();
    let mut dirs: Vec<String> = Vec::new();
    for p in &paths {
        match fs::lstat(p) {
            Ok(s) => {
                let is_dir = s.mode & abi::mode::S_IFMT == abi::mode::S_IFDIR
                    || (s.mode & abi::mode::S_IFMT == abi::mode::S_IFLNK
                        && !o.long
                        && fs::is_dir(p));
                if is_dir && !o.dirs {
                    dirs.push(p.clone());
                } else {
                    files.push(Ent {
                        name: p.clone(),
                        path: p.clone(),
                        st: Some(s),
                    });
                }
            }
            Err(e) => {
                eprintln!("ls: cannot access '{p}': {e}");
                st = 2;
            }
        }
    }
    sort(&mut files, &o);
    let saved_dirs = o.dirs;
    if !files.is_empty() {
        o.dirs = true; // no "total" line for plain files
        print_list(&files, &o, &mut out);
        o.dirs = saved_dirs;
    }
    dirs.sort();
    let header = dirs.len() + files.len() > 1 || o.recursive;
    let mut first = files.is_empty();
    for d in &dirs {
        st |= list_dir(d, &o, &mut out, header, &mut first);
    }
    st
}
