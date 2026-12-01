//! tar: create (c), extract (x), list (t) or append (r) ustar archives.
//! f FILE archive (- = stdin/stdout), v verbose, z gzip, C DIR change
//! directory, O extract to stdout, --exclude=PATTERN.
#![no_std]
#![no_main]

use apps::Out;
use ulib::prelude::*;

const BLOCK: usize = 512;

fn octal(field: &[u8]) -> u64 {
    let s: String = field
        .iter()
        .take_while(|&&b| b != 0)
        .map(|&b| b as char)
        .collect();
    u64::from_str_radix(s.trim(), 8).unwrap_or(0)
}

fn put_octal(dst: &mut [u8], v: u64) {
    let w = dst.len() - 1;
    let s = format!("{v:0w$o}");
    dst[..w].copy_from_slice(&s.as_bytes()[s.len() - w..]);
    dst[w] = 0;
}

fn cstr(field: &[u8]) -> String {
    String::from_utf8_lossy(&field[..field.iter().position(|&b| b == 0).unwrap_or(field.len())])
        .into_owned()
}

struct Entry {
    name: String,
    mode: u32,
    uid: u32,
    gid: u32,
    size: u64,
    mtime: i64,
    kind: u8,
    link: String,
}

fn header(e: &Entry) -> Vec<Vec<u8>> {
    let mut blocks = Vec::new();
    let (mut name, mut prefix) = (e.name.clone(), String::new());
    if name.len() > 100 {
        // Split at a slash into prefix (155) and name (100), else use a
        // GNU long-name record.
        if let Some(i) = name[..name.len().min(156)]
            .rfind('/')
            .filter(|&i| name.len() - i - 1 <= 100 && i <= 155)
        {
            prefix = String::from(&name[..i]);
            name = String::from(&name[i + 1..]);
        } else {
            let mut long = Entry {
                name: String::from("././@LongLink"),
                mode: 0,
                uid: 0,
                gid: 0,
                size: e.name.len() as u64 + 1,
                mtime: 0,
                kind: b'L',
                link: String::new(),
            };
            long.name.truncate(100);
            blocks.extend(header(&long));
            let mut data = e.name.as_bytes().to_vec();
            data.push(0);
            data.resize(data.len().div_ceil(BLOCK) * BLOCK, 0);
            blocks.extend(data.chunks(BLOCK).map(|c| c.to_vec()));
            name = String::from(&e.name[..100]);
        }
    }
    let mut h = vec![0u8; BLOCK];
    h[..name.len().min(100)].copy_from_slice(&name.as_bytes()[..name.len().min(100)]);
    put_octal(&mut h[100..108], e.mode as u64 & 0o7777);
    put_octal(&mut h[108..116], e.uid as u64);
    put_octal(&mut h[116..124], e.gid as u64);
    put_octal(&mut h[124..136], e.size);
    put_octal(&mut h[136..148], e.mtime.max(0) as u64);
    h[148..156].fill(b' ');
    h[156] = e.kind;
    let l = e.link.len().min(100);
    h[157..157 + l].copy_from_slice(&e.link.as_bytes()[..l]);
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    let user = apps::user_name(e.uid).unwrap_or_default();
    let group = apps::group_name(e.gid).unwrap_or_default();
    h[265..265 + user.len().min(31)].copy_from_slice(&user.as_bytes()[..user.len().min(31)]);
    h[297..297 + group.len().min(31)].copy_from_slice(&group.as_bytes()[..group.len().min(31)]);
    let p = prefix.len().min(155);
    h[345..345 + p].copy_from_slice(&prefix.as_bytes()[..p]);
    let sum: u32 = h.iter().map(|&b| b as u32).sum();
    let s = format!("{sum:06o}\0 ");
    h[148..156].copy_from_slice(s.as_bytes());
    blocks.push(h);
    blocks
}

