//! find: search a directory tree. Expressions: -name -iname -path -type
//! -size [+-]N[ckMG] -mtime [+-]N -mmin -newer -perm -user -group -empty
//! -maxdepth -mindepth -print -print0 -exec cmd {} ; -exec cmd {} + -delete
//! -prune -quit, ! -not -a -and -o -or ( ).
#![no_std]
#![no_main]

use apps::Out;
use ulib::prelude::*;

#[derive(Debug)]
enum N {
    Name(String, bool),
    Path(String),
    Type(char),
    Size(char, u64),
    Mtime(char, i64, i64),
    Newer(i64),
    Perm(char, u32),
    User(u32),
    Group(u32),
    Empty,
    Print(bool),
    Exec(Vec<String>, bool),
    Delete,
    Prune,
    Quit,
    True,
    Not(Box<N>),
    And(Box<N>, Box<N>),
    Or(Box<N>, Box<N>),
}

struct P<'a> {
    a: &'a [String],
    i: usize,
    has_action: bool,
}

fn cmpn(c: char, v: i64, n: i64) -> bool {
    match c {
        '+' => v > n,
        '-' => v < n,
        _ => v == n,
    }
}

fn signed(s: &str) -> (char, &str) {
    match s.chars().next() {
        Some(c @ ('+' | '-')) => (c, &s[1..]),
        _ => ('=', s),
    }
}

impl P<'_> {
    fn peek(&self) -> Option<&str> {
        self.a.get(self.i).map(|s| s.as_str())
    }
    fn arg(&mut self, what: &str) -> Result<String, String> {
        self.i += 1;
        self.a
            .get(self.i - 1)
            .cloned()
            .ok_or_else(|| format!("missing argument to `{what}'"))
    }
    fn or(&mut self) -> Result<N, String> {
        let mut l = self.and()?;
        while matches!(self.peek(), Some("-o") | Some("-or")) {
            self.i += 1;
            l = N::Or(Box::new(l), Box::new(self.and()?));
        }
        Ok(l)
    }
    fn and(&mut self) -> Result<N, String> {
        let mut l = self.not()?;
        loop {
            match self.peek() {
                Some("-a") | Some("-and") => self.i += 1,
                Some("-o") | Some("-or") | Some(")") | None => return Ok(l),
                _ => {}
            }
            l = N::And(Box::new(l), Box::new(self.not()?));
        }
    }
    fn not(&mut self) -> Result<N, String> {
        if matches!(self.peek(), Some("!") | Some("-not")) {
            self.i += 1;
            return Ok(N::Not(Box::new(self.not()?)));
        }
        self.prim()
    }
    fn prim(&mut self) -> Result<N, String> {
        let t = self.arg("expression")?;
        Ok(match t.as_str() {
            "(" => {
                let e = self.or()?;
                if self.peek() != Some(")") {
                    return Err(String::from("missing ')'"));
                }
                self.i += 1;
                e
            }
            "-name" | "-iname" => N::Name(self.arg(&t)?, t == "-iname"),
            "-path" | "-wholename" => N::Path(self.arg(&t)?),
            "-type" => N::Type(self.arg(&t)?.chars().next().unwrap_or('f')),
            "-size" => {
                let v = self.arg(&t)?;
                let (c, rest) = signed(&v);
                let (num, unit) = match rest.chars().last() {
                    Some(u) if u.is_ascii_alphabetic() => (&rest[..rest.len() - 1], u),
                    _ => (rest, 'b'),
                };
                let n: u64 = num.parse().map_err(|_| format!("invalid -size {v}"))?;
                let mult = match unit {
                    'c' => 1,
                    'k' => 1024,
                    'M' => 1 << 20,
                    'G' => 1 << 30,
                    _ => 512,
                };
                N::Size(c, n * mult)
            }
            "-mtime" | "-mmin" => {
                let v = self.arg(&t)?;
                let (c, rest) = signed(&v);
                let n: i64 = rest.parse().map_err(|_| format!("invalid {t} {v}"))?;
                N::Mtime(c, n, if t == "-mtime" { 86400 } else { 60 })
            }
            "-newer" => {
                let f = self.arg(&t)?;
                N::Newer(fs::stat(&f).map_err(|e| format!("{f}: {e}"))?.mtime)
            }
            "-perm" => {
                let v = self.arg(&t)?;
                let (c, rest) = signed(&v);
                N::Perm(
                    c,
                    u32::from_str_radix(rest, 8).map_err(|_| format!("invalid mode {v}"))?,
                )
            }
            "-user" | "-uid" => {
                let v = self.arg(&t)?;
                N::User(
                    v.parse()
                        .ok()
                        .or_else(|| lookup_id("/etc/passwd", &v))
                        .ok_or_else(|| format!("unknown user {v}"))?,
                )
            }
            "-group" | "-gid" => {
                let v = self.arg(&t)?;
                N::Group(
                    v.parse()
                        .ok()
                        .or_else(|| lookup_id("/etc/group", &v))
                        .ok_or_else(|| format!("unknown group {v}"))?,
                )
            }
            "-empty" => N::Empty,
            "-print" => {
                self.has_action = true;
                N::Print(false)
            }
            "-print0" => {
                self.has_action = true;
                N::Print(true)
            }
            "-delete" => {
                self.has_action = true;
                N::Delete
            }
            "-prune" => N::Prune,
            "-quit" => N::Quit,
            "-true" => N::True,
            "-false" => N::Not(Box::new(N::True)),
            "-exec" | "-ok" => {
                self.has_action = true;
                let mut cmd = Vec::new();
                loop {
                    let w = self.arg("-exec")?;
                    if w == ";" {
                        return Ok(N::Exec(cmd, false));
                    }
                    if w == "+" && cmd.last().is_some_and(|l| l == "{}") {
                        cmd.pop();
                        return Ok(N::Exec(cmd, true));
                    }
                    cmd.push(w);
                }
            }
            _ => return Err(format!("unknown predicate `{t}'")),
        })
    }
}

