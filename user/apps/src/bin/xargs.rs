//! xargs: build command lines from standard input. -n MAX args per
//! command, -I REPL replace, -0 NUL-separated, -d DELIM, -t trace, -r no
//! run if empty, -P is accepted (runs sequentially).
#![no_std]
#![no_main]

use apps::getopt;
use ulib::prelude::*;

fn split_input(data: &str) -> Vec<String> {
    // Whitespace separated, with ' " and \ quoting.
    let mut v = Vec::new();
    let mut cur = String::new();
    let mut have = false;
    let mut it = data.chars();
    while let Some(c) = it.next() {
        match c {
            ' ' | '\t' | '\n' => {
                if have {
                    v.push(core::mem::take(&mut cur));
                    have = false;
                }
            }
            '\'' | '"' => {
                have = true;
                for d in it.by_ref() {
                    if d == c {
                        break;
                    }
                    cur.push(d);
                }
            }
            '\\' => {
                have = true;
                if let Some(d) = it.next() {
                    cur.push(d);
                }
            }
            _ => {
                have = true;
                cur.push(c);
            }
        }
    }
    if have {
        v.push(cur);
    }
    v
}

#[no_mangle]
pub fn main() -> i32 {
    let (opts, cmd) = match getopt(env::args(), "0trxn:I:d:P:L:s:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("xargs: {e}");
            return 1;
        }
    };
    let has = |c| opts.iter().any(|(o, _)| *o == c);
    let get = |c| {
        opts.iter()
            .rev()
            .find(|(o, _)| *o == c)
            .map(|(_, v)| v.clone())
    };
    let cmd = if cmd.is_empty() {
        vec![String::from("echo")]
    } else {
        cmd
    };
    let data = io::read_to_end(0).unwrap_or_default();
    let text = String::from_utf8_lossy(&data);
    let repl = get('I');
    let items: Vec<String> = if has('0') {
        text.split('\0')
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect()
    } else if let Some(d) = get('d') {
        let d = apps::shutil::unescape(&d, false)
            .0
            .chars()
            .next()
            .unwrap_or('\n');
        text.split(d)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect()
    } else if repl.is_some() || get('L').is_some() {
        text.lines()
            .map(|l| String::from(l.trim_start()))
            .filter(|l| !l.is_empty())
            .collect()
    } else {
        split_input(&text)
    };
    if items.is_empty() && has('r') {
        return 0;
    }
    let per: usize = if repl.is_some() {
        1
    } else {
        get('n')
            .or(get('L'))
            .and_then(|v| v.parse().ok())
            .unwrap_or(5000)
            .max(1)
    };
    let mut st = 0;
    let chunks: Vec<&[String]> = if items.is_empty() {
        vec![&[][..]]
    } else {
        items.chunks(per).collect()
    };
    for chunk in chunks {
        let argv: Vec<String> = match &repl {
            Some(r) => cmd
                .iter()
                .map(|a| a.replace(r.as_str(), &chunk[0]))
                .collect(),
            None => cmd.iter().cloned().chain(chunk.iter().cloned()).collect(),
        };
        if has('t') {
            eprintln!("{}", argv.join(" "));
        }
        let refs: Vec<&str> = argv.iter().map(|s| s.as_str()).collect();
        match process::run(refs[0], &refs) {
            Ok(s) => {
                let c = process::status_code(s);
                if c == 255 {
                    return 124;
                }
                if c != 0 {
                    st = 123;
                }
            }
            Err(e) => {
                eprintln!("xargs: {}: {e}", refs[0]);
                return 127;
            }
        }
    }
    st
}
