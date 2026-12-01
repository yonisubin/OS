//! sed: stream editor.
//! Commands: s y p P d D n N g G h H x a i c = l q Q b t T : { } !
//! Addresses: N, $, /re/, \cREc, first~step, A,B, A,+N; options -n -e
//! -f -E/-r -i[SUFFIX] -s.
#![no_std]
#![no_main]

use apps::Out;
use textkit::regex::Regex;
use ulib::prelude::*;

#[derive(Clone)]
enum Addr {
    Line(usize),
    Last,
    Re(Option<Regex>),
    Step(usize, usize),
}

enum Addr2 {
    None,
    To(Addr),
    Plus(usize),
}

enum Cmd {
    Subst {
        re: Option<Regex>,
        rep: String,
        global: bool,
        nth: usize,
        print: bool,
        wfile: Option<String>,
    },
    Trans(Vec<char>, Vec<char>),
    Simple(char),
    Text(char, String),
    Quit(char, i32),
    Branch(char, String),
    Label(String),
    Block(usize),
    EndBlock,
    Write(String),
    Read(String),
}

struct Inst {
    a1: Option<Addr>,
    a2: Addr2,
    neg: bool,
    cmd: Cmd,
    /// Range state: currently inside the range, and its end line for +N.
    active: bool,
    end_line: usize,
}