fn lookup_id(file: &str, name: &str) -> Option<u32> {
    fs::read_to_string(file).ok()?.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        (f.first() == Some(&name))
            .then(|| f.get(2)?.parse().ok())
            .flatten()
    })
}

fn glob(p: &[char], s: &[char], icase: bool) -> bool {
    match p.first() {
        None => s.is_empty(),
        Some('*') => (0..=s.len()).any(|i| glob(&p[1..], &s[i..], icase)),
        Some('?') => !s.is_empty() && glob(&p[1..], &s[1..], icase),
        Some('[') => {
            let Some(end) = p.iter().position(|&c| c == ']') else {
                return false;
            };
            if s.is_empty() {
                return false;
            }
            let set = &p[1..end];
            let (neg, set) = if set.first() == Some(&'!') || set.first() == Some(&'^') {
                (true, &set[1..])
            } else {
                (false, set)
            };
            let mut hit = false;
            let mut i = 0;
            while i < set.len() {
                if i + 2 < set.len() && set[i + 1] == '-' {
                    hit |= set[i] <= s[0] && s[0] <= set[i + 2];
                    i += 3;
                } else {
                    hit |= set[i] == s[0];
                    i += 1;
                }
            }
            hit != neg && glob(&p[end + 1..], &s[1..], icase)
        }
        Some(c) => {
            !s.is_empty()
                && (*c == s[0] || (icase && c.eq_ignore_ascii_case(&s[0])))
                && glob(&p[1..], &s[1..], icase)
        }
    }
}

struct Ctx {
    out: Out,
    batch: Vec<(Vec<String>, Vec<String>)>,
    quit: bool,
    status: i32,
    prune: bool,
}

fn run_cmd(argv: &[String]) -> i32 {
    let args: Vec<&str> = argv.iter().map(|s| s.as_str()).collect();
    match process::run(args[0], &args) {
        Ok(st) => process::status_code(st),
        Err(_) => 127,
    }
}

fn eval(n: &N, path: &str, st: &abi::Stat, cx: &mut Ctx) -> bool {
    use abi::mode::*;
    match n {
        N::True => true,
        N::Name(p, ic) => {
            let base = fs::basename(path);
            let pc: Vec<char> = p.chars().collect();
            let sc: Vec<char> = base.chars().collect();
            glob(&pc, &sc, *ic)
        }
        N::Path(p) => glob(
            &p.chars().collect::<Vec<_>>(),
            &path.chars().collect::<Vec<_>>(),
            false,
        ),
        N::Type(t) => {
            let f = st.mode & S_IFMT;
            matches!(
                (t, f),
                ('f', S_IFREG)
                    | ('d', S_IFDIR)
                    | ('l', S_IFLNK)
                    | ('p', S_IFIFO)
                    | ('c', S_IFCHR)
                    | ('b', S_IFBLK)
                    | ('s', S_IFSOCK)
            )
        }
        N::Size(c, n) => {
            let unit = if *n % 512 == 0 && *n >= 512 { 512 } else { 1 };
            let v = st.size.div_ceil(unit) as i64;
            cmpn(*c, v, (*n / unit) as i64)
        }
        N::Mtime(c, n, unit) => {
            let age = (ulib::time::now() - st.mtime) / unit;
            cmpn(*c, age, *n)
        }
        N::Newer(t) => st.mtime > *t,
        N::Perm(c, m) => match c {
            '-' => st.mode & m == *m,
            '+' => st.mode & m != 0 || *m == 0,
            _ => st.mode & 0o7777 == *m,
        },
        N::User(u) => st.uid == *u,
        N::Group(g) => st.gid == *g,
        N::Empty => {
            if st.mode & S_IFMT == S_IFDIR {
                fs::read_dir(path)
                    .map(|v| v.iter().all(|e| e.name == "." || e.name == ".."))
                    .unwrap_or(false)
            } else {
                st.size == 0
            }
        }
        N::Print(z) => {
            cx.out.str(path);
            cx.out.write(if *z { b"\0" } else { b"\n" });
            true
        }
        N::Delete => {
            let r = if st.mode & S_IFMT == S_IFDIR {
                fs::remove_dir(path)
            } else {
                fs::remove_file(path)
            };
            if let Err(e) = r {
                eprintln!("find: cannot delete '{path}': {e}");
                cx.status = 1;
                return false;
            }
            true
        }
        N::Prune => {
            cx.prune = true;
            true
        }
        N::Quit => {
            cx.quit = true;
            true
        }
        N::Exec(cmd, batch) => {
            if *batch {
                match cx.batch.iter_mut().find(|(c, _)| c == cmd) {
                    Some((_, v)) => v.push(String::from(path)),
                    None => cx.batch.push((cmd.clone(), vec![String::from(path)])),
                }
                return true;
            }
            cx.out.flush();
            let argv: Vec<String> = cmd.iter().map(|a| a.replace("{}", path)).collect();
            run_cmd(&argv) == 0
        }
        N::Not(a) => !eval(a, path, st, cx),
        N::And(a, b) => eval(a, path, st, cx) && eval(b, path, st, cx),
        N::Or(a, b) => eval(a, path, st, cx) || eval(b, path, st, cx),
    }
}

