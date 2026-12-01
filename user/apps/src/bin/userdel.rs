//! userdel: remove a user (-r also removes the home directory).
#![no_std]
#![no_main]

use apps::users;
use ulib::prelude::*;

fn remove_tree(p: &str) {
    if fs::lstat(p).is_ok_and(|s| s.mode & abi::mode::S_IFMT == abi::mode::S_IFDIR) {
        for e in fs::read_dir(p).unwrap_or_default() {
            if e.name != "." && e.name != ".." {
                remove_tree(&fs::join(p, &e.name));
            }
        }
        let _ = fs::remove_dir(p);
    } else {
        let _ = fs::remove_file(p);
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let remove_home = args.iter().any(|a| a == "-r");
    let Some(name) = args[1..].iter().find(|a| !a.starts_with('-')) else {
        eprintln!("usage: userdel [-r] NAME");
        return 2;
    };
    if sys::geteuid() != 0 {
        eprintln!("userdel: Permission denied (run as root)");
        return 1;
    }
    let Some(u) = users::by_name(name) else {
        eprintln!("userdel: user '{name}' does not exist");
        return 6;
    };
    if u.uid == 0 {
        eprintln!("userdel: refusing to remove root");
        return 1;
    }
    let _ = users::update_file(users::PASSWD, name, None, 0o644);
    let _ = users::update_file(users::SHADOW, name, None, 0o600);
    for g in users::groups() {
        if g.name == *name && g.gid == u.gid {
            let _ = users::update_file(users::GROUP, name, None, 0o644);
        } else if g.members.contains(name) {
            let m: Vec<String> = g.members.into_iter().filter(|x| x != name).collect();
            let _ = users::update_file(
                users::GROUP,
                &g.name,
                Some(&format!("{}:x:{}:{}", g.name, g.gid, m.join(","))),
                0o644,
            );
        }
    }
    if remove_home && u.home.starts_with("/home/") {
        remove_tree(&u.home);
    }
    0
}
