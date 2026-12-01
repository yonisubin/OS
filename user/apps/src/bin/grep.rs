//! grep: print lines matching a pattern.
//! -E extended, -F fixed strings, -i ignore case, -v invert, -c count,
//! -l/-L list files, -n line numbers, -h/-H file names, -r recursive,
//! -w words, -x whole lines, -o only matching, -q quiet, -s no errors,
//! -e PATTERN (repeatable), -f FILE, -m NUM max count, -A/-B/-C context.
#![no_std]
#![no_main]

use apps::{getopt, Out};
use textkit::regex::Regex;
use ulib::prelude::*;

struct Opts {
    invert: bool,
    count: bool,
    list: bool,
    list_none: bool,
    number: bool,
    names: bool,
    only: bool,
    quiet: bool,
    silent: bool,
    max: Option<usize>,
    after: usize,
    before: usize,
}

fn walk(path: &str, out: &mut Vec<String>) {
    if fs::is_dir(path) {
        if let Ok(mut ents) = fs::read_dir(path) {
            ents.sort_by(|a, b| a.name.cmp(&b.name));
            for e in ents {
                if e.name != "." && e.name != ".." {
                    walk(&fs::join(path, &e.name), out);
                }
            }
        }
    } else {
        out.push(String::from(path));
    }
}

fn search(res: &[Regex], o: &Opts, name: &str, data: &[u8], out: &mut Out) -> usize {
    let text = String::from_utf8_lossy(data);
    let lines: Vec<&str> = text.lines().collect();
    let mut count = 0;
    let mut last_printed: Option<usize> = None;
    let mut after_left = 0;
    for (i, line) in lines.iter().enumerate() {
        if o.max.is_some_and(|m| count >= m) {
            break;
        }
        let chars: Vec<char> = line.chars().collect();
        let mut matches: Vec<(usize, usize)> = Vec::new();
        let hit = if o.only {
            for r in res {
                let mut p = 0;
                while p <= chars.len() {
                    match r.find_at(&chars, p) {
                        Some((a, b)) => {
                            if b > a {
                                matches.push((a, b));
                            }
                            p = if b > a { b } else { a + 1 };
                        }
                        None => break,
                    }
                }
            }
            !matches.is_empty()
        } else {
            res.iter().any(|r| r.find_at(&chars, 0).is_some())
        };
        if hit == o.invert {
            if after_left > 0 && !o.count && !o.list && !o.quiet {
                after_left -= 1;
                print_line(o, name, i, '-', line, out);
                last_printed = Some(i);
            }
            continue;
        }
        count += 1;
        if o.quiet || o.list || o.list_none {
            return count;
        }
        if o.count {
            continue;
        }
        if o.before > 0 {
            let from = i.saturating_sub(o.before);
            let from = last_printed.map_or(from, |l| from.max(l + 1));
            if let Some(l) = last_printed {
                if from > l + 1 {
                    out.line("--");
                }
            } else if from > 0 && count > 1 {
                out.line("--");
            }
            for (j, l) in lines.iter().enumerate().take(i).skip(from) {
                print_line(o, name, j, '-', l, out);
            }
        } else if o.after > 0 {
            if let Some(l) = last_printed {
                if i > l + 1 {
                    out.line("--");
                }
            }
        }
        if o.only {
            matches.sort();
            for (a, b) in matches {
                let s: String = chars[a..b].iter().collect();
                print_line(o, name, i, ':', &s, out);
            }
        } else {
            print_line(o, name, i, ':', line, out);
        }
        last_printed = Some(i);
        after_left = o.after;
    }
    count
}

fn print_line(o: &Opts, name: &str, i: usize, sep: char, line: &str, out: &mut Out) {
    if o.names {
        out.str(name);
        out.str(&String::from(sep));
    }
    if o.number {
        out.str(&format!("{}{sep}", i + 1));
    }
    out.line(line);
}

