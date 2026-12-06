//! User and group database: /etc/passwd, /etc/group, /etc/shadow.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use ulib::{fs, sys, term};

pub const PASSWD: &str = "/etc/passwd";
pub const GROUP: &str = "/etc/group";
pub const SHADOW: &str = "/etc/shadow";

#[derive(Clone, Debug)]
pub struct User {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub gecos: String,
    pub home: String,
    pub shell: String,
}

#[derive(Clone, Debug)]
pub struct Group {
    pub name: String,
    pub gid: u32,
    pub members: Vec<String>,
}

pub fn users() -> Vec<User> {
    fs::read_to_string(PASSWD)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            if f.len() < 7 {
                return None;
            }
            Some(User {
                name: String::from(f[0]),
                uid: f[2].parse().ok()?,
                gid: f[3].parse().ok()?,
                gecos: String::from(f[4]),
                home: String::from(f[5]),
                shell: String::from(f[6]),
            })
        })
        .collect()
}

pub fn groups() -> Vec<Group> {
    fs::read_to_string(GROUP)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            if f.len() < 3 {
                return None;
            }
            Some(Group {
                name: String::from(f[0]),
                gid: f[2].parse().ok()?,
                members: f.get(3).map_or(Vec::new(), |m| {
                    m.split(',')
                        .filter(|x| !x.is_empty())
                        .map(String::from)
                        .collect()
                }),
            })
        })
        .collect()
}

pub fn by_name(name: &str) -> Option<User> {
    users().into_iter().find(|u| u.name == name)
}

pub fn by_uid(uid: u32) -> Option<User> {
    users().into_iter().find(|u| u.uid == uid)
}

/// Supplementary group ids of a user (groups listing them as members).
pub fn supplementary(name: &str) -> Vec<u32> {
    groups()
        .into_iter()
        .filter(|g| g.members.iter().any(|m| m == name))
        .map(|g| g.gid)
        .collect()
}

/// The stored hash of a user from /etc/shadow (`None` if unreadable).
pub fn shadow_hash(name: &str) -> Option<String> {
    let text = fs::read_to_string(SHADOW).ok()?;
    text.lines().find_map(|l| {
        let mut f = l.split(':');
        (f.next() == Some(name)).then(|| String::from(f.next().unwrap_or("")))
    })
}

/// Checks a password. An empty stored hash means no password; `!` or
/// `*` locks the account.
pub fn check_password(name: &str, password: &str) -> bool {
    match shadow_hash(name) {
        Some(h) if h.is_empty() => true,
        Some(h) if h.starts_with('!') || h.starts_with('*') => false,
        Some(h) => textkit::crypt::verify(password, &h),
        None => false,
    }
}

pub fn hash_password(password: &str) -> String {
    let mut r = [0u8; 16];
    let _ = sys::getrandom(&mut r);
    let salt = textkit::crypt::make_salt(&r);
    textkit::crypt::sha256_crypt(password, &salt, 1000)
}

/// Rewrites one colon-separated file, replacing (`Some`) or removing
/// (`None`) the line whose first field is `key`, or appending it.
pub fn update_file(path: &str, key: &str, line: Option<&str>, mode: u32) -> Result<(), String> {
    let text = fs::read_to_string(path).unwrap_or_default();
    let mut out = String::new();
    let mut done = false;
    for l in text.lines() {
        if l.split(':').next() == Some(key) {
            if let Some(n) = line {
                if !done {
                    out.push_str(n);
                    out.push('\n');
                }
            }
            done = true;
        } else {
            out.push_str(l);
            out.push('\n');
        }
    }
    if !done {
        if let Some(n) = line {
            out.push_str(n);
            out.push('\n');
        }
    }
    let tmp = format!("{path}.new");
    fs::write(&tmp, out.as_bytes()).map_err(|e| format!("{tmp}: {e}"))?;
    let _ = fs::chmod(&tmp, mode);
    fs::rename(&tmp, path).map_err(|e| format!("{path}: {e}"))
}

