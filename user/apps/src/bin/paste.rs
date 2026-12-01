//! paste: merge lines of files side by side (-d LIST delimiters, -s
//! serial).
#![no_std]
#![no_main]

use apps::{getopt, Out};
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let (opts, mut files) = match getopt(env::args(), "sd:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("paste: {e}");
            return 1;
        }
    };
    let delims: Vec<char> = opts
        .iter()
        .find(|(o, _)| *o == 'd')
        .map(|(_, v)| apps::shutil::unescape(v, false).0.chars().collect())
        .unwrap_or_else(|| vec!['\t']);
    let delims = if delims.is_empty() {
        vec!['\0']
    } else {
        delims
    };
    let serial = opts.iter().any(|(o, _)| *o == 's');
    if files.is_empty() {
        files.push(String::from("-"));
    }
    let mut cols: Vec<Vec<String>> = Vec::new();
    let mut stdin_cache: Option<Vec<String>> = None;
    for f in &files {
        let lines = if f == "-" {
            stdin_cache
                .get_or_insert_with(|| {
                    let d = io::read_to_end(0).unwrap_or_default();
                    apps::lines(&d)
                        .iter()
                        .map(|l| String::from_utf8_lossy(l).into_owned())
                        .collect()
                })
                .clone()
        } else {
            match fs::read(f) {
                Ok(d) => apps::lines(&d)
                    .iter()
                    .map(|l| String::from_utf8_lossy(l).into_owned())
                    .collect(),
                Err(e) => {
                    eprintln!("paste: {f}: {e}");
                    return 1;
                }
            }
        };
        cols.push(lines);
    }
    let join = |parts: &[String]| -> String {
        let mut s = String::new();
        for (i, p) in parts.iter().enumerate() {
            if i > 0 {
                let d = delims[(i - 1) % delims.len()];
                if d != '\0' {
                    s.push(d);
                }
            }
            s.push_str(p);
        }
        s
    };
    let mut out = Out::new();
    if serial {
        for c in &cols {
            out.line(&join(c));
        }
    } else {
        let n = cols.iter().map(|c| c.len()).max().unwrap_or(0);
        for i in 0..n {
            let row: Vec<String> = cols
                .iter()
                .map(|c| c.get(i).cloned().unwrap_or_default())
                .collect();
            out.line(&join(&row));
        }
    }
    0
}
