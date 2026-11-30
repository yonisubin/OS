//! Logic shared by the shell builtins and the stand-alone programs:
//! `test`/`[`, `printf` and `echo`.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use ulib::fs;

// ---- test ----

fn file_test(op: &str, path: &str) -> Option<bool> {
    let st = if op == "-h" || op == "-L" {
        fs::lstat(path)
    } else {
        fs::stat(path)
    };
    let fmt = st.map(|s| s.mode & abi::mode::S_IFMT);
    let s = st.ok();
    Some(match op {
        "-e" => s.is_some(),
        "-f" => fmt == Ok(abi::mode::S_IFREG),
        "-d" => fmt == Ok(abi::mode::S_IFDIR),
        "-h" | "-L" => fmt == Ok(abi::mode::S_IFLNK),
        "-c" => fmt == Ok(abi::mode::S_IFCHR),
        "-b" => fmt == Ok(abi::mode::S_IFBLK),
        "-p" => fmt == Ok(abi::mode::S_IFIFO),
        "-S" => fmt == Ok(abi::mode::S_IFSOCK),
        "-s" => s.is_some_and(|s| s.size > 0),
        "-u" => s.is_some_and(|s| s.mode & 0o4000 != 0),
        "-g" => s.is_some_and(|s| s.mode & 0o2000 != 0),
        "-k" => s.is_some_and(|s| s.mode & 0o1000 != 0),
        "-r" => fs::access(path, abi::fcntl::R_OK).is_ok(),
        "-w" => fs::access(path, abi::fcntl::W_OK).is_ok(),
        "-x" => fs::access(path, abi::fcntl::X_OK).is_ok(),
        "-O" => s.is_some_and(|s| s.uid == ulib::sys::geteuid()),
        "-G" => s.is_some_and(|s| s.gid == ulib::sys::getgid()),
        "-t" => path.parse::<i32>().is_ok_and(ulib::term::is_tty),
        _ => return None,
    })
}

fn num(s: &str) -> Result<i64, String> {
    s.trim()
        .parse::<i64>()
        .map_err(|_| format!("{s}: integer expression expected"))
}

/// Evaluates a `test` expression (without the trailing `]`).
pub fn test_eval(a: &[String]) -> Result<bool, String> {
    // Lowest precedence first: -o, then -a (outside parentheses).
    let top = |op: &str| {
        let mut depth = 0i32;
        for (i, x) in a.iter().enumerate() {
            match x.as_str() {
                "(" => depth += 1,
                ")" => depth -= 1,
                s if s == op && depth == 0 && i > 0 && i + 1 < a.len() => return Some(i),
                _ => {}
            }
        }
        None
    };
    if a.len() > 3 {
        if let Some(i) = top("-o") {
            return Ok(test_eval(&a[..i])? || test_eval(&a[i + 1..])?);
        }
        if let Some(i) = top("-a") {
            return Ok(test_eval(&a[..i])? && test_eval(&a[i + 1..])?);
        }
    }
    if a.len() >= 2 && a[0] == "(" && a[a.len() - 1] == ")" && a.len() != 3 {
        return test_eval(&a[1..a.len() - 1]);
    }
    match a.len() {
        0 => Ok(false),
        1 => Ok(!a[0].is_empty()),
        2 if a[0] == "!" => Ok(!test_eval(&a[1..])?),
        2 => match a[0].as_str() {
            "-n" => Ok(!a[1].is_empty()),
            "-z" => Ok(a[1].is_empty()),
            op => file_test(op, &a[1]).ok_or_else(|| format!("{op}: unary operator expected")),
        },
        3 if a[0] == "!" => Ok(!test_eval(&a[1..])?),
        3 if a[0] == "(" && a[2] == ")" => Ok(!a[1].is_empty()),
        3 => {
            let (l, op, r) = (&a[0], a[1].as_str(), &a[2]);
            Ok(match op {
                "=" | "==" => l == r,
                "!=" => l != r,
                "<" => l < r,
                ">" => l > r,
                "-eq" => num(l)? == num(r)?,
                "-ne" => num(l)? != num(r)?,
                "-lt" => num(l)? < num(r)?,
                "-le" => num(l)? <= num(r)?,
                "-gt" => num(l)? > num(r)?,
                "-ge" => num(l)? >= num(r)?,
                "-nt" | "-ot" => {
                    let m = |p: &str| fs::stat(p).map(|s| s.mtime).unwrap_or(i64::MIN);
                    if op == "-nt" {
                        m(l) > m(r)
                    } else {
                        m(l) < m(r)
                    }
                }
                "-ef" => match (fs::stat(l), fs::stat(r)) {
                    (Ok(x), Ok(y)) => x.ino == y.ino && x.dev == y.dev,
                    _ => false,
                },
                _ => return Err(format!("{op}: binary operator expected")),
            })
        }
        4 if a[0] == "!" => Ok(!test_eval(&a[1..])?),
        _ => Err(String::from("too many arguments")),
    }
}

