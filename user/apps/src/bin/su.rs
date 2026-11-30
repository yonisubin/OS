//! su: run a shell (or a command with -c) as another user. Rux32 has no
//! passwords: only root may switch users.

#![no_std]
#![no_main]

use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut user = "root";
    let mut cmd: Option<&str> = None;
    let mut i = 1;
    while i < args.len() {
        if args[i] == "-c" && i + 1 < args.len() {
            cmd = Some(&args[i + 1]);
            i += 2;
        } else {
            user = &args[i];
            i += 1;
        }
    }
    let passwd = fs::read_to_string("/etc/passwd").unwrap_or_default();
    let Some(entry) = passwd
        .lines()
        .map(|l| l.split(':').collect::<Vec<_>>())
        .find(|f| f.len() >= 7 && f[0] == user)
    else {
        eprintln!("su: unknown user {user}");
        return 1;
    };
    let uid: u32 = entry[2].parse().unwrap_or(65534);
    let gid: u32 = entry[3].parse().unwrap_or(65534);
    if let Err(e) = sys::setgid(gid).and_then(|_| sys::setuid(uid)) {
        eprintln!("su: {e}");
        return 1;
    }
    env::set_var("HOME", entry[5]);
    env::set_var("USER", user);
    let _ = fs::chdir(entry[5]);
    let e = match cmd {
        Some(c) => process::exec(entry[6], &[entry[6], "-c", c]),
        None => process::exec(entry[6], &["-sh"]),
    };
    eprintln!("su: {}: {e}", entry[6]);
    1
}
