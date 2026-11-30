//! du: disk usage. -s summary, -h human, -a all files, -c total, -k
//! KiB (default), -b bytes, -d N max depth.
#![no_std]
#![no_main]

use apps::{getopt, human_size, Out};
use ulib::prelude::*;

struct O {
    all: bool,
    human: bool,
    bytes: bool,
    maxd: usize,
}

fn show(out: &mut Out, o: &O, n: u64, p: &str) {
    let s = if o.human {
        human_size(n)
    } else if o.bytes {
        format!("{n}")
    } else {
        format!("{}", n.div_ceil(1024))
    };
    out.line(&format!("{s}\t{p}"));
}

fn walk(p: &str, depth: usize, o: &O, out: &mut Out) -> u64 {
    let Ok(st) = fs::lstat(p) else {
        eprintln!("du: cannot access '{p}'");
        return 0;
    };
    let mut total = if o.bytes {
        st.size
    } else {
        st.size.div_ceil(1024) * 1024
    };
    if st.mode & abi::mode::S_IFMT == abi::mode::S_IFDIR {
        if let Ok(ents) = fs::read_dir(p) {
            for e in ents {
                if e.name == "." || e.name == ".." {
                    continue;
                }
                total += walk(&fs::join(p, &e.name), depth + 1, o, out);
            }
        }
        if depth <= o.maxd {
            show(out, o, total, p);
        }
    } else if o.all && depth <= o.maxd {
        show(out, o, total, p);
    }
    total
}

#[no_mangle]
pub fn main() -> i32 {
    let (opts, mut paths) = match getopt(env::args(), "shackbd:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("du: {e}");
            return 1;
        }
    };
    let has = |c| opts.iter().any(|(o, _)| *o == c);
    let mut o = O {
        all: has('a'),
        human: has('h'),
        bytes: has('b'),
        maxd: opts
            .iter()
            .find(|(c, _)| *c == 'd')
            .and_then(|(_, v)| v.parse().ok())
            .unwrap_or(usize::MAX),
    };
    if has('s') {
        o.maxd = 0;
    }
    if paths.is_empty() {
        paths.push(String::from("."));
    }
    let mut out = Out::new();
    let mut total = 0;
    for p in &paths {
        total += walk(p, 0, &o, &mut out);
    }
    if has('c') {
        show(&mut out, &o, total, "total");
    }
    0
}
