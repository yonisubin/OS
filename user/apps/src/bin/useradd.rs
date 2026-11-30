//! useradd: create a user (-m create home, -d HOME, -s SHELL, -u UID,
//! -g GROUP, -G GROUP,... supplementary, -c COMMENT). The account has no
//! usable password until `passwd NAME` sets one.
#![no_std]
#![no_main]

use apps::{getopt, users};
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let (opts, rest) = match getopt(env::args(), "md:s:u:g:G:c:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("useradd: {e}");
            return 2;
        }
    };
    let get = |c| {
        opts.iter()
            .rev()
            .find(|(o, _)| *o == c)
            .map(|(_, v)| v.clone())
    };
    let Some(name) = rest.first().cloned() else {
        eprintln!("usage: useradd [-m] [-s SHELL] [-G GROUPS] NAME");
        return 2;
    };
    if sys::geteuid() != 0 {
        eprintln!("useradd: Permission denied (run as root)");
        return 1;
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
        || name.is_empty()
    {
        eprintln!("useradd: invalid user name '{name}'");
        return 3;
    }
    if users::by_name(&name).is_some() {
        eprintln!("useradd: user '{name}' already exists");
        return 9;
    }
    let all = users::users();
    let uid: u32 = get('u').and_then(|v| v.parse().ok()).unwrap_or_else(|| {
        all.iter()
            .map(|u| u.uid)
            .filter(|u| (1000..60000).contains(u))
            .max()
            .map_or(1000, |m| m + 1)
    });
    let groups = users::groups();
    let gid = match get('g') {
        Some(g) => match g
            .parse::<u32>()
            .ok()
            .or_else(|| groups.iter().find(|x| x.name == g).map(|x| x.gid))
        {
            Some(id) => id,
            None => {
                eprintln!("useradd: group '{g}' does not exist");
                return 6;
            }
        },
        None => {
            // A personal group with the same name.
            let gid = if groups.iter().any(|g| g.gid == uid) {
                groups.iter().map(|g| g.gid).max().unwrap_or(1000) + 1
            } else {
                uid
            };
            if let Err(e) = users::update_file(
                users::GROUP,
                &name,
                Some(&format!("{name}:x:{gid}:")),
                0o644,
            ) {
                eprintln!("useradd: {e}");
                return 10;
            }
            gid
        }
    };
    let home = get('d').unwrap_or_else(|| format!("/home/{name}"));
    let shell = get('s').unwrap_or_else(|| String::from("/bin/sh"));
    let gecos = get('c').unwrap_or_default();
    let line = format!("{name}:x:{uid}:{gid}:{gecos}:{home}:{shell}");
    if let Err(e) = users::update_file(users::PASSWD, &name, Some(&line), 0o644) {
        eprintln!("useradd: {e}");
        return 10;
    }
    let shadow = format!("{name}:!:{}:0:99999:7:::", ulib::time::now() / 86400);
    if let Err(e) = users::update_file(users::SHADOW, &name, Some(&shadow), 0o600) {
        eprintln!("useradd: {e}");
        return 10;
    }
    if let Some(list) = get('G') {
        for g in list.split(',').filter(|g| !g.is_empty()) {
            match users::groups().into_iter().find(|x| x.name == g) {
                Some(mut grp) => {
                    if !grp.members.contains(&name) {
                        grp.members.push(name.clone());
                    }
                    let l = format!("{}:x:{}:{}", grp.name, grp.gid, grp.members.join(","));
                    let _ = users::update_file(users::GROUP, g, Some(&l), 0o644);
                }
                None => eprintln!("useradd: group '{g}' does not exist"),
            }
        }
    }
    if opts.iter().any(|(o, _)| *o == 'm') {
        let _ = fs::mkdir("/home", 0o755);
        if let Err(e) = fs::mkdir(&home, 0o755) {
            eprintln!("useradd: cannot create {home}: {e}");
        }
        if let Ok(p) = fs::read("/etc/skel/.profile") {
            let _ = fs::write(&fs::join(&home, ".profile"), &p);
            let _ = fs::chown(&fs::join(&home, ".profile"), uid, gid);
        }
        let _ = fs::chown(&home, uid, gid);
    }
    0
}
