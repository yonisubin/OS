//! comm: compare two sorted files line by line (-1 -2 -3 hide columns).
#![no_std]
#![no_main]

use apps::Out;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let mut hide = [false; 4];
    let mut files = Vec::new();
    for a in &env::args()[1..] {
        if a.len() > 1 && a.starts_with('-') && a[1..].chars().all(|c| "123".contains(c)) {
            for c in a[1..].chars() {
                hide[c as usize - '0' as usize] = true;
            }
        } else {
            files.push(a.clone());
        }
    }
    if files.len() != 2 {
        eprintln!("usage: comm [-123] FILE1 FILE2");
        return 1;
    }
    let load = |f: &str| -> Option<Vec<String>> {
        match apps::read_input(f) {
            Ok(d) => Some(
                apps::lines(&d)
                    .iter()
                    .map(|l| String::from_utf8_lossy(l).into_owned())
                    .collect(),
            ),
            Err(e) => {
                eprintln!("comm: {f}: {e}");
                None
            }
        }
    };
    let (Some(a), Some(b)) = (load(&files[0]), load(&files[1])) else {
        return 1;
    };
    let mut out = Out::new();
    let prefix = |col: usize| -> String {
        let mut s = String::new();
        for &h in hide.iter().take(col).skip(1) {
            if !h {
                s.push('\t');
            }
        }
        s
    };
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        let col = if j >= b.len() || (i < a.len() && a[i] < b[j]) {
            i += 1;
            (1, &a[i - 1])
        } else if i >= a.len() || b[j] < a[i] {
            j += 1;
            (2, &b[j - 1])
        } else {
            i += 1;
            j += 1;
            (3, &a[i - 1])
        };
        if !hide[col.0] {
            out.line(&format!("{}{}", prefix(col.0), col.1));
        }
    }
    0
}
