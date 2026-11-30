//! wc: count lines, words, characters and bytes (-l -w -m -c -L).
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let (flags, mut files) = parse_flags(env::args());
    let all = flags.is_empty();
    let want = [
        all || flags.contains(&'l'),
        all || flags.contains(&'w'),
        flags.contains(&'m'),
        all || flags.contains(&'c'),
        flags.contains(&'L'),
    ];
    let named = !files.is_empty();
    if files.is_empty() {
        files.push(String::from("-"));
    }
    let mut rows: Vec<([usize; 5], String)> = Vec::new();
    let mut tot = [0usize; 5];
    let mut st = 0;
    for f in &files {
        let data = match read_input(f) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("wc: {f}: {e}");
                st = 1;
                continue;
            }
        };
        let lines = data.iter().filter(|&&b| b == b'\n').count();
        let words = data
            .split(|b| b.is_ascii_whitespace())
            .filter(|w| !w.is_empty())
            .count();
        let chars = String::from_utf8_lossy(&data).chars().count();
        let longest = data
            .split(|&b| b == b'\n')
            .map(|l| String::from_utf8_lossy(l).chars().count())
            .max()
            .unwrap_or(0);
        let c = [lines, words, chars, data.len(), longest];
        for i in 0..4 {
            tot[i] += c[i];
        }
        tot[4] = tot[4].max(longest);
        rows.push((c, if named { f.clone() } else { String::new() }));
    }
    if rows.len() > 1 {
        rows.push((tot, String::from("total")));
    }
    let ncols = want.iter().filter(|&&w| w).count();
    let width = if ncols == 1 && files.len() == 1 {
        0
    } else {
        let digits = format!("{}", tot.iter().max().unwrap_or(&0)).len();
        if files.iter().any(|f| f == "-") {
            digits.max(7)
        } else {
            digits
        }
    };
    for (c, name) in rows {
        let mut parts: Vec<String> = (0..5)
            .filter(|&i| want[i])
            .map(|i| format!("{:>width$}", c[i]))
            .collect();
        if !name.is_empty() {
            parts.push(name);
        }
        println!("{}", parts.join(" "));
    }
    st
}
