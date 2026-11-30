//! join: join lines of two sorted files on a common field (-1 F, -2 F,
//! -j F, -t SEP, -a 1|2 unpairable lines, -v 1|2 only unpairable).
#![no_std]
#![no_main]

use apps::{getopt, Out};
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let (opts, files) = match getopt(env::args(), "1:2:j:t:a:v:i") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("join: {e}");
            return 1;
        }
    };
    if files.len() != 2 {
        eprintln!("usage: join [-t SEP] [-1 F] [-2 F] FILE1 FILE2");
        return 1;
    }
    let mut f1 = 1usize;
    let mut f2 = 1usize;
    let mut sep: Option<char> = None;
    let mut show = [false; 3];
    let mut only = [false; 3];
    for (o, v) in &opts {
        let n: usize = v.parse().unwrap_or(1);
        match o {
            '1' => f1 = n,
            '2' => f2 = n,
            'j' => {
                f1 = n;
                f2 = n;
            }
            't' => sep = v.chars().next(),
            'a' => show[n.min(2)] = true,
            'v' => only[n.min(2)] = true,
            _ => {}
        }
    }
    let split = |l: &str| -> Vec<String> {
        match sep {
            Some(c) => l.split(c).map(String::from).collect(),
            None => l.split_whitespace().map(String::from).collect(),
        }
    };
    let load = |f: &str| -> Vec<Vec<String>> {
        apps::read_input(f)
            .map(|d| {
                apps::lines(&d)
                    .iter()
                    .map(|l| split(&String::from_utf8_lossy(l)))
                    .collect()
            })
            .unwrap_or_default()
    };
    let (a, b) = (load(&files[0]), load(&files[1]));
    let osep = sep.map_or(String::from(" "), String::from);
    let key = |r: &Vec<String>, f: usize| r.get(f - 1).cloned().unwrap_or_default();
    let fmt =
        |k: &str, r: &Vec<String>, f: usize, extra: Option<(&Vec<String>, usize)>| -> String {
            let mut parts = vec![String::from(k)];
            parts.extend(
                r.iter()
                    .enumerate()
                    .filter(|(i, _)| *i != f - 1)
                    .map(|(_, s)| s.clone()),
            );
            if let Some((r2, f2)) = extra {
                parts.extend(
                    r2.iter()
                        .enumerate()
                        .filter(|(i, _)| *i != f2 - 1)
                        .map(|(_, s)| s.clone()),
                );
            }
            parts.join(&osep)
        };
    let mut out = Out::new();
    let (mut i, mut j) = (0, 0);
    let any_only = only[1] || only[2];
    while i < a.len() || j < b.len() {
        let ka = a.get(i).map(|r| key(r, f1));
        let kb = b.get(j).map(|r| key(r, f2));
        match (ka, kb) {
            (Some(x), Some(y)) if x == y => {
                let mut j2 = j;
                while j2 < b.len() && key(&b[j2], f2) == x {
                    if !any_only {
                        out.line(&fmt(&x, &a[i], f1, Some((&b[j2], f2))));
                    }
                    j2 += 1;
                }
                i += 1;
                if i >= a.len() || key(&a[i], f1) != x {
                    j = j2;
                }
            }
            (Some(x), y) if y.as_ref().is_none_or(|y| x < *y) => {
                if show[1] || only[1] {
                    out.line(&fmt(&x, &a[i], f1, None));
                }
                i += 1;
            }
            (_, Some(y)) => {
                if show[2] || only[2] {
                    out.line(&fmt(&y, &b[j], f2, None));
                }
                j += 1;
            }
            _ => break,
        }
    }
    0
}