fn glob(p: &[char], s: &[char]) -> bool {
    match p.first() {
        None => s.is_empty(),
        Some('*') => (0..=s.len()).any(|i| glob(&p[1..], &s[i..])),
        Some('?') => !s.is_empty() && glob(&p[1..], &s[1..]),
        Some(c) => !s.is_empty() && s[0] == *c && glob(&p[1..], &s[1..]),
    }
}

struct Opts {
    verbose: bool,
    to_stdout: bool,
    excludes: Vec<String>,
}

fn excluded(o: &Opts, name: &str) -> bool {
    let n: Vec<char> = name.chars().collect();
    let b: Vec<char> = fs::basename(name).chars().collect();
    o.excludes.iter().any(|e| {
        let p: Vec<char> = e.chars().collect();
        glob(&p, &n) || glob(&p, &b)
    })
}

fn add(path: &str, o: &Opts, out: &mut Vec<u8>, err: &mut bool) {
    if excluded(o, path) {
        return;
    }
    let st = match fs::lstat(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("tar: {path}: {e}");
            *err = true;
            return;
        }
    };
    use abi::mode::*;
    let name = path.trim_start_matches("./").trim_start_matches('/');
    let mut e = Entry {
        name: String::from(name),
        mode: st.mode,
        uid: st.uid,
        gid: st.gid,
        size: 0,
        mtime: st.mtime,
        kind: b'0',
        link: String::new(),
    };
    if o.verbose {
        eprintln!("{name}");
    }
    match st.mode & S_IFMT {
        S_IFDIR => {
            e.kind = b'5';
            if !e.name.ends_with('/') {
                e.name.push('/');
            }
            for b in header(&e) {
                out.extend(b);
            }
            let mut ents: Vec<String> = fs::read_dir(path)
                .unwrap_or_default()
                .into_iter()
                .map(|d| d.name)
                .filter(|n| n != "." && n != "..")
                .collect();
            ents.sort();
            for n in ents {
                add(&fs::join(path, &n), o, out, err);
            }
        }
        S_IFLNK => {
            e.kind = b'2';
            e.link = fs::read_link(path).unwrap_or_default();
            for b in header(&e) {
                out.extend(b);
            }
        }
        S_IFREG => {
            let data = match fs::read(path) {
                Ok(d) => d,
                Err(err2) => {
                    eprintln!("tar: {path}: {err2}");
                    *err = true;
                    return;
                }
            };
            e.size = data.len() as u64;
            for b in header(&e) {
                out.extend(b);
            }
            out.extend(&data);
            out.resize(out.len().div_ceil(BLOCK) * BLOCK, 0);
        }
        _ => eprintln!("tar: {path}: skipping special file"),
    }
}

fn mkdirs(p: &str) {
    let mut cur = String::new();
    for c in p.split('/').filter(|c| !c.is_empty()) {
        if !cur.is_empty() || p.starts_with('/') {
            cur.push('/');
        }
        cur.push_str(c);
        if !fs::is_dir(&cur) {
            let _ = fs::mkdir(&cur, 0o755);
        }
    }
}

