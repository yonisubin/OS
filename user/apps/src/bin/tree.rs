//! tree: list directories as a tree (-a all, -d dirs only, -L LEVEL).
#![no_std]
#![no_main]

use apps::{getopt, Out};
use ulib::prelude::*;

struct O {
    all: bool,
    dirs: bool,
    level: usize,
    color: bool,
}

fn walk(p: &str, prefix: &str, depth: usize, o: &O, out: &mut Out, counts: &mut (usize, usize)) {
    if depth >= o.level {
        return;
    }
    let mut ents: Vec<String> = fs::read_dir(p)
        .unwrap_or_default()
        .into_iter()
        .map(|e| e.name)
        .filter(|n| n != "." && n != ".." && (o.all || !n.starts_with('.')))
        .collect();
    if o.dirs {
        ents.retain(|n| fs::is_dir(&fs::join(p, n)));
    }
    ents.sort();
    for (i, n) in ents.iter().enumerate() {
        let last = i + 1 == ents.len();
        let path = fs::join(p, n);
        let is_link =
            fs::lstat(&path).is_ok_and(|s| s.mode & abi::mode::S_IFMT == abi::mode::S_IFLNK);
        let is_dir = !is_link && fs::is_dir(&path);
        let mut name = n.clone();
        if o.color && is_dir {
            name = format!("\x1b[1;34m{n}\x1b[0m");
        }
        if is_link {
            name.push_str(&format!(" -> {}", fs::read_link(&path).unwrap_or_default()));
        }
        out.line(&format!(
            "{prefix}{}{name}",
            if last { "└── " } else { "├── " }
        ));
        if is_dir {
            counts.0 += 1;
            walk(
                &path,
                &format!("{prefix}{}", if last { "    " } else { "│   " }),
                depth + 1,
                o,
                out,
                counts,
            );
        } else {
            counts.1 += 1;
        }
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let (opts, mut paths) = match getopt(env::args(), "adCnL:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("tree: {e}");
            return 1;
        }
    };
    let has = |c| opts.iter().any(|(o, _)| *o == c);
    let o = O {
        all: has('a'),
        dirs: has('d'),
        level: opts
            .iter()
            .find(|(c, _)| *c == 'L')
            .and_then(|(_, v)| v.parse().ok())
            .unwrap_or(usize::MAX),
        color: (has('C') || ulib::term::is_tty(1)) && !has('n'),
    };
    if paths.is_empty() {
        paths.push(String::from("."));
    }
    let mut out = Out::new();
    let mut counts = (0, 0);
    for p in &paths {
        out.line(p);
        walk(p, "", 0, &o, &mut out, &mut counts);
    }
    out.line("");
    if o.dirs {
        out.line(&format!("{} directories", counts.0));
    } else {
        out.line(&format!("{} directories, {} files", counts.0, counts.1));
    }
    0
}