/// Runs `test`/`[` with full argv; returns the exit status.
pub fn test_main(argv: &[String], err: &mut dyn FnMut(&str)) -> i32 {
    let mut a: Vec<String> = argv[1..].to_vec();
    if argv[0] == "[" || argv[0].ends_with("/[") {
        if a.last().map(|s| s.as_str()) != Some("]") {
            err("[: missing ]");
            return 2;
        }
        a.pop();
    }
    match test_eval(&a) {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(e) => {
            err(&format!("test: {e}"));
            2
        }
    }
}

// ---- escapes ----

/// Interprets backslash escapes. Returns the text and whether `\c` (stop
/// output) was seen.
pub fn unescape(s: &str, octal_needs_zero: bool) -> (String, bool) {
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('a') => out.push('\x07'),
            Some('b') => out.push('\x08'),
            Some('f') => out.push('\x0c'),
            Some('v') => out.push('\x0b'),
            Some('e') | Some('E') => out.push('\x1b'),
            Some('\\') => out.push('\\'),
            Some('c') => return (out, true),
            Some('x') => {
                let mut v = 0u32;
                let mut n = 0;
                while n < 2 && it.peek().is_some_and(|c| c.is_ascii_hexdigit()) {
                    v = v * 16 + it.next().unwrap().to_digit(16).unwrap();
                    n += 1;
                }
                out.push(char::from_u32(v).unwrap_or('?'));
            }
            Some(d) if d.is_ascii_digit() && d < '8' && (d == '0' || !octal_needs_zero) => {
                let mut v = if d == '0' && octal_needs_zero {
                    0
                } else {
                    d as u32 - '0' as u32
                };
                let max = if octal_needs_zero { 3 } else { 2 };
                let mut n = 0;
                while n < max && it.peek().is_some_and(|c| ('0'..='7').contains(c)) {
                    v = v * 8 + (it.next().unwrap() as u32 - '0' as u32);
                    n += 1;
                }
                out.push(char::from_u32(v & 0xff).unwrap_or('?'));
            }
            Some(o) => {
                out.push('\\');
                out.push(o);
            }
            None => out.push('\\'),
        }
    }
    (out, false)
}

// ---- echo ----

/// `echo [-neE] args...`
pub fn echo(argv: &[String]) -> String {
    let mut newline = true;
    let mut escapes = false;
    let mut i = 1;
    while i < argv.len() {
        let a = &argv[i];
        if a.len() > 1 && a.starts_with('-') && a[1..].chars().all(|c| "neE".contains(c)) {
            for c in a[1..].chars() {
                match c {
                    'n' => newline = false,
                    'e' => escapes = true,
                    _ => escapes = false,
                }
            }
            i += 1;
        } else {
            break;
        }
    }
    let mut out = argv[i..].join(" ");
    if escapes {
        let (s, stop) = unescape(&out, true);
        out = s;
        if stop {
            return out;
        }
    }
    if newline {
        out.push('\n');
    }
    out
}

// ---- printf ----

fn arg_num(v: Option<&String>) -> (i64, bool) {
    let Some(v) = v else { return (0, true) };
    let t = v.trim();
    if let Some(c) = t.strip_prefix('\'').or_else(|| t.strip_prefix('"')) {
        return (c.chars().next().map_or(0, |c| c as i64), true);
    }
    let (neg, body) = match t.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let r = if let Some(h) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
        i64::from_str_radix(h, 16)
    } else if body.len() > 1 && body.starts_with('0') {
        i64::from_str_radix(&body[1..], 8)
    } else {
        body.parse::<i64>()
    };
    match r {
        Ok(n) => (if neg { -n } else { n }, true),
        Err(_) => match t.parse::<f64>() {
            Ok(f) if f.is_finite() => (textkit::fmath::trunc(f) as i64, true),
            _ => (0, false),
        },
    }
}

fn pad(s: String, width: usize, left: bool, zero: bool) -> String {
    let n = s.chars().count();
    if n >= width {
        return s;
    }
    let fill = width - n;
    if left {
        let mut s = s;
        for _ in 0..fill {
            s.push(' ');
        }
        s
    } else if zero {
        let (sign, digits) = match s.strip_prefix('-') {
            Some(d) => ("-", d),
            None => ("", s.as_str()),
        };
        let mut out = String::from(sign);
        for _ in 0..fill {
            out.push('0');
        }
        out.push_str(digits);
        out
    } else {
        let mut out = String::new();
        for _ in 0..fill {
            out.push(' ');
        }
        out.push_str(&s);
        out
    }
}

