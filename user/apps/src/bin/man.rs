//! man: display manual pages from /usr/share/man (man [SECTION] NAME,
//! man -k WORD searches like apropos, man -l FILE formats a file).
#![no_std]
#![no_main]

use ulib::prelude::*;

const MANPATH: &str = "/usr/share/man";

/// Converts \fB \fI \fR \fP font escapes and \- \(em etc.
fn inline(s: &str, color: bool) -> String {
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('f') => {
                let f = it.next().unwrap_or('R');
                if color {
                    out.push_str(match f {
                        'B' => "\x1b[1m",
                        'I' => "\x1b[4m",
                        _ => "\x1b[0m",
                    });
                }
            }
            Some('-') => out.push('-'),
            Some('e') | Some('\\') => out.push('\\'),
            Some('(') => {
                let a: String = it.by_ref().take(2).collect();
                out.push_str(match a.as_str() {
                    "em" | "en" => "-",
                    "bu" => "*",
                    "co" => "(c)",
                    "lq" | "rq" => "\"",
                    _ => "?",
                });
            }
            Some('&') => {}
            Some(o) => out.push(o),
            None => {}
        }
    }
    out
}

fn fmt_args(rest: &str) -> Vec<String> {
    let mut v = Vec::new();
    let mut cur = String::new();
    let mut q = false;
    for c in rest.chars() {
        match c {
            '"' => q = !q,
            ' ' if !q => {
                if !cur.is_empty() {
                    v.push(core::mem::take(&mut cur));
                }
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        v.push(cur);
    }
    v
}

/// Renders the roff subset used by Rux32 pages.
fn render(src: &str, width: usize, color: bool) -> String {
    let (b, i, r) = if color {
        ("\x1b[1m", "\x1b[4m", "\x1b[0m")
    } else {
        ("", "", "")
    };
    let mut out = String::new();
    let mut indent = 7usize;
    let mut fill = true;
    let mut para: Vec<String> = Vec::new();
    let mut tp_pending = false;
    let mut title = String::new();
    let flush = |para: &mut Vec<String>, indent: usize, out: &mut String| {
        if para.is_empty() {
            return;
        }
        let words: Vec<String> = para
            .join(" ")
            .split_whitespace()
            .map(String::from)
            .collect();
        let mut line = String::new();
        let mut vis = 0;
        let visible = |w: &str| {
            let mut n = 0;
            let mut esc = false;
            for c in w.chars() {
                if c == '\x1b' {
                    esc = true;
                } else if esc {
                    if c == 'm' {
                        esc = false;
                    }
                } else {
                    n += 1;
                }
            }
            n
        };
        for w in words {
            let wl = visible(&w);
            if vis > 0 && indent + vis + 1 + wl > width {
                out.push_str(&format!("{:indent$}{line}\n", ""));
                line.clear();
                vis = 0;
            }
            if vis > 0 {
                line.push(' ');
                vis += 1;
            }
            line.push_str(&w);
            vis += wl;
        }
        if !line.is_empty() {
            out.push_str(&format!("{:indent$}{line}\n", ""));
        }
        para.clear();
    };
    for raw in src.lines() {
        if raw.starts_with(".\\\"") || raw.starts_with("'\\\"") {
            continue;
        }
        if let Some(rest) = raw.strip_prefix('.') {
            let (cmd, args) = match rest.split_once(' ') {
                Some((c, a)) => (c, a),
                None => (rest, ""),
            };
            let a = fmt_args(args);
            let mut text_line: Option<String> = None;
            match cmd {
                "TH" => {
                    title = format!(
                        "{}({})",
                        a.first().cloned().unwrap_or_default(),
                        a.get(1).cloned().unwrap_or_default()
                    );
                    let head = format!(
                        "{title}{:>w$}",
                        title,
                        w = width.saturating_sub(title.len())
                    );
                    out.push_str(&head);
                    out.push_str("\n\n");
                }
                "SH" => {
                    flush(&mut para, indent, &mut out);
                    out.push_str(&format!("{b}{}{r}\n", a.join(" ")));
                    indent = 7;
                }
                "SS" => {
                    flush(&mut para, indent, &mut out);
                    out.push_str(&format!("   {b}{}{r}\n", a.join(" ")));
                }
                "PP" | "P" | "LP" => {
                    flush(&mut para, indent, &mut out);
                    out.push('\n');
                    indent = 7;
                }
                "TP" | "IP" => {
                    flush(&mut para, indent, &mut out);
                    indent = 7;
                    if cmd == "IP" && !a.is_empty() {
                        out.push_str(&format!("{:indent$}{}\n", "", inline(&a[0], color)));
                        indent = 14;
                    } else {
                        tp_pending = true;
                    }
                }
                "RS" => {
                    flush(&mut para, indent, &mut out);
                    indent += 7;
                }
                "RE" => {
                    flush(&mut para, indent, &mut out);
                    indent = indent.saturating_sub(7).max(7);
                }
                "br" => flush(&mut para, indent, &mut out),
                "sp" => {
                    flush(&mut para, indent, &mut out);
                    out.push('\n');
                }
                "nf" | "EX" => {
                    flush(&mut para, indent, &mut out);
                    fill = false;
                }
                "fi" | "EE" => fill = true,
                "B" => text_line = Some(format!("{b}{}{r}", a.join(" "))),
                "I" => text_line = Some(format!("{i}{}{r}", a.join(" "))),
                "BR" | "BI" | "IR" | "RB" | "RI" | "IB" => {
                    let fonts: Vec<char> = cmd.chars().collect();
                    let mut s = String::new();
                    for (k, w) in a.iter().enumerate() {
                        let f = fonts[k % 2];
                        let w = inline(w, color);
                        match f {
                            'B' => s.push_str(&format!("{b}{w}{r}")),
                            'I' => s.push_str(&format!("{i}{w}{r}")),
                            _ => s.push_str(&w),
                        }
                    }
                    text_line = Some(s);
                }
                _ => {}
            }
            if let Some(t) = text_line {
                if tp_pending {
                    tp_pending = false;
                    out.push_str(&format!("{:indent$}{t}\n", ""));
                    indent = 14;
                } else {
                    para.push(t);
                }
            }
            continue;
        }
        let t = inline(raw, color);
        if tp_pending {
            tp_pending = false;
            out.push_str(&format!("{:indent$}{t}\n", ""));
            indent = 14;
            continue;
        }
        if !fill {
            out.push_str(&format!("{:indent$}{t}\n", ""));
        } else if raw.trim().is_empty() {
            flush(&mut para, indent, &mut out);
            out.push('\n');
        } else {
            para.push(t);
        }
    }
    flush(&mut para, indent, &mut out);
    let _ = title;
    out
}

fn find_page(section: Option<&str>, name: &str) -> Option<String> {
    let sections = ["1", "8", "5", "7", "2", "3", "4", "6"];
    for s in sections {
        if section.is_some_and(|x| x != s) {
            continue;
        }
        let p = format!("{MANPATH}/man{s}/{name}.{s}");
        if fs::exists(&p) {
            return Some(p);
        }
    }
    None
}

/// `apropos` / `man -k`: search the NAME lines of all pages.
fn apropos(words: &[String]) -> i32 {
    let mut found = false;
    let mut dirs: Vec<String> = fs::read_dir(MANPATH)
        .unwrap_or_default()
        .into_iter()
        .map(|e| e.name)
        .filter(|n| n.starts_with("man"))
        .collect();
    dirs.sort();
    for d in dirs {
        let mut files: Vec<String> = fs::read_dir(&fs::join(MANPATH, &d))
            .unwrap_or_default()
            .into_iter()
            .map(|e| e.name)
            .filter(|n| n.contains('.'))
            .collect();
        files.sort();
        for f in files {
            let Ok(src) = fs::read_to_string(&format!("{MANPATH}/{d}/{f}")) else {
                continue;
            };
            let mut lines = src.lines();
            let name_line = loop {
                match lines.next() {
                    Some(l) if l.starts_with(".SH NAME") => break lines.next().unwrap_or(""),
                    Some(_) => {}
                    None => break "",
                }
            };
            let text = inline(name_line, false);
            let lower = text.to_lowercase();
            if words.iter().all(|w| lower.contains(&w.to_lowercase())) {
                let (page, sec) = f.rsplit_once('.').unwrap_or((&f, ""));
                let desc = text.split_once(" - ").map_or(text.as_str(), |(_, d)| d);
                println!("{:<20} - {desc}", format!("{page} ({sec})"));
                found = true;
            }
        }
    }
    if found {
        0
    } else {
        println!("{}: nothing appropriate.", words.join(" "));
        1
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    if env::program_name() == "apropos" || args.get(1).is_some_and(|a| a == "-k") {
        let skip = if env::program_name() == "apropos" {
            1
        } else {
            2
        };
        if args.len() <= skip {
            eprintln!("usage: apropos KEYWORD...");
            return 1;
        }
        return apropos(&args[skip..]);
    }
    let (path, section) = if args.get(1).is_some_and(|a| a == "-l") {
        (args.get(2).cloned(), None)
    } else {
        let (sec, name) = match args.len() {
            2 => (None, args[1].clone()),
            3 => (Some(args[1].as_str()), args[2].clone()),
            _ => {
                eprintln!("What manual page do you want?\nFor example, try 'man man'.");
                return 1;
            }
        };
        match find_page(sec, &name) {
            Some(p) => (Some(p), sec),
            None => {
                eprintln!("No manual entry for {name}");
                return 16;
            }
        }
    };
    let _ = section;
    let Some(path) = path else {
        return 1;
    };
    let src = match fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("man: {path}: {e}");
            return 1;
        }
    };
    let tty = ulib::term::is_tty(1);
    let width = ulib::term::size(1).1.clamp(40, 100);
    let text = render(&src, width, tty);
    if !tty {
        let _ = io::write_all(1, text.as_bytes());
        return 0;
    }
    // Page through less.
    let Ok([r, w]) = sys::pipe() else {
        let _ = io::write_all(1, text.as_bytes());
        return 0;
    };
    match sys::fork() {
        Ok(0) => {
            let _ = sys::close(w);
            let _ = sys::dup2(r, 0);
            let _ = sys::close(r);
            let pager = env::var("PAGER").unwrap_or("less");
            let pager = if pager.is_empty() { "less" } else { pager };
            let _ = process::execvp(pager, &[pager, "-R"]);
            let _ = process::execvp("less", &["less", "-R"]);
            process::exit(127);
        }
        Ok(pid) => {
            let _ = sys::close(r);
            let _ = io::write_all(w, text.as_bytes());
            let _ = sys::close(w);
            let _ = process::wait(pid);
            0
        }
        Err(_) => {
            let _ = io::write_all(1, text.as_bytes());
            0
        }
    }
}
