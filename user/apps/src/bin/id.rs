//! id: print user and group ids (-u, -g, -G, -n names, -r real ids).
#![no_std]
#![no_main]

use apps::users;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut flags = String::new();
    let mut target: Option<String> = None;
    for a in &args[1..] {
        if let Some(f) = a.strip_prefix('-') {
            flags.push_str(f);
        } else {
            target = Some(a.clone());
        }
    }
    let (uid, gid, euid, egid, groups) = match &target {
        Some(n) => match users::by_name(n) {
            Some(u) => (u.uid, u.gid, u.uid, u.gid, users::supplementary(n)),
            None => {
                eprintln!("id: '{n}': no such user");
                return 1;
            }
        },
        None => (
            sys::getuid(),
            sys::getgid(),
            sys::geteuid(),
            sys::getegid(),
            sys::getgroups().unwrap_or_default(),
        ),
    };
    let real = flags.contains('r');
    let (u, g) = if real { (uid, gid) } else { (euid, egid) };
    let uname = |id: u32| apps::user_name(id).unwrap_or_else(|| format!("{id}"));
    let gname = |id: u32| apps::group_name(id).unwrap_or_else(|| format!("{id}"));
    let names = flags.contains('n');
    if flags.contains('u') {
        println!("{}", if names { uname(u) } else { format!("{u}") });
        return 0;
    }
    if flags.contains('g') {
        println!("{}", if names { gname(g) } else { format!("{g}") });
        return 0;
    }
    let mut all: Vec<u32> = vec![egid];
    for x in &groups {
        if !all.contains(x) {
            all.push(*x);
        }
    }
    if flags.contains('G') {
        let v: Vec<String> = all
            .iter()
            .map(|&x| if names { gname(x) } else { format!("{x}") })
            .collect();
        println!("{}", v.join(" "));
        return 0;
    }
    let mut s = format!("uid={uid}({}) gid={gid}({})", uname(uid), gname(gid));
    if euid != uid {
        s.push_str(&format!(" euid={euid}({})", uname(euid)));
    }
    if egid != gid {
        s.push_str(&format!(" egid={egid}({})", gname(egid)));
    }
    let v: Vec<String> = all.iter().map(|&x| format!("{x}({})", gname(x))).collect();
    s.push_str(&format!(" groups={}", v.join(",")));
    println!("{s}");
    0
}
