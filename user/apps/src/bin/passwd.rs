//! passwd: change a password. Users change their own (the current one is
//! required); root may set anyone's. `-d` removes, `-l`/`-u` lock and
//! unlock (root only), `-S` shows status.
#![no_std]
#![no_main]

use apps::users;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let uid = sys::getuid();
    let me = users::by_uid(uid).map(|u| u.name).unwrap_or_default();
    let mut action = ' ';
    let mut name = me.clone();
    for a in &args[1..] {
        match a.as_str() {
            "-d" | "-l" | "-u" | "-S" => action = a.chars().nth(1).unwrap(),
            _ => name = a.clone(),
        }
    }
    if users::by_name(&name).is_none() {
        eprintln!("passwd: user '{name}' does not exist");
        return 1;
    }
    if name != me && uid != 0 {
        eprintln!("passwd: you may not view or modify password information for {name}");
        return 1;
    }
    let hash = users::shadow_hash(&name).unwrap_or_default();
    match action {
        'S' => {
            let st = if hash.starts_with('!') || hash.starts_with('*') {
                "L"
            } else if hash.is_empty() {
                "NP"
            } else {
                "P"
            };
            println!("{name} {st}");
            return 0;
        }
        'd' | 'l' | 'u' => {
            if uid != 0 {
                eprintln!("passwd: only root can do that");
                return 1;
            }
            let new_hash = match action {
                'd' => String::new(),
                'l' if !hash.starts_with('!') => format!("!{hash}"),
                'u' => String::from(hash.trim_start_matches('!')),
                _ => hash.clone(),
            };
            let text = fs::read_to_string(users::SHADOW).unwrap_or_default();
            let line = text
                .lines()
                .find(|l| l.split(':').next() == Some(name.as_str()))
                .map(|l| {
                    let f: Vec<&str> = l.splitn(3, ':').collect();
                    format!(
                        "{name}:{new_hash}:{}",
                        f.get(2).copied().unwrap_or("0:0:99999:7:::")
                    )
                })
                .unwrap_or_else(|| format!("{name}:{new_hash}:0:0:99999:7:::"));
            return match users::update_file(users::SHADOW, &name, Some(&line), 0o600) {
                Ok(()) => {
                    println!("passwd: password changed.");
                    0
                }
                Err(e) => {
                    eprintln!("passwd: {e}");
                    1
                }
            };
        }
        _ => {}
    }
    println!("Changing password for {name}.");
    if uid != 0 && !hash.is_empty() {
        let cur = users::read_password("Current password: ").unwrap_or_default();
        if !users::check_password(&name, &cur) {
            let _ = ulib::time::sleep_ms(1000);
            eprintln!("passwd: Authentication token manipulation error");
            return 1;
        }
    }
    let new = users::read_password("New password: ").unwrap_or_default();
    let again = users::read_password("Retype new password: ").unwrap_or_default();
    if new != again {
        eprintln!("Sorry, passwords do not match.");
        return 1;
    }
    if new.len() < 4 && uid != 0 {
        eprintln!("BAD PASSWORD: it is shorter than 4 characters");
        return 1;
    }
    match users::set_password(&name, &new) {
        Ok(()) => {
            println!("passwd: password updated successfully");
            0
        }
        Err(e) => {
            eprintln!("passwd: {e}");
            1
        }
    }
}
