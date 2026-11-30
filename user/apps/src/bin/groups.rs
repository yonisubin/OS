//! groups: print the groups a user belongs to.
#![no_std]
#![no_main]

use apps::users;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let names: Vec<String> = if args.len() > 1 {
        args[1..].to_vec()
    } else {
        let gs: Vec<u32> = core::iter::once(sys::getegid())
            .chain(sys::getgroups().unwrap_or_default())
            .collect();
        let mut out: Vec<String> = Vec::new();
        for g in gs {
            let n = apps::group_name(g).unwrap_or_else(|| format!("{g}"));
            if !out.contains(&n) {
                out.push(n);
            }
        }
        println!("{}", out.join(" "));
        return 0;
    };
    let mut st = 0;
    for n in &names {
        match users::by_name(n) {
            Some(u) => {
                let mut out = vec![apps::group_name(u.gid).unwrap_or_else(|| format!("{}", u.gid))];
                for g in users::groups() {
                    if g.members.contains(n) && !out.contains(&g.name) {
                        out.push(g.name);
                    }
                }
                println!("{n} : {}", out.join(" "));
            }
            None => {
                eprintln!("groups: '{n}': no such user");
                st = 1;
            }
        }
    }
    st
}
