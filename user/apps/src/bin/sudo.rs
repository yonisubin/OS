//! sudo: run a command as root (or -u USER). Allowed for root and for
//! members of the `wheel` group, after entering their own password.
//! A successful authentication is remembered for 5 minutes.
#![no_std]
#![no_main]

use apps::users;
use ulib::prelude::*;

const STAMP_DIR: &str = "/var/run/sudo";

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut target = String::from("root");
    let mut i = 1;
    let mut login = false;
    while i < args.len() && args[i].starts_with('-') {
        match args[i].as_str() {
            "-u" => {
                i += 1;
                target = args.get(i).cloned().unwrap_or_default();
            }
            "-i" | "-s" => login = true,
            "-k" => {
                let me = sys::getuid();
                let _ = fs::remove_file(&format!("{STAMP_DIR}/{me}"));
                return 0;
            }
            "--" => {
                i += 1;
                break;
            }
            a => {
                eprintln!("sudo: unknown option {a}");
                return 1;
            }
        }
        i += 1;
    }
    let uid = sys::getuid();
    let me = users::by_uid(uid)
        .map(|u| u.name)
        .unwrap_or_else(|| format!("{uid}"));
    if uid != 0 {
        let wheel = users::groups().into_iter().find(|g| g.name == "wheel");
        let allowed = wheel.is_some_and(|g| {
            g.members.contains(&me) || sys::getgroups().unwrap_or_default().contains(&g.gid)
        });
        if !allowed {
            eprintln!(
                "{me} is not in the sudoers file (group wheel). This incident will be reported."
            );
            return 1;
        }
        let stamp = format!("{STAMP_DIR}/{uid}");
        let fresh = fs::stat(&stamp).is_ok_and(|s| ulib::time::now() - s.mtime < 300);
        if !fresh {
            let mut ok = false;
            for _ in 0..3 {
                let pw = users::read_password(&format!("[sudo] password for {me}: "))
                    .unwrap_or_default();
                if users::check_password(&me, &pw) {
                    ok = true;
                    break;
                }
                eprintln!("Sorry, try again.");
            }
            if !ok {
                eprintln!("sudo: 3 incorrect password attempts");
                return 1;
            }
            let _ = fs::mkdir("/var/run", 0o755);
            let _ = fs::mkdir(STAMP_DIR, 0o700);
            let _ = fs::write(&stamp, b"");
            let _ = sys::utimensat(abi::fcntl::AT_FDCWD, &fs::cstr(&stamp), None);
        }
    }
    let Some(u) = users::by_name(&target) else {
        eprintln!("sudo: unknown user {target}");
        return 1;
    };
    if let Err(e) = users::become_user(&u) {
        eprintln!("sudo: {e}");
        return 1;
    }
    env::set_var("SUDO_USER", &me);
    env::set_var("HOME", &u.home);
    env::set_var("USER", &u.name);
    if login || i >= args.len() {
        let _ = fs::chdir(&u.home);
        let e = process::exec(&u.shell, &["-sh"]);
        eprintln!("sudo: {}: {e}", u.shell);
        return 1;
    }
    let rest: Vec<&str> = args[i..].iter().map(|s| s.as_str()).collect();
    let e = process::execvp(rest[0], &rest);
    eprintln!("sudo: {}: {e}", rest[0]);
    1
}