struct Parser<'a> {
    s: Vec<char>,
    i: usize,
    ere: bool,
    _p: core::marker::PhantomData<&'a ()>,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }
    fn ws(&mut self) {
        while self.peek().is_some_and(|c| c == ' ' || c == '\t') {
            self.i += 1;
        }
    }
    fn number(&mut self) -> Option<usize> {
        let st = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        if self.i == st {
            return None;
        }
        self.s[st..self.i].iter().collect::<String>().parse().ok()
    }
    /// Reads up to an unescaped `delim`; `\delim` becomes `delim`, and `\n`
    /// a newline.
    fn delimited(&mut self, delim: char, keep_escapes: bool) -> Result<String, String> {
        let mut out = String::new();
        loop {
            let Some(c) = self.peek() else {
                return Err(format!("unterminated `{delim}'"));
            };
            self.i += 1;
            if c == delim {
                return Ok(out);
            }
            if c == '\\' {
                let Some(n) = self.peek() else {
                    return Err(String::from("trailing backslash"));
                };
                self.i += 1;
                if n == delim {
                    out.push(n);
                } else if n == 'n' && !keep_escapes {
                    out.push('\n');
                } else {
                    out.push('\\');
                    out.push(n);
                }
            } else {
                out.push(c);
            }
        }
    }
    fn regex(&mut self, delim: char, icase: bool) -> Result<Option<Regex>, String> {
        let p = self.delimited(delim, true)?;
        if p.is_empty() {
            return Ok(None); // reuse the last regex
        }
        let p = p.replace("\\n", "\n");
        Regex::new(&p, self.ere, icase)
            .map(Some)
            .map_err(|e| e.to_string())
    }
    fn addr(&mut self) -> Result<Option<Addr>, String> {
        match self.peek() {
            Some('$') => {
                self.i += 1;
                Ok(Some(Addr::Last))
            }
            Some('/') => {
                self.i += 1;
                Ok(Some(Addr::Re(self.regex('/', false)?)))
            }
            Some('\\') => {
                self.i += 1;
                let d = self.peek().ok_or("bad address")?;
                self.i += 1;
                Ok(Some(Addr::Re(self.regex(d, false)?)))
            }
            Some(c) if c.is_ascii_digit() => {
                let n = self.number().unwrap();
                if self.peek() == Some('~') {
                    self.i += 1;
                    let step = self.number().unwrap_or(0);
                    return Ok(Some(Addr::Step(n, step)));
                }
                Ok(Some(Addr::Line(n)))
            }
            _ => Ok(None),
        }
    }
    /// Text argument of a/i/c: `a\` newline text, or `a text`.
    fn text(&mut self) -> String {
        self.ws();
        if self.peek() == Some('\\') {
            self.i += 1;
            if self.peek() == Some('\n') {
                self.i += 1;
            }
        }
        let mut out = String::new();
        while let Some(c) = self.peek() {
            self.i += 1;
            if c == '\\' {
                match self.peek() {
                    Some('\n') => {
                        out.push('\n');
                        self.i += 1;
                    }
                    Some(n) => {
                        out.push(n);
                        self.i += 1;
                    }
                    None => {}
                }
                continue;
            }
            if c == '\n' {
                break;
            }
            out.push(c);
        }
        out
    }
    fn word(&mut self) -> String {
        self.ws();
        let st = self.i;
        while self
            .peek()
            .is_some_and(|c| c != '\n' && c != ';' && c != '}')
        {
            self.i += 1;
        }
        self.s[st..self.i].iter().collect::<String>().trim().into()
    }
    fn filename(&mut self) -> String {
        self.ws();
        let st = self.i;
        while self.peek().is_some_and(|c| c != '\n') {
            self.i += 1;
        }
        self.s[st..self.i].iter().collect()
    }

    fn parse(&mut self, prog: &mut Vec<Inst>) -> Result<(), String> {
        let mut open: Vec<usize> = Vec::new();
        loop {
            while self.peek().is_some_and(|c| c.is_whitespace() || c == ';') {
                self.i += 1;
            }
            if self.peek().is_none() {
                break;
            }
            if self.peek() == Some('#') {
                while self.peek().is_some_and(|c| c != '\n') {
                    self.i += 1;
                }
                continue;
            }
            let a1 = self.addr()?;
            let mut a2 = Addr2::None;
            if a1.is_some() && self.peek() == Some(',') {
                self.i += 1;
                if self.peek() == Some('+') {
                    self.i += 1;
                    a2 = Addr2::Plus(self.number().ok_or("expected number after +")?);
                } else {
                    a2 = Addr2::To(self.addr()?.ok_or("expected address after ,")?);
                }
            }
            self.ws();
            let mut neg = false;
            while self.peek() == Some('!') {
                neg = true;
                self.i += 1;
                self.ws();
            }
            let c = self.peek().ok_or("missing command")?;
            self.i += 1;
            let cmd = match c {
                '{' => {
                    open.push(prog.len());
                    Cmd::Block(0)
                }
                '}' => {
                    let start = open.pop().ok_or("unexpected `}'")?;
                    let end = prog.len();
                    if let Cmd::Block(e) = &mut prog[start].cmd {
                        *e = end;
                    }
                    Cmd::EndBlock
                }
                's' => {
                    let d = self.peek().ok_or("unterminated `s' command")?;
                    self.i += 1;
                    let pat = self.delimited(d, true)?;
                    let rep = self.delimited(d, true)?;
                    let (mut global, mut nth, mut print, mut icase, mut wfile) =
                        (false, 1, false, false, None);
                    loop {
                        match self.peek() {
                            Some('g') => global = true,
                            Some('p') => print = true,
                            Some('i') | Some('I') => icase = true,
                            Some('w') => {
                                self.i += 1;
                                wfile = Some(self.filename());
                                break;
                            }
                            Some(d) if d.is_ascii_digit() => {
                                nth = self.number().unwrap();
                                continue;
                            }
                            _ => break,
                        }
                        self.i += 1;
                    }
                    let re = if pat.is_empty() {
                        None
                    } else {
                        Some(
                            Regex::new(&pat.replace("\\n", "\n"), self.ere, icase)
                                .map_err(|e| e.to_string())?,
                        )
                    };
                    Cmd::Subst {
                        re,
                        rep,
                        global,
                        nth,
                        print,
                        wfile,
                    }
                }
                'y' => {
                    let d = self.peek().ok_or("unterminated `y' command")?;
                    self.i += 1;
                    let a: Vec<char> = self.delimited(d, false)?.chars().collect();
                    let b: Vec<char> = self.delimited(d, false)?.chars().collect();
                    if a.len() != b.len() {
                        return Err(String::from(
                            "strings for `y' command are different lengths",
                        ));
                    }
                    Cmd::Trans(a, b)
                }
                'a' | 'i' | 'c' => Cmd::Text(c, self.text()),
                'q' | 'Q' => {
                    self.ws();
                    Cmd::Quit(c, self.number().unwrap_or(0) as i32)
                }
                'b' | 't' | 'T' => Cmd::Branch(c, self.word()),
                ':' => Cmd::Label(self.word()),
                'w' => Cmd::Write(self.filename()),
                'r' => Cmd::Read(self.filename()),
                'p' | 'P' | 'd' | 'D' | 'n' | 'N' | 'g' | 'G' | 'h' | 'H' | 'x' | '=' | 'l'
                | 'z' => Cmd::Simple(c),
                _ => return Err(format!("unknown command: `{c}'")),
            };
            prog.push(Inst {
                a1,
                a2,
                neg,
                cmd,
                active: false,
                end_line: 0,
            });
        }
        if !open.is_empty() {
            return Err(String::from("unmatched `{'"));
        }
        Ok(())
    }
}

