//! diff: compare files line by line (Myers algorithm). Normal output by
//! default, -u unified (-U N context), -q brief, -i ignore case, -b/-w
//! ignore blank changes, -r recursive directories.
#![no_std]
#![no_main]

use apps::{getopt, Out};
use ulib::prelude::*;

#[derive(Clone, Copy, PartialEq)]
enum Op {
    Eq,
    Del,
    Ins,
}

/// Shortest edit script (Myers, O(ND)).
fn myers(a: &[String], b: &[String]) -> Vec<Op> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let max = (n + m) as usize;
    let off = max as isize;
    let mut v = vec![0isize; 2 * max + 2];
    let mut trace: Vec<Vec<isize>> = Vec::new();
    'outer: for d in 0..=max as isize {
        trace.push(v.clone());
        let mut k = -d;
        while k <= d {
            let idx = (k + off) as usize;
            let mut x = if k == -d || (k != d && v[idx - 1] < v[idx + 1]) {
                v[idx + 1]
            } else {
                v[idx - 1] + 1
            };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[idx] = x;
            if x >= n && y >= m {
                break 'outer;
            }
            k += 2;
        }
    }
    // Backtrack.
    let mut ops = Vec::new();
    let (mut x, mut y) = (n, m);
    for d in (0..trace.len() as isize).rev() {
        let v = &trace[d as usize];
        let k = x - y;
        let prev_k = if k == -d || (k != d && v[(k - 1 + off) as usize] < v[(k + 1 + off) as usize])
        {
            k + 1
        } else {
            k - 1
        };
        let prev_x = v[(prev_k + off) as usize];
        let prev_y = prev_x - prev_k;
        while x > prev_x && y > prev_y {
            ops.push(Op::Eq);
            x -= 1;
            y -= 1;
        }
        if d > 0 {
            if x == prev_x {
                ops.push(Op::Ins);
            } else {
                ops.push(Op::Del);
            }
        }
        x = prev_x;
        y = prev_y;
    }
    ops.reverse();
    ops
}

fn range(a: usize, b: usize) -> String {
    if b <= a + 1 {
        format!("{}", a + 1)
    } else {
        format!("{},{}", a + 1, b)
    }
}

struct Hunk {
    a0: usize,
    a1: usize,
    b0: usize,
    b1: usize,
}

fn hunks(ops: &[Op]) -> Vec<Hunk> {
    let mut v = Vec::new();
    let (mut i, mut j, mut k) = (0, 0, 0);
    while k < ops.len() {
        if ops[k] == Op::Eq {
            i += 1;
            j += 1;
            k += 1;
            continue;
        }
        let (a0, b0) = (i, j);
        while k < ops.len() && ops[k] != Op::Eq {
            if ops[k] == Op::Del {
                i += 1;
            } else {
                j += 1;
            }
            k += 1;
        }
        v.push(Hunk {
            a0,
            a1: i,
            b0,
            b1: j,
        });
    }
    v
}