pub fn set_password(name: &str, password: &str) -> Result<(), String> {
    let text = fs::read_to_string(SHADOW).unwrap_or_default();
    let rest = text
        .lines()
        .find(|l| l.split(':').next() == Some(name))
        .map(|l| {
            let f: Vec<&str> = l.splitn(3, ':').collect();
            String::from(f.get(2).copied().unwrap_or("0:0:99999:7:::"))
        })
        .unwrap_or_else(|| String::from("0:0:99999:7:::"));
    let days = ulib::time::now() / 86400;
    let rest = match rest.split_once(':') {
        Some((_, tail)) => format!("{days}:{tail}"),
        None => format!("{days}:0:99999:7:::"),
    };
    let line = format!("{name}:{}:{rest}", hash_password(password));
    update_file(SHADOW, name, Some(&line), 0o600)
}

/// Reads a password from the terminal without echo (falls back to a
/// plain line read when standard input is not a terminal).
pub fn read_password(prompt: &str) -> Option<String> {
    let tty = fs::File::open_with("/dev/tty", abi::fcntl::O_RDWR, 0).ok();
    let fd = tty.as_ref().map_or(0, |f| f.fd());
    let _ = ulib::io::write_all(if tty.is_some() { fd } else { 2 }, prompt.as_bytes());
    let saved = term::get_attr(fd).ok();
    if let Some(mut t) = saved {
        t.lflag &= !(abi::termios::ECHO | abi::termios::ECHOE | abi::termios::ECHOK);
        let _ = term::set_attr(fd, &t);
    }
    let mut line = Vec::new();
    let mut b = [0u8; 1];
    let mut ok = false;
    while let Ok(1) = sys::read(fd, &mut b) {
        ok = true;
        if b[0] == b'\n' || b[0] == b'\r' {
            break;
        }
        line.push(b[0]);
    }
    if let Some(t) = saved {
        let _ = term::set_attr(fd, &t);
        let _ = ulib::io::write_all(fd, b"\n");
    }
    ok.then(|| String::from_utf8_lossy(&line).into_owned())
}

/// Switches the process to `u`: supplementary groups, gid, uid.
pub fn become_user(u: &User) -> Result<(), ulib::Errno> {
    let mut g = supplementary(&u.name);
    if !g.contains(&u.gid) {
        g.insert(0, u.gid);
    }
    sys::setgroups(&g)?;
    sys::setgid(u.gid)?;
    sys::setuid(u.uid)
}

/// Appends a session record to /var/run/utmp and /var/log/wtmp
/// (text lines: user tty login-time pid).
pub fn record_login(user: &str) {
    record_login_on(user, "console");
}

/// Like `record_login`, for a session on terminal `tty` (e.g. pts/0).
pub fn record_login_on(user: &str, tty: &str) {
    let line = format!("{user} {tty} {} {}\n", ulib::time::now(), sys::getpid());
    for f in ["/var/run/utmp", "/var/log/wtmp"] {
        let _ = fs::mkdir(fs::dirname(fs::dirname(f)), 0o755);
        let _ = fs::mkdir(fs::dirname(f), 0o755);
        if let Ok(h) = fs::File::append(f) {
            let _ = h.write_all(line.as_bytes());
        }
        let _ = fs::chmod(f, 0o644);
    }
}

/// Removes this process's entry from /var/run/utmp.
pub fn record_logout(pid: u32) {
    let Ok(t) = fs::read_to_string("/var/run/utmp") else {
        return;
    };
    let kept: Vec<&str> = t
        .lines()
        .filter(|l| {
            l.split_whitespace()
                .nth(3)
                .and_then(|p| p.parse::<u32>().ok())
                != Some(pid)
        })
        .collect();
    let mut s = kept.join("\n");
    if !s.is_empty() {
        s.push('\n');
    }
    let _ = fs::write("/var/run/utmp", s.as_bytes());
}
