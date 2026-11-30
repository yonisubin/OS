//! mount: list or mount file systems.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    if args.len() == 1 {
        match fs::read_to_string("/proc/mounts") {
            Ok(m) => print!("{m}"),
            Err(e) => {
                eprintln!("mount: /proc/mounts: {e}");
                return 1;
            }
        }
        return 0;
    }
    let mut ty = String::from("ext2");
    let mut ops = Vec::new();
    let mut i = 1;
    while i < args.len() {
        if args[i] == "-t" && i + 1 < args.len() {
            ty = args[i + 1].clone();
            i += 2;
        } else {
            ops.push(args[i].clone());
            i += 1;
        }
    }
    if ops.len() != 2 {
        eprintln!("usage: mount [-t type] source dir");
        return 1;
    }
    match sys::mount(&fs::cstr(&ops[0]), &fs::cstr(&ops[1]), &fs::cstr(&ty), 0) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("mount: {}: {e}", ops[1]);
            1
        }
    }
}
