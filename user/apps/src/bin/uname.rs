//! uname: print system information.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

fn s(f: &[u8; 65]) -> String {
    let end = f.iter().position(|&b| b == 0).unwrap_or(65);
    String::from_utf8_lossy(&f[..end]).into_owned()
}

#[no_mangle]
pub fn main() -> i32 {
    let (flags, _) = parse_flags(env::args());
    let u = sys::uname().unwrap();
    if flags.contains(&'a') {
        println!(
            "{} {} {} {} {}",
            s(&u.sysname),
            s(&u.nodename),
            s(&u.release),
            s(&u.version),
            s(&u.machine)
        );
        return 0;
    }
    let mut out = Vec::new();
    if flags.is_empty() || flags.contains(&'s') {
        out.push(s(&u.sysname));
    }
    if flags.contains(&'n') {
        out.push(s(&u.nodename));
    }
    if flags.contains(&'r') {
        out.push(s(&u.release));
    }
    if flags.contains(&'v') {
        out.push(s(&u.version));
    }
    if flags.contains(&'m') {
        out.push(s(&u.machine));
    }
    println!("{}", out.join(" "));
    0
}