fn read_archive(data: &[u8], list: bool, o: &Opts, members: &[String], out: &mut Out) -> i32 {
    let mut pos = 0;
    let mut long_name: Option<String> = None;
    let mut st = 0;
    while pos + BLOCK <= data.len() {
        let h = &data[pos..pos + BLOCK];
        if h.iter().all(|&b| b == 0) {
            break;
        }
        let stored: u32 = octal(&h[148..156]) as u32;
        let sum: u32 = h
            .iter()
            .enumerate()
            .map(|(i, &b)| {
                if (148..156).contains(&i) {
                    32
                } else {
                    b as u32
                }
            })
            .sum();
        if stored != sum {
            eprintln!("tar: corrupt header at offset {pos}");
            return 2;
        }
        let size = octal(&h[124..136]) as usize;
        let kind = h[156];
        let mut name = cstr(&h[0..100]);
        let prefix = cstr(&h[345..500]);
        if &h[257..262] == b"ustar" && !prefix.is_empty() {
            name = format!("{prefix}/{name}");
        }
        if let Some(l) = long_name.take() {
            name = l;
        }
        let body_start = pos + BLOCK;
        let body = &data[body_start..(body_start + size).min(data.len())];
        pos = body_start + size.div_ceil(BLOCK) * BLOCK;
        if kind == b'L' {
            long_name = Some(cstr(body));
            continue;
        }
        if kind == b'x' || kind == b'g' {
            continue; // pax headers ignored
        }
        if !members.is_empty()
            && !members
                .iter()
                .any(|m| name == *m || name.starts_with(&format!("{}/", m.trim_end_matches('/'))))
        {
            continue;
        }
        if excluded(o, &name) {
            continue;
        }
        let mode = octal(&h[100..108]) as u32;
        let mtime = octal(&h[136..148]) as i64;
        let link = cstr(&h[157..257]);
        if list {
            if o.verbose {
                let t = match kind {
                    b'5' => abi::mode::S_IFDIR,
                    b'2' => abi::mode::S_IFLNK,
                    _ => abi::mode::S_IFREG,
                };
                let (y, mo, d, hh, mi, _, _) = ulib::time::civil(mtime);
                let owner = format!("{}/{}", cstr(&h[265..297]), cstr(&h[297..329]));
                let mut l = format!(
                    "{} {owner:<12} {size:>8} {y}-{mo:02}-{d:02} {hh:02}:{mi:02} {name}",
                    fs::mode_string(t | mode)
                );
                if kind == b'2' {
                    l.push_str(&format!(" -> {link}"));
                }
                out.line(&l);
            } else {
                out.line(&name);
            }
            continue;
        }
        if o.verbose && !o.to_stdout {
            out.line(&name);
        }
        let path = name.trim_start_matches('/');
        if path.split('/').any(|c| c == "..") {
            eprintln!("tar: {name}: refusing to extract a path containing '..'");
            st = 2;
            continue;
        }
        match kind {
            b'5' => {
                mkdirs(path);
                let _ = fs::chmod(path, mode);
            }
            b'2' => {
                if o.to_stdout {
                    continue;
                }
                mkdirs(fs::dirname(path));
                let _ = fs::remove_file(path);
                if let Err(e) = fs::symlink(&link, path) {
                    eprintln!("tar: {path}: {e}");
                    st = 2;
                }
            }
            b'1' => {
                mkdirs(fs::dirname(path));
                let _ = fs::remove_file(path);
                if let Err(e) = fs::hard_link(&link, path) {
                    eprintln!("tar: {path}: {e}");
                    st = 2;
                }
            }
            _ => {
                if o.to_stdout {
                    out.write(body);
                    continue;
                }
                if path.contains('/') {
                    mkdirs(fs::dirname(path));
                }
                if let Err(e) = fs::write(path, body) {
                    eprintln!("tar: {path}: {e}");
                    st = 2;
                    continue;
                }
                let _ = fs::chmod(path, mode);
                let _ = sys::utimensat(abi::fcntl::AT_FDCWD, &fs::cstr(path), Some(mtime));
            }
        }
    }
    st
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    if args.len() < 2 {
        eprintln!("usage: tar -c|-x|-t [-vzf ARCHIVE] [-C DIR] [FILE...]");
        return 2;
    }
    let mut mode = ' ';
    let (mut verbose, mut gz, mut to_stdout) = (false, false, false);
    let mut archive: Option<String> = None;
    let mut dir: Option<String> = None;
    let mut excludes = Vec::new();
    let mut files: Vec<String> = Vec::new();
    // The first argument may be a bundle of letters without a dash.
    let mut rest: Vec<String> = args[1..].to_vec();
    if !rest[0].starts_with('-') {
        rest[0] = format!("-{}", rest[0]);
    }
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i].clone();
        if let Some(p) = a.strip_prefix("--exclude=") {
            excludes.push(String::from(p));
        } else if a == "--exclude" {
            i += 1;
            excludes.extend(rest.get(i).cloned());
        } else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            let chars: Vec<char> = a[1..].chars().collect();
            for (k, c) in chars.iter().enumerate() {
                match c {
                    'c' | 'x' | 't' | 'r' => mode = *c,
                    'v' => verbose = true,
                    'z' => gz = true,
                    'O' => to_stdout = true,
                    'p' | 'o' => {}
                    'f' | 'C' => {
                        let v: String = chars[k + 1..].iter().collect();
                        let v = if v.is_empty() {
                            i += 1;
                            rest.get(i).cloned().unwrap_or_default()
                        } else {
                            v
                        };
                        if *c == 'f' {
                            archive = Some(v);
                        } else {
                            dir = Some(v);
                        }
                        break;
                    }
                    _ => {
                        eprintln!("tar: unknown option -{c}");
                        return 2;
                    }
                }
            }
        } else {
            files.push(a);
        }
        i += 1;
    }
    let o = Opts {
        verbose,
        to_stdout,
        excludes,
    };
    let archive = archive.unwrap_or_else(|| String::from("-"));
    if archive.ends_with(".tgz") || archive.ends_with(".gz") {
        gz = true;
    }
    let cwd = fs::getcwd().unwrap_or_else(|_| String::from("/"));
    let abs_archive = if archive == "-" || archive.starts_with('/') {
        archive.clone()
    } else {
        fs::join(&cwd, &archive)
    };
    match mode {
        'c' | 'r' => {
            if files.is_empty() {
                eprintln!("tar: refusing to create an empty archive");
                return 2;
            }
            let mut existing = Vec::new();
            if mode == 'r' {
                if let Ok(d) = fs::read(&abs_archive) {
                    let d = if gz {
                        textkit::deflate::gunzip(&d).unwrap_or_default()
                    } else {
                        d
                    };
                    // Drop the two zero blocks at the end.
                    let mut end = d.len();
                    while end >= BLOCK && d[end - BLOCK..end].iter().all(|&b| b == 0) {
                        end -= BLOCK;
                    }
                    existing = d[..end].to_vec();
                }
            }
            if let Some(d) = &dir {
                if let Err(e) = fs::chdir(d) {
                    eprintln!("tar: {d}: {e}");
                    return 2;
                }
            }
            let mut out = existing;
            let mut err = false;
            for f in &files {
                add(f, &o, &mut out, &mut err);
            }
            out.extend(vec![0u8; 2 * BLOCK]);
            out.resize(out.len().div_ceil(10240) * 10240, 0);
            let data = if gz {
                textkit::deflate::gzip(&out, 6, None, ulib::time::now() as u32)
            } else {
                out
            };
            let r = if archive == "-" {
                io::write_all(1, &data)
            } else {
                fs::write(&abs_archive, &data)
            };
            if let Err(e) = r {
                eprintln!("tar: {archive}: {e}");
                return 2;
            }
            if err {
                2
            } else {
                0
            }
        }
        'x' | 't' => {
            let raw = match apps::read_input(&abs_archive) {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("tar: {archive}: {e}");
                    return 2;
                }
            };
            let data = if gz || raw.starts_with(&[0x1f, 0x8b]) {
                match textkit::deflate::gunzip(&raw) {
                    Ok(d) => d,
                    Err(e) => {
                        eprintln!("tar: {archive}: {e}");
                        return 2;
                    }
                }
            } else {
                raw
            };
            if let Some(d) = &dir {
                if let Err(e) = fs::chdir(d) {
                    eprintln!("tar: {d}: {e}");
                    return 2;
                }
            }
            let mut out = Out::new();
            read_archive(&data, mode == 't', &o, &files, &mut out)
        }
        _ => {
            eprintln!("tar: you must specify one of -c, -x, -t, -r");
            2
        }
    }
}