#[no_mangle]
pub fn main() -> i32 {
    let (opts, mut rest) = match getopt(env::args(), "EFGivclLnhHrRwxoqse:f:m:A:B:C:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("grep: {e}");
            return 2;
        }
    };
    let has = |c: char| opts.iter().any(|(o, _)| *o == c);
    let val = |c: char| {
        opts.iter()
            .rev()
            .find(|(o, _)| *o == c)
            .map(|(_, v)| v.clone())
    };
    let mut patterns: Vec<String> = opts
        .iter()
        .filter(|(o, _)| *o == 'e')
        .map(|(_, v)| v.clone())
        .collect();
    if let Some(f) = val('f') {
        match fs::read_to_string(&f) {
            Ok(t) => patterns.extend(t.lines().map(String::from)),
            Err(e) => {
                eprintln!("grep: {f}: {e}");
                return 2;
            }
        }
    }
    if patterns.is_empty() {
        if rest.is_empty() {
            eprintln!("usage: grep [-EFivclnrwxoq] PATTERN [FILE...]");
            return 2;
        }
        patterns.extend(rest.remove(0).split('\n').map(String::from));
    }
    let ere = has('E') || env::program_name() == "egrep";
    let fixed = has('F') || env::program_name() == "fgrep";
    let icase = has('i');
    let mut res = Vec::new();
    for p in &patterns {
        let mut p = if fixed { textkit_escape(p) } else { p.clone() };
        let e = ere || fixed;
        if has('w') {
            p = if e {
                format!("\\<({p})\\>")
            } else {
                format!("\\<\\({p}\\)\\>")
            };
        }
        if has('x') {
            p = if e {
                format!("^({p})$")
            } else {
                format!("^\\({p}\\)$")
            };
        }
        match Regex::new(&p, e, icase) {
            Ok(r) => res.push(r),
            Err(err) => {
                eprintln!("grep: {err}");
                return 2;
            }
        }
    }
    let recursive = has('r') || has('R');
    if rest.is_empty() {
        rest.push(String::from(if recursive { "." } else { "-" }));
    }
    let mut files = Vec::new();
    for f in &rest {
        if recursive && f != "-" {
            walk(f, &mut files);
        } else {
            files.push(f.clone());
        }
    }
    let ctx = val('C').and_then(|v| v.parse().ok()).unwrap_or(0);
    let o = Opts {
        invert: has('v'),
        count: has('c'),
        list: has('l'),
        list_none: has('L'),
        number: has('n'),
        names: (files.len() > 1 || recursive || has('H')) && !has('h'),
        only: has('o'),
        quiet: has('q'),
        silent: has('s'),
        max: val('m').and_then(|v| v.parse().ok()),
        after: val('A').and_then(|v| v.parse().ok()).unwrap_or(ctx),
        before: val('B').and_then(|v| v.parse().ok()).unwrap_or(ctx),
    };
    let mut out = Out::new();
    let mut any = false;
    let mut err = false;
    for f in &files {
        let data = match apps::read_input(f) {
            Ok(d) => d,
            Err(e) => {
                if !o.silent {
                    eprintln!("grep: {f}: {e}");
                }
                err = true;
                continue;
            }
        };
        let name = if f == "-" {
            "(standard input)"
        } else {
            f.as_str()
        };
        let n = search(&res, &o, name, &data, &mut out);
        if n > 0 {
            any = true;
        }
        if o.quiet && any {
            return 0;
        }
        if o.count {
            if o.names {
                out.str(name);
                out.str(":");
            }
            out.line(&format!("{n}"));
        } else if (o.list && n > 0) || (o.list_none && n == 0) {
            out.line(name);
        }
    }
    if err && !(o.quiet && any) {
        2
    } else if any {
        0
    } else {
        1
    }
}

/// Escapes regex metacharacters so `s` matches literally (ERE syntax).
fn textkit_escape(s: &str) -> String {
    let mut o = String::new();
    for c in s.chars() {
        if "\\.[]()*+?{}|^$".contains(c) {
            o.push('\\');
        }
        o.push(c);
    }
    o
}
