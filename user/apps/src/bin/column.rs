//! column: columnate lists (-t table, -s SEP input separator, -o SEP
//! output separator, -c WIDTH).
#![no_std]
#![no_main]

use apps::{getopt, Out};
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let (opts, mut files) = match getopt(env::args(), "ts:o:c:x") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("column: {e}");
            return 1;
        }
    };
    let get = |c| {
        opts.iter()
            .rev()
            .find(|(o, _)| *o == c)
            .map(|(_, v)| v.clone())
    };
    let table = opts.iter().any(|(o, _)| *o == 't');
    let width: usize = get('c')
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| ulib::term::size(1).1);
    if files.is_empty() {
        files.push(String::from("-"));
    }
    let mut lines: Vec<String> = Vec::new();
    for f in &files {
        if let Ok(d) = apps::read_input(f) {
            lines.extend(
                apps::lines(&d)
                    .iter()
                    .map(|l| String::from_utf8_lossy(l).into_owned())
                    .filter(|l| !l.is_empty()),
            );
        }
    }
    let mut out = Out::new();
    if table {
        let seps = get('s');
        let osep = get('o').unwrap_or_else(|| String::from("  "));
        let rows: Vec<Vec<String>> = lines
            .iter()
            .map(|l| match &seps {
                Some(s) => l.split(|c| s.contains(c)).map(String::from).collect(),
                None => l.split_whitespace().map(String::from).collect(),
            })
            .collect();
        let ncol = rows.iter().map(|r| r.len()).max().unwrap_or(0);
        let mut w = vec![0usize; ncol];
        for r in &rows {
            for (i, c) in r.iter().enumerate() {
                w[i] = w[i].max(c.chars().count());
            }
        }
        for r in &rows {
            let mut s = String::new();
            for (i, c) in r.iter().enumerate() {
                if i + 1 == r.len() {
                    s.push_str(c);
                } else {
                    s.push_str(&format!("{c:<width$}{osep}", width = w[i]));
                }
            }
            out.line(s.trim_end());
        }
        return 0;
    }
    let colw = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0) + 2;
    let ncols = (width / colw.max(1)).max(1);
    let nrows = lines.len().div_ceil(ncols);
    let across = opts.iter().any(|(o, _)| *o == 'x');
    for r in 0..nrows {
        let mut s = String::new();
        for c in 0..ncols {
            let idx = if across { r * ncols + c } else { c * nrows + r };
            if let Some(l) = lines.get(idx) {
                s.push_str(&format!("{l:<colw$}"));
            }
        }
        out.line(s.trim_end());
    }
    0
}
