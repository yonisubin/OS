//! cut: select fields (-d delim -f list) or characters (-c list).
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

fn parse_list(s: &str) -> Vec<(usize, usize)> {
    s.split(',')
        .filter_map(|r| {
            let (a, b) = r.split_once('-').unwrap_or((r, r));
            let a = if a.is_empty() { 1 } else { a.parse().ok()? };
            let b = if b.is_empty() {
                usize::MAX
            } else {
                b.parse().ok()?
            };
            Some((a, b))
        })
        .collect()
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut delim = '\t';
    let mut fields = None;
    let mut chars = None;
    let mut files = Vec::new();
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        let take = |i: &mut usize, a: &str, flag: &str| -> Option<String> {
            if a == flag {
                *i += 1;
                args.get(*i).cloned()
            } else {
                a.strip_prefix(flag).map(String::from)
            }
        };
        if a.starts_with("-d") {
            delim = take(&mut i, a, "-d")
                .and_then(|s| s.chars().next())
                .unwrap_or('\t');
        } else if a.starts_with("-f") {
            fields = take(&mut i, a, "-f").map(|s| parse_list(&s));
        } else if a.starts_with("-c") {
            chars = take(&mut i, a, "-c").map(|s| parse_list(&s));
        } else {
            files.push(a.clone());
        }
        i += 1;
    }
    let f = files.first().cloned().unwrap_or_else(|| String::from("-"));
    let data = read_input(&f).unwrap_or_default();
    let mut out = String::new();
    for line in String::from_utf8_lossy(&data).lines() {
        let sel = |n: usize, list: &[(usize, usize)]| list.iter().any(|&(a, b)| n >= a && n <= b);
        if let Some(list) = &chars {
            out.extend(
                line.chars()
                    .enumerate()
                    .filter(|(i, _)| sel(i + 1, list))
                    .map(|(_, c)| c),
            );
        } else if let Some(list) = &fields {
            let parts: Vec<&str> = line.split(delim).collect();
            let picked: Vec<&str> = parts
                .iter()
                .enumerate()
                .filter(|(i, _)| sel(i + 1, list))
                .map(|(_, p)| *p)
                .collect();
            out.push_str(&picked.join(&String::from(delim)));
        } else {
            eprintln!("cut: specify -f or -c");
            return 1;
        }
        out.push('\n');
    }
    let _ = io::write_all(1, out.as_bytes());
    0
}