/// Formats like POSIX `printf`: the format is reused while arguments
/// remain. Errors (bad numbers) are reported through `err`.
pub fn printf(fmt: &str, args: &[String], err: &mut dyn FnMut(&str)) -> (String, bool) {
    let mut out = String::new();
    let mut ai = 0;
    let mut ok = true;
    let chars: Vec<char> = fmt.chars().collect();
    loop {
        let start_ai = ai;
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if c == '\\' {
                // Copy one escape sequence and decode it.
                let mut j = i + 1;
                if j < chars.len() {
                    j += 1;
                    if chars[i + 1] == '0' || chars[i + 1] == 'x' {
                        while j < chars.len() && j < i + 5 && chars[j].is_ascii_hexdigit() {
                            j += 1;
                        }
                    }
                }
                let seq: String = chars[i..j].iter().collect();
                let (s, stop) = unescape(&seq, true);
                out.push_str(&s);
                if stop {
                    return (out, ok);
                }
                i = j;
                continue;
            }
            if c != '%' {
                out.push(c);
                i += 1;
                continue;
            }
            i += 1;
            if chars.get(i) == Some(&'%') {
                out.push('%');
                i += 1;
                continue;
            }
            let (mut left, mut zero, mut plus, mut space, mut alt) =
                (false, false, false, false, false);
            while let Some(&f) = chars.get(i) {
                match f {
                    '-' => left = true,
                    '0' => zero = true,
                    '+' => plus = true,
                    ' ' => space = true,
                    '#' => alt = true,
                    _ => break,
                }
                i += 1;
            }
            let mut width = 0usize;
            if chars.get(i) == Some(&'*') {
                let (w, _) = arg_num(args.get(ai));
                ai += 1;
                if w < 0 {
                    left = true;
                }
                width = w.unsigned_abs() as usize;
                i += 1;
            }
            while let Some(d) = chars.get(i).and_then(|c| c.to_digit(10)) {
                width = width * 10 + d as usize;
                i += 1;
            }
            let mut prec: Option<usize> = None;
            if chars.get(i) == Some(&'.') {
                i += 1;
                let mut p = 0;
                if chars.get(i) == Some(&'*') {
                    p = arg_num(args.get(ai)).0.max(0) as usize;
                    ai += 1;
                    i += 1;
                }
                while let Some(d) = chars.get(i).and_then(|c| c.to_digit(10)) {
                    p = p * 10 + d as usize;
                    i += 1;
                }
                prec = Some(p);
            }
            // Length modifiers are accepted and ignored.
            while matches!(chars.get(i), Some('l') | Some('h') | Some('z') | Some('j')) {
                i += 1;
            }
            let Some(&conv) = chars.get(i) else {
                out.push('%');
                break;
            };
            i += 1;
            let arg = args.get(ai);
            let mut number = |ai: &mut usize| {
                let (n, good) = arg_num(args.get(*ai));
                if !good {
                    err(&format!("printf: {}: invalid number", args[*ai]));
                    ok = false;
                }
                *ai += 1;
                n
            };
            let s = match conv {
                's' => {
                    ai += 1;
                    let mut s = arg.cloned().unwrap_or_default();
                    if let Some(p) = prec {
                        s = s.chars().take(p).collect();
                    }
                    pad(s, width, left, false)
                }
                'b' => {
                    ai += 1;
                    let (s, stop) = unescape(arg.map_or("", |s| s.as_str()), true);
                    out.push_str(&pad(s, width, left, false));
                    if stop {
                        return (out, ok);
                    }
                    continue;
                }
                'c' => {
                    ai += 1;
                    let c = arg
                        .and_then(|s| s.chars().next())
                        .map(String::from)
                        .unwrap_or_default();
                    pad(c, width, left, false)
                }
                'd' | 'i' => {
                    let n = number(&mut ai);
                    let mut s = n.unsigned_abs().to_string();
                    if let Some(p) = prec {
                        while s.len() < p {
                            s.insert(0, '0');
                        }
                    }
                    if n < 0 {
                        s.insert(0, '-');
                    } else if plus {
                        s.insert(0, '+');
                    } else if space {
                        s.insert(0, ' ');
                    }
                    pad(s, width, left, zero && prec.is_none())
                }
                'u' | 'x' | 'X' | 'o' => {
                    let n = number(&mut ai) as u64;
                    let mut s = match conv {
                        'u' => format!("{n}"),
                        'x' => format!("{n:x}"),
                        'X' => format!("{n:X}"),
                        _ => format!("{n:o}"),
                    };
                    if let Some(p) = prec {
                        while s.len() < p {
                            s.insert(0, '0');
                        }
                    }
                    if alt && n != 0 {
                        s.insert_str(
                            0,
                            match conv {
                                'x' => "0x",
                                'X' => "0X",
                                'o' => "0",
                                _ => "",
                            },
                        );
                    }
                    pad(s, width, left, zero && prec.is_none())
                }
                'f' | 'F' | 'e' | 'E' | 'g' | 'G' => {
                    ai += 1;
                    let v: f64 = arg.and_then(|s| s.trim().parse().ok()).unwrap_or(0.0);
                    let p = prec.unwrap_or(6);
                    let mut s = match conv {
                        'f' | 'F' => format!("{v:.p$}"),
                        'e' | 'E' => textkit::fmath::fmt_e(v, p, conv == 'E'),
                        _ => textkit::fmath::fmt_g(v, p, conv == 'G'),
                    };
                    if v >= 0.0 && plus {
                        s.insert(0, '+');
                    }
                    pad(s, width, left, zero)
                }
                other => {
                    err(&format!("printf: %{other}: invalid conversion"));
                    ok = false;
                    String::new()
                }
            };
            out.push_str(&s);
        }
        // Reuse the format only if it consumed arguments and some remain.
        if ai >= args.len() || ai == start_ai {
            break;
        }
    }
    (out, ok)
}
