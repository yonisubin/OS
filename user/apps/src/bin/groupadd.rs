//! groupadd: create a group (-g GID).
#![no_std]
#![no_main]

use apps::users;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut gid: Option<u32> = None;
    let mut name = None;
    let mut i = 1;
    while i < args.len() {
        if args[i] == "-g" {
            i += 1;
            gid = args.get(i).and_then(|v| v.parse().ok());
        } else {
            name = Some(args[i].clone());
        }
        i += 1;
    }
    let Some(name) = name else {
        eprintln!("usage: groupadd [-g GID] NAME");
        return 2;
    };
    if sys::geteuid() != 0 {
        eprintln!("groupadd: Permission denied (run as root)");
        return 1;
    }
    let groups = users::groups();
    if groups.iter().any(|g| g.name == name) {
        eprintln!("groupadd: group '{name}' already exists");
        return 9;
    }
    let gid = gid.unwrap_or_else(|| {
        groups
            .iter()
            .map(|g| g.gid)
            .filter(|g| (1000..60000).contains(g))
            .max()
            .map_or(1000, |m| m + 1)
    });
    match users::update_file(
        users::GROUP,
        &name,
        Some(&format!("{name}:x:{gid}:")),
        0o644,
    ) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("groupadd: {e}");
            10
        }
    }
}
