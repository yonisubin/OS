//! login: sign in on the console. Prompts for a user name and password
//! (checked against /etc/shadow), then starts the user's shell as a login
//! shell in their home directory. `login -f NAME` skips authentication
//! (only for root, e.g. init's automatic login).
#![no_std]
#![no_main]

use apps::users;
use ulib::prelude::*;

fn start_session(u: &users::User) -> ! {
    users::record_login(&u.name);
    // Create (or hand over) the home directory on first login.
    if u.uid != 0 && u.home.starts_with("/home/") {
        let _ = fs::mkdir("/home", 0o755);
        if !fs::is_dir(&u.home) {
            let _ = fs::mkdir(&u.home, 0o755);
            if let Ok(p) = fs::read("/etc/skel/.profile") {
                let f = fs::join(&u.home, ".profile");
                let _ = fs::write(&f, &p);
                let _ = fs::chown(&f, u.uid, u.gid);
            }
        }
        if fs::stat(&u.home).is_ok_and(|s| s.uid == 0) {
            let _ = fs::chown(&u.home, u.uid, u.gid);
        }
    }
    if let Err(e) = users::become_user(u) {
        eprintln!("login: cannot switch to {}: {e}", u.name);
        process::exit(1);
    }
    let home = if fs::is_dir(&u.home) {
        u.home.as_str()
    } else {
        "/"
    };
    let _ = fs::chdir(home);
    env::set_var("HOME", home);
    env::set_var("USER", &u.name);
    env::set_var("LOGNAME", &u.name);
    env::set_var("SHELL", &u.shell);
    let argv0 = format!("-{}", fs::basename(&u.shell));
    let e = process::exec(&u.shell, &[&argv0]);
    eprintln!("login: {}: {e}", u.shell);
    process::exit(1);
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    if args.get(1).is_some_and(|a| a == "-f") {
        let Some(name) = args.get(2) else {
            eprintln!("usage: login -f NAME");
            return 1;
        };
        if sys::geteuid() != 0 {
            eprintln!("login: -f is only allowed for root");
            return 1;
        }
        match users::by_name(name) {
            Some(u) => start_session(&u),
            None => {
                eprintln!("login: unknown user {name}");
                return 1;
            }
        }
    }
    let host = sys::uname()
        .map(|u| {
            let end = u.nodename.iter().position(|&b| b == 0).unwrap_or(65);
            String::from_utf8_lossy(&u.nodename[..end]).into_owned()
        })
        .unwrap_or_else(|_| String::from("rux32"));
    if let Ok(issue) = fs::read_to_string("/etc/issue") {
        print!("{issue}");
    }
    for attempt in 0..3 {
        print!("{host} login: ");
        let mut name = Vec::new();
        let mut b = [0u8; 1];
        loop {
            match sys::read(0, &mut b) {
                Ok(1) if b[0] == b'\n' => break,
                Ok(1) => name.push(b[0]),
                _ => return 1,
            }
        }
        let name = String::from_utf8_lossy(&name).trim().to_string();
        if name.is_empty() {
            continue;
        }
        let user = users::by_name(&name);
        let needs_password = users::shadow_hash(&name).is_none_or(|h| !h.is_empty());
        let password = if needs_password {
            users::read_password("Password: ").unwrap_or_default()
        } else {
            String::new()
        };
        match user {
            Some(u) if users::check_password(&name, &password) => start_session(&u),
            _ => {
                let _ = ulib::time::sleep_ms(500 * (attempt + 1));
                println!("Login incorrect");
            }
        }
    }
    1
}