fn diff_files(pa: &str, pb: &str, o: &Opts, out: &mut Out) -> i32 {
    let load = |p: &str| -> Option<Vec<String>> {
        match apps::read_input(p) {
            Ok(d) => Some(
                apps::lines(&d)
                    .iter()
                    .map(|l| String::from_utf8_lossy(l).into_owned())
                    .collect(),
            ),
            Err(e) => {
                eprintln!("diff: {p}: {e}");
                None
            }
        }
    };
    if o.recursive && fs::is_dir(pa) && fs::is_dir(pb) {
        let names = |p: &str| -> Vec<String> {
            let mut v: Vec<String> = fs::read_dir(p)
                .unwrap_or_default()
                .into_iter()
                .map(|e| e.name)
                .filter(|n| n != "." && n != "..")
                .collect();
            v.sort();
            v
        };
        let (na, nb) = (names(pa), names(pb));
        let mut st = 0;
        let mut all: Vec<String> = na.iter().chain(nb.iter()).cloned().collect();
        all.sort();
        all.dedup();
        for n in all {
            let (x, y) = (fs::join(pa, &n), fs::join(pb, &n));
            match (na.contains(&n), nb.contains(&n)) {
                (true, true) => st |= diff_files(&x, &y, o, out),
                (true, false) => {
                    out.line(&format!("Only in {pa}: {n}"));
                    st = 1;
                }
                _ => {
                    out.line(&format!("Only in {pb}: {n}"));
                    st = 1;
                }
            }
        }
        return st;
    }
    let (Some(a), Some(b)) = (load(pa), load(pb)) else {
        return 2;
    };
    let norm = |l: &String| -> String {
        let mut s = l.clone();
        if o.icase {
            s = s.to_lowercase();
        }
        if o.all_space {
            s = s.chars().filter(|c| !c.is_whitespace()).collect();
        } else if o.space {
            s = s.split_whitespace().collect::<Vec<_>>().join(" ");
        }
        s
    };
    let (ka, kb): (Vec<String>, Vec<String>) =
        (a.iter().map(norm).collect(), b.iter().map(norm).collect());
    let ops = myers(&ka, &kb);
    let hs = hunks(&ops);
    if hs.is_empty() {
        return 0;
    }
    if o.brief {
        out.line(&format!("Files {pa} and {pb} differ"));
        return 1;
    }
    if o.recursive {
        out.line(&format!("diff {pa} {pb}"));
    }
    if let Some(ctx) = o.unified {
        out.line(&format!("--- {pa}"));
        out.line(&format!("+++ {pb}"));
        let mut gi = 0;
        while gi < hs.len() {
            // Merge hunks whose context overlaps.
            let mut gj = gi;
            while gj + 1 < hs.len() && hs[gj + 1].a0 <= hs[gj].a1 + 2 * ctx {
                gj += 1;
            }
            let a_start = hs[gi].a0.saturating_sub(ctx);
            let a_end = (hs[gj].a1 + ctx).min(a.len());
            let b_start = hs[gi].b0.saturating_sub(ctx);
            let b_end = (hs[gj].b1 + ctx).min(b.len());
            let fmt_r = |s: usize, e: usize| {
                let len = e - s;
                if len == 1 {
                    format!("{}", s + 1)
                } else {
                    format!("{},{len}", if len == 0 { s } else { s + 1 })
                }
            };
            out.line(&format!(
                "@@ -{} +{} @@",
                fmt_r(a_start, a_end),
                fmt_r(b_start, b_end)
            ));
            let mut ai = a_start;
            for h in &hs[gi..=gj] {
                while ai < h.a0 {
                    out.line(&format!(" {}", a[ai]));
                    ai += 1;
                }
                for l in &a[h.a0..h.a1] {
                    out.line(&format!("-{l}"));
                }
                for l in &b[h.b0..h.b1] {
                    out.line(&format!("+{l}"));
                }
                ai = h.a1;
            }
            while ai < a_end {
                out.line(&format!(" {}", a[ai]));
                ai += 1;
            }
            gi = gj + 1;
        }
    } else {
        for h in &hs {
            let kind = if h.a0 == h.a1 {
                'a'
            } else if h.b0 == h.b1 {
                'd'
            } else {
                'c'
            };
            let left = if kind == 'a' {
                format!("{}", h.a0)
            } else {
                range(h.a0, h.a1)
            };
            let right = if kind == 'd' {
                format!("{}", h.b0)
            } else {
                range(h.b0, h.b1)
            };
            out.line(&format!("{left}{kind}{right}"));
            for l in &a[h.a0..h.a1] {
                out.line(&format!("< {l}"));
            }
            if kind == 'c' {
                out.line("---");
            }
            for l in &b[h.b0..h.b1] {
                out.line(&format!("> {l}"));
            }
        }
    }
    1
}

struct Opts {
    unified: Option<usize>,
    brief: bool,
    icase: bool,
    space: bool,
    all_space: bool,
    recursive: bool,
}

#[no_mangle]
pub fn main() -> i32 {
    let (opts, files) = match getopt(env::args(), "uqibwrNU:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("diff: {e}");
            return 2;
        }
    };
    let has = |c| opts.iter().any(|(o, _)| *o == c);
    let o = Opts {
        unified: if has('u') {
            Some(3)
        } else {
            opts.iter()
                .find(|(o, _)| *o == 'U')
                .and_then(|(_, v)| v.parse().ok())
        },
        brief: has('q'),
        icase: has('i'),
        space: has('b'),
        all_space: has('w'),
        recursive: has('r'),
    };
    if files.len() != 2 {
        eprintln!("usage: diff [-uqibwr] FILE1 FILE2");
        return 2;
    }
    let mut out = Out::new();
    diff_files(&files[0], &files[1], &o, &mut out)
}