struct Sed {
    prog: Vec<Inst>,
    quiet: bool,
    last_re: Option<Regex>,
    hold: String,
    out: Out,
    files: Vec<(String, Vec<u8>)>,
}

impl Sed {
    fn re_match(&mut self, re: &Option<Regex>, s: &str) -> bool {
        let r = match re {
            Some(r) => {
                self.last_re = Some(r.clone());
                r
            }
            None => match &self.last_re {
                Some(r) => r,
                None => return false,
            },
        };
        r.is_match(s)
    }

    fn addr_match(&mut self, a: &Addr, line: usize, last: bool, ps: &str) -> bool {
        match a {
            Addr::Line(n) => *n == line,
            Addr::Last => last,
            Addr::Re(r) => self.re_match(r, ps),
            Addr::Step(f, s) => {
                if *s == 0 {
                    line == *f
                } else {
                    line >= *f && (line - f).is_multiple_of(*s)
                }
            }
        }
    }

    fn selected(&mut self, idx: usize, line: usize, last: bool, ps: &str) -> bool {
        let (a1, neg) = match &self.prog[idx].a1 {
            None => return !self.prog[idx].neg,
            Some(a) => (a.clone(), self.prog[idx].neg),
        };
        let hit = match &self.prog[idx].a2 {
            Addr2::None => self.addr_match(&a1, line, last, ps),
            _ => {
                if self.prog[idx].active {
                    let done = match &self.prog[idx].a2 {
                        Addr2::Plus(_) => line >= self.prog[idx].end_line,
                        Addr2::To(Addr::Line(n)) => line >= *n,
                        Addr2::To(a) => {
                            let a = a.clone();
                            self.addr_match(&a, line, last, ps)
                        }
                        Addr2::None => true,
                    };
                    if done {
                        self.prog[idx].active = false;
                    }
                    true
                } else if self.addr_match(&a1, line, last, ps) {
                    let (active, end) = match &self.prog[idx].a2 {
                        Addr2::Plus(n) => (*n > 0, line + n),
                        Addr2::To(Addr::Line(n)) => (*n > line, 0),
                        Addr2::To(_) => (true, 0),
                        Addr2::None => (false, 0),
                    };
                    self.prog[idx].active = active;
                    self.prog[idx].end_line = end;
                    true
                } else {
                    false
                }
            }
        };
        hit != neg
    }

    fn write_file(&mut self, name: &str, text: &str) {
        if name == "/dev/stdout" {
            self.out.line(text);
            return;
        }
        if let Some(f) = self.files.iter_mut().find(|(n, _)| n == name) {
            f.1.extend_from_slice(text.as_bytes());
            f.1.push(b'\n');
        } else {
            let mut d = Vec::from(text.as_bytes());
            d.push(b'\n');
            self.files.push((String::from(name), d));
        }
    }

