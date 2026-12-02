//! crontab: show or change your table of scheduled commands.
//!
//! Usage: crontab [-u USER] -l | -e | -r | FILE | -
//!
//! -l lists the crontab, -e edits it with $EDITOR (default `edit`), -r
//! removes it, and FILE (or `-` for standard input) replaces it. Each line
//! is `MIN HOUR DAY MONTH WEEKDAY COMMAND`, for example
//! `*/5 * * * * date >> ~/times`, or a shortcut such as `@hourly`. Only
//! root may use -u. Lines are checked before the crontab is installed.
#![no_std]
#![no_main]

use apps::cronspec::parse_crontab;
#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

const SPOOL: &str = "/var/spool/cron";

fn install(user: &str, uid: u32, text: &str) -> Result<(), String> {
    let (_, _, errs) = parse_crontab(text, Some(user));
    if let Some((n, e)) = errs.first() {
        return Err(format!("line {n}: {e}; crontab not installed"));
    }
    let _ = fs::mkdir("/var/spool", 0o755);
    let _ = fs::mkdir(SPOOL, 0o700);
    let path = format!("{SPOOL}/{user}");
    let mut t = String::from(text);
    if !t.is_empty() && !t.ends_with('\n') {
        t.push('\n');
    }
    fs::write(&path, t.as_bytes()).map_err(|e| format!("{path}: {e}"))?;
    let _ = fs::chmod(&path, 0o600);
    let _ = fs::chown(&path, uid, 0);
    Ok(())
}

/// Runs the editor on `path` as the real (calling) user.
fn edit(path: &str, uid: u32, gid: u32) -> bool {
    let editor = String::from(env::var("VISUAL").or(env::var("EDITOR")).unwrap_or("edit"));
    match process::fork() {
        Ok(0) => {
            let _ = sys::setgid(gid);
            let _ = sys::setuid(uid);
            let e = process::execvp(&editor, &[&editor, path]);
            eprintln!("crontab: {editor}: {e}");
            process::exit(127);
        }
        Ok(pid) => process::wait(pid).is_ok_and(|s| process::status_code(s) == 0),
        Err(_) => false,
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let (opts, rest) = match getopt(args, "u:ler") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("crontab: {e}");
            return 2;
        }
    };
    let uid = sys::getuid();
    let me = user_name(uid).unwrap_or_default();
    let user = match opts.iter().find(|o| o.0 == 'u') {
        Some((_, u)) if uid == 0 => u.clone(),
        Some(_) => {
            eprintln!("crontab: only root may use -u");
            return 1;
        }
        None => me,
    };
    let Some(info) = apps::users::by_name(&user) else {
        eprintln!("crontab: no user '{user}'");
        return 1;
    };
    let path = format!("{SPOOL}/{user}");
    let has = |c: char| opts.iter().any(|o| o.0 == c);
    if has('l') {
        return match fs::read_to_string(&path) {
            Ok(t) => {
                print!("{t}");
                0
            }
            Err(_) => {
                eprintln!("no crontab for {user}");
                1
            }
        };
    }
    if has('r') {
        return match fs::remove_file(&path) {
            Ok(()) => 0,
            Err(_) => {
                eprintln!("no crontab for {user}");
                1
            }
        };
    }
    let text = if has('e') {
        let tmp = format!("/tmp/crontab.{}", sys::getpid());
        let old = fs::read_to_string(&path).unwrap_or_else(|_| {
            String::from("# MIN HOUR DAY MONTH WEEKDAY COMMAND (times are UTC)\n")
        });
        if fs::write(&tmp, old.as_bytes()).is_err() {
            eprintln!("crontab: cannot write {tmp}");
            return 1;
        }
        let _ = fs::chown(&tmp, sys::getuid(), info.gid);
        let _ = fs::chmod(&tmp, 0o600);
        let ok = edit(&tmp, sys::getuid(), sys::getgid());
        let new = fs::read_to_string(&tmp).unwrap_or_default();
        let _ = fs::remove_file(&tmp);
        if !ok {
            eprintln!("crontab: the editor failed; crontab not changed");
            return 1;
        }
        if new == old {
            eprintln!("crontab: no changes made");
            return 0;
        }
        new
    } else {
        match rest.first() {
            Some(f) => match read_input(f) {
                Ok(d) => String::from_utf8_lossy(&d).into_owned(),
                Err(e) => {
                    eprintln!("crontab: {f}: {e}");
                    return 1;
                }
            },
            None => {
                eprintln!("usage: crontab [-u user] -l | -e | -r | file | -");
                return 2;
            }
        }
    };
    match install(&user, info.uid, &text) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("crontab: {e}");
            1
        }
    }
}