fn walk(path: &str, depth: usize, e: &N, lim: (usize, usize, bool), cx: &mut Ctx) {
    if cx.quit {
        return;
    }
    let st = match if lim.2 {
        fs::stat(path)
    } else {
        fs::lstat(path)
    } {
        Ok(s) => s,
        Err(err) => {
            eprintln!("find: '{path}': {err}");
            cx.status = 1;
            return;
        }
    };
    let is_dir = st.mode & abi::mode::S_IFMT == abi::mode::S_IFDIR;
    cx.prune = false;
    let delete_last = matches!(e, N::Delete) || format!("{e:?}").contains("Delete");
    if depth >= lim.0 && !delete_last {
        eval(e, path, &st, cx);
    }
    let pruned = cx.prune;
    if is_dir && depth < lim.1 && !pruned {
        let mut ents: Vec<String> = match fs::read_dir(path) {
            Ok(v) => v
                .into_iter()
                .map(|d| d.name)
                .filter(|n| n != "." && n != "..")
                .collect(),
            Err(err) => {
                eprintln!("find: '{path}': {err}");
                cx.status = 1;
                Vec::new()
            }
        };
        ents.sort();
        for n in ents {
            let p = if path.ends_with('/') {
                format!("{path}{n}")
            } else {
                format!("{path}/{n}")
            };
            walk(&p, depth + 1, e, lim, cx);
        }
    }
    if depth >= lim.0 && delete_last {
        eval(e, path, &st, cx);
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut i = 1;
    let mut follow = false;
    while i < args.len() && (args[i] == "-L" || args[i] == "-H" || args[i] == "-P") {
        follow = args[i] != "-P";
        i += 1;
    }
    let mut roots = Vec::new();
    while i < args.len() && !args[i].starts_with('-') && args[i] != "!" && args[i] != "(" {
        roots.push(args[i].clone());
        i += 1;
    }
    if roots.is_empty() {
        roots.push(String::from("."));
    }
    // Global options anywhere in the expression.
    let mut expr_args: Vec<String> = Vec::new();
    let (mut mind, mut maxd) = (0usize, usize::MAX);
    let mut k = i;
    while k < args.len() {
        match args[k].as_str() {
            "-maxdepth" | "-mindepth" => {
                let v: usize = args.get(k + 1).and_then(|v| v.parse().ok()).unwrap_or(0);
                if args[k] == "-maxdepth" {
                    maxd = v;
                } else {
                    mind = v;
                }
                k += 2;
                continue;
            }
            "-depth" | "-xdev" | "-mount" | "-follow" | "-noleaf" => {}
            _ => expr_args.push(args[k].clone()),
        }
        k += 1;
    }
    let mut p = P {
        a: &expr_args,
        i: 0,
        has_action: false,
    };
    let expr = if expr_args.is_empty() {
        N::True
    } else {
        match p.or() {
            Ok(e) if p.i == expr_args.len() => e,
            Ok(_) => {
                eprintln!("find: unexpected ')'");
                return 1;
            }
            Err(e) => {
                eprintln!("find: {e}");
                return 1;
            }
        }
    };
    let expr = if p.has_action {
        expr
    } else {
        N::And(Box::new(expr), Box::new(N::Print(false)))
    };
    let mut cx = Ctx {
        out: Out::new(),
        batch: Vec::new(),
        quit: false,
        status: 0,
        prune: false,
    };
    for r in &roots {
        walk(r, 0, &expr, (mind, maxd, follow), &mut cx);
    }
    cx.out.flush();
    for (cmd, paths) in core::mem::take(&mut cx.batch) {
        for chunk in paths.chunks(200) {
            let mut argv = cmd.clone();
            argv.extend(chunk.iter().cloned());
            if run_cmd(&argv) != 0 {
                cx.status = 1;
            }
        }
    }
    cx.status
}
