//! cmp: compare two files byte by byte (-s silent, -l list differences).
#![no_std]
#![no_main]

use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let mut silent = false;
    let mut list = false;
    let mut files = Vec::new();
    for a in &env::args()[1..] {
        match a.as_str() {
            "-s" | "--quiet" | "--silent" => silent = true,
            "-l" => list = true,
            _ => files.push(a.clone()),
        }
    }
    if files.len() != 2 {
        eprintln!("usage: cmp [-ls] FILE1 FILE2");
        return 2;
    }
    let (a, b) = match (apps::read_input(&files[0]), apps::read_input(&files[1])) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) => {
            eprintln!("cmp: {}: {e}", files[0]);
            return 2;
        }
        (_, Err(e)) => {
            eprintln!("cmp: {}: {e}", files[1]);
            return 2;
        }
    };
    let mut line = 1;
    let mut differ = false;
    for i in 0..a.len().min(b.len()) {
        if a[i] != b[i] {
            differ = true;
            if silent {
                return 1;
            }
            if list {
                println!("{} {:o} {:o}", i + 1, a[i], b[i]);
            } else {
                println!(
                    "{} {} differ: byte {}, line {line}",
                    files[0],
                    files[1],
                    i + 1
                );
                return 1;
            }
        }
        if a[i] == b'\n' {
            line += 1;
        }
    }
    if a.len() != b.len() {
        if !silent {
            let short = if a.len() < b.len() {
                &files[0]
            } else {
                &files[1]
            };
            eprintln!("cmp: EOF on {short} after byte {}", a.len().min(b.len()));
        }
        return 1;
    }
    differ as i32
}
