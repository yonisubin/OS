//! su: run a shell (or a command with -c) as another user, by default
//! root. Asks for the target user's password unless run by root.
//! `su -` / `su -l` starts a login shell in the user's home directory.
#![no_std]
#![no_main]

use apps::users;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut name = String::from("root");
    let mut cmd: Option<String> = None;
    let mut login = false;
    let mut shell: Option<String> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "-" | "-l" | "--login" => login = true,
            "-c" | "--command" => {
                i += 1;
                cmd = args.get(i).cloned();
            }
            "-s" | "--shell" => {
                i += 1;
                shell = args.get(i).cloned();
            }
            a => name = String::from(a),
        }
        i += 1;
    }
    let Some(u) = users::by_name(&name) else {
        eprintln!("su: user {name} does not exist");
        return 1;
    };
    if sys::getuid() != 0 {
        let pw = users::read_password("Password: ").unwrap_or_default();
        if !users::check_password(&name, &pw) {
            let _ = ulib::time::sleep_ms(1000);
            eprintln!("su: Authentication failure");
            return 1;
        }
    }
    if let Err(e) = users::become_user(&u) {
        eprintln!("su: cannot switch user: {e}");
        return 1;
    }
    let sh = shell.unwrap_or_else(|| u.shell.clone());
    env::set_var("HOME", &u.home);
    env::set_var("USER", &u.name);
    env::set_var("LOGNAME", &u.name);
    if login {
        let _ = fs::chdir(&u.home);
    }
    let argv0 = if login {
        format!("-{}", fs::basename(&sh))
    } else {
        String::from(fs::basename(&sh))
    };
    let e = match &cmd {
        Some(c) => process::exec(&sh, &[&argv0, "-c", c]),
        None => process::exec(&sh, &[&argv0]),
    };
    eprintln!("su: {sh}: {e}");
    1
}