    /// Runs the script over `lines`; returns the exit code if `q` was used.
    fn run(&mut self, lines: &[String], line_no: &mut usize, total_last: bool) -> Option<i32> {
        let mut li = 0;
        let mut quit = None;
        while li < lines.len() {
            let mut ps = lines[li].clone();
            li += 1;
            *line_no += 1;
            let mut append: Vec<String> = Vec::new();
            let mut tflag = false;
            let mut pc = 0;
            let mut autoprint = !self.quiet;
            let mut restart = false;
            'cycle: while pc < self.prog.len() {
                let last = total_last && li == lines.len();
                if !self.selected(pc, *line_no, last, &ps) {
                    if let Cmd::Block(end) = self.prog[pc].cmd {
                        pc = end + 1;
                        continue;
                    }
                    pc += 1;
                    continue;
                }
                match &self.prog[pc].cmd {
                    Cmd::Block(_) | Cmd::EndBlock | Cmd::Label(_) => {}
                    Cmd::Subst {
                        re,
                        rep,
                        global,
                        nth,
                        print,
                        wfile,
                    } => {
                        let r = match re {
                            Some(r) => {
                                self.last_re = Some(r.clone());
                                r.clone()
                            }
                            None => match &self.last_re {
                                Some(r) => r.clone(),
                                None => {
                                    eprintln!("sed: no previous regular expression");
                                    return Some(1);
                                }
                            },
                        };
                        let (rep, global, nth, print, wfile) =
                            (rep.clone(), *global, *nth, *print, wfile.clone());
                        let (new, changed) = r.replace(&ps, &rep, global, nth);
                        if changed {
                            ps = new;
                            tflag = true;
                            if print {
                                self.out.line(&ps);
                            }
                            if let Some(w) = wfile {
                                let p = ps.clone();
                                self.write_file(&w, &p);
                            }
                        }
                    }
                    Cmd::Trans(a, b) => {
                        ps = ps
                            .chars()
                            .map(|c| a.iter().position(|&x| x == c).map_or(c, |i| b[i]))
                            .collect();
                    }
                    Cmd::Text(k, t) => match k {
                        'a' => append.push(t.clone()),
                        'i' => self.out.line(t),
                        _ => {
                            // c: print the text at the end of a range only.
                            let in_range = !matches!(self.prog[pc].a2, Addr2::None);
                            if !in_range || !self.prog[pc].active {
                                self.out.line(t);
                            }
                            autoprint = false;
                            break 'cycle;
                        }
                    },
                    Cmd::Quit(k, code) => {
                        quit = Some(*code);
                        if *k == 'Q' {
                            autoprint = false;
                        }
                        break 'cycle;
                    }
                    Cmd::Branch(k, label) => {
                        let jump = match k {
                            'b' => true,
                            't' => tflag,
                            _ => !tflag,
                        };
                        if *k != 'b' {
                            tflag = false;
                        }
                        if jump {
                            if label.is_empty() {
                                break 'cycle;
                            }
                            let l = label.clone();
                            match self
                                .prog
                                .iter()
                                .position(|i| matches!(&i.cmd, Cmd::Label(x) if *x == l))
                            {
                                Some(p) => {
                                    pc = p;
                                    continue;
                                }
                                None => {
                                    eprintln!("sed: can't find label for jump to `{l}'");
                                    return Some(1);
                                }
                            }
                        }
                    }
                    Cmd::Write(f) => {
                        let (f, p) = (f.clone(), ps.clone());
                        self.write_file(&f, &p);
                    }
                    Cmd::Read(f) => {
                        if let Ok(t) = fs::read_to_string(f) {
                            append.push(String::from(t.trim_end_matches('\n')));
                        }
                    }
                    Cmd::Simple(c) => match c {
                        'p' => self.out.line(&ps),
                        'P' => self.out.line(ps.split('\n').next().unwrap_or("")),
                        'd' => {
                            autoprint = false;
                            break 'cycle;
                        }
                        'D' => {
                            if let Some(i) = ps.find('\n') {
                                ps = String::from(&ps[i + 1..]);
                                restart = true;
                            }
                            autoprint = false;
                            break 'cycle;
                        }
                        'n' => {
                            if li >= lines.len() {
                                if self.quiet {
                                    autoprint = false;
                                }
                                break 'cycle;
                            }
                            if !self.quiet {
                                self.out.line(&ps);
                            }
                            for a in append.drain(..) {
                                self.out.line(&a);
                            }
                            ps = lines[li].clone();
                            li += 1;
                            *line_no += 1;
                        }
                        'N' => {
                            if li >= lines.len() {
                                break 'cycle;
                            }
                            ps.push('\n');
                            ps.push_str(&lines[li]);
                            li += 1;
                            *line_no += 1;
                        }
                        'g' => ps = self.hold.clone(),
                        'G' => {
                            ps.push('\n');
                            ps.push_str(&self.hold);
                        }
                        'h' => self.hold = ps.clone(),
                        'H' => {
                            self.hold.push('\n');
                            self.hold.push_str(&ps);
                        }
                        'x' => core::mem::swap(&mut ps, &mut self.hold),
                        'z' => ps.clear(),
                        '=' => self.out.line(&format!("{line_no}")),
                        'l' => {
                            let mut s = String::new();
                            for ch in ps.chars() {
                                match ch {
                                    '\\' => s.push_str("\\\\"),
                                    '\n' => s.push_str("\\n"),
                                    '\t' => s.push_str("\\t"),
                                    c if (c as u32) < 32 || c as u32 == 127 => {
                                        s.push_str(&format!("\\{:03o}", c as u32))
                                    }
                                    c => s.push(c),
                                }
                            }
                            s.push('$');
                            self.out.line(&s);
                        }
                        _ => {}
                    },
                }
                pc += 1;
            }
            if autoprint {
                self.out.line(&ps);
            }
            for a in append {
                self.out.line(&a);
            }
            if restart && quit.is_none() {
                // D: run the cycle again on what is left, without reading.
                let mut rest = vec![ps];
                rest.extend_from_slice(&lines[li..]);
                *line_no -= 1;
                return self.run(&rest, line_no, total_last);
            }
            if quit.is_some() {
                return quit;
            }
        }
        None
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut scripts: Vec<String> = Vec::new();
    let mut files: Vec<String> = Vec::new();
    let (mut quiet, mut ere, mut in_place, mut separate) = (false, false, None::<String>, false);
    let mut i = 1;
    let mut only_files = false;
    while i < args.len() {
        let a = &args[i];
        i += 1;
        if only_files || !a.starts_with('-') || a == "-" {
            files.push(a.clone());
            continue;
        }
        match a.as_str() {
            "--" => only_files = true,
            "-n" | "--quiet" | "--silent" => quiet = true,
            "-E" | "-r" | "--regexp-extended" => ere = true,
            "-s" => separate = true,
            "-e" => {
                scripts.push(args.get(i).cloned().unwrap_or_default());
                i += 1;
            }
            "-f" => {
                let f = args.get(i).cloned().unwrap_or_default();
                i += 1;
                match fs::read_to_string(&f) {
                    Ok(t) => scripts.push(t),
                    Err(e) => {
                        eprintln!("sed: {f}: {e}");
                        return 1;
                    }
                }
            }
            s if s.starts_with("-i") => {
                in_place = Some(String::from(&s[2..]));
                separate = true;
            }
            s if s.starts_with("-e") => scripts.push(String::from(&s[2..])),
            s if s.len() > 2 && s[1..].chars().all(|c| "nEsr".contains(c)) => {
                for c in s[1..].chars() {
                    match c {
                        'n' => quiet = true,
                        's' => separate = true,
                        _ => ere = true,
                    }
                }
            }
            s => {
                eprintln!("sed: unknown option {s}");
                return 1;
            }
        }
    }
    if scripts.is_empty() {
        if files.is_empty() {
            eprintln!("usage: sed [-nE] [-e script] [-f file] [-i] script [file...]");
            return 1;
        }
        scripts.push(files.remove(0));
    }
    let src = scripts.join("\n");
    let mut prog = Vec::new();
    let mut p = Parser {
        s: src.chars().collect(),
        i: 0,
        ere,
        _p: core::marker::PhantomData,
    };
    if let Err(e) = p.parse(&mut prog) {
        eprintln!("sed: -e expression #1: {e}");
        return 1;
    }
    let mut sed = Sed {
        prog,
        quiet,
        last_re: None,
        hold: String::new(),
        out: Out::new(),
        files: Vec::new(),
    };
    if files.is_empty() {
        files.push(String::from("-"));
    }
    let mut status = 0;
    let mut line_no = 0;
    let load = |f: &str| -> Option<Vec<String>> {
        match apps::read_input(f) {
            Ok(d) => Some(
                apps::lines(&d)
                    .iter()
                    .map(|l| String::from_utf8_lossy(l).into_owned())
                    .collect(),
            ),
            Err(e) => {
                eprintln!("sed: {f}: {e}");
                None
            }
        }
    };
    if separate {
        for f in &files {
            let Some(lines) = load(f) else {
                status = 2;
                continue;
            };
            line_no = 0;
            if in_place.is_some() {
                sed.out.flush();
                sed.out = Out::capture();
            }
            let code = sed.run(&lines, &mut line_no, true);
            if in_place.is_some() {
                let text = sed.out.take();
                sed.out = Out::new();
                if let Some(suffix) = &in_place {
                    if !suffix.is_empty() {
                        let _ = fs::write(&format!("{f}{suffix}"), lines.join("\n").as_bytes());
                    }
                    if let Err(e) = fs::write(f, &text) {
                        eprintln!("sed: {f}: {e}");
                        status = 4;
                    }
                }
            }
            if let Some(c) = code {
                status = c;
                break;
            }
        }
    } else {
        let mut all = Vec::new();
        for f in &files {
            match load(f) {
                Some(l) => all.extend(l),
                None => status = 2,
            }
        }
        if let Some(c) = sed.run(&all, &mut line_no, true) {
            status = c;
        }
    }
    for (name, data) in core::mem::take(&mut sed.files) {
        if let Err(e) = fs::write(&name, &data) {
            eprintln!("sed: {name}: {e}");
        }
    }
    status
}
