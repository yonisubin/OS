//! `sh`: the Rux32 shell.
//!
//! Supports pipelines, redirections (`<`, `>`, `>>`, `2>`, `2>&1`, `&>`),
//! `;`, `&`, `&&`, `||`, `!`, `{ }` and `( )` groups, `if`/`while`/`until`/
//! `for`, variables (`$X`, `${X}`, `$?`, `$$`, `$!`, `$#`, `$1`..), quoting,
//! `$(...)` command substitution, `$((...))` arithmetic, globbing and job
//! control (`jobs`, `fg`, `bg`, Ctrl-C, Ctrl-Z).

#![no_std]
#![no_main]

extern crate alloc;

use abi::signal::*;
use abi::wait::*;
use alloc::collections::BTreeMap;
use ulib::prelude::*;
use ulib::signal::{self as sig, Handler};

// ---------------------------------------------------------------------------
// Lexer

#[derive(Debug, Clone, PartialEq)]
enum Part {
    /// Literal text; `true` if quoted (no splitting or globbing).
    Lit(String, bool),
    /// `$NAME`; `true` if inside double quotes.
    Var(String, bool),
    /// `$(...)` command substitution.
    Cmd(String, bool),
    /// `$((...))` arithmetic.
    Arith(String, bool),
}

type Word = Vec<Part>;

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Word(Word),
    Op(&'static str),
    /// Redirection: (fd, kind, target word or fd for dups)
    Redir(i32, &'static str, Option<Word>, i32),
    Newline,
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

struct Lexer<'a> {
    s: &'a [u8],
    i: usize,
}

impl Lexer<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }
    fn peek_at(&self, k: usize) -> Option<u8> {
        self.s.get(self.i + k).copied()
    }

    /// Reads a balanced `(...)` body after the opening paren(s).
    fn balanced(&mut self, depth0: i32) -> Result<String, String> {
        let start = self.i;
        let mut depth = depth0;
        let mut quote: Option<u8> = None;
        while let Some(c) = self.peek() {
            self.i += 1;
            match quote {
                Some(q) => {
                    if c == q {
                        quote = None;
                    } else if c == b'\\' && q == b'"' {
                        self.i += 1;
                    }
                }
                None => match c {
                    b'\'' | b'"' => quote = Some(c),
                    b'\\' => self.i += 1,
                    b'(' => depth += 1,
                    b')' => {
                        depth -= 1;
                        if depth == 0 {
                            let end = self.i - 1;
                            return Ok(String::from_utf8_lossy(&self.s[start..end]).into_owned());
                        }
                    }
                    _ => {}
                },
            }
        }
        Err(String::from("unterminated $("))
    }

    fn dollar(&mut self, quoted: bool, parts: &mut Word) -> Result<(), String> {
        // at '$'
        self.i += 1;
        match self.peek() {
            Some(b'(') if self.peek_at(1) == Some(b'(') => {
                self.i += 2;
                let body = self.balanced(2)?;
                // body ends with the first ')' of '))'
                let body = body.strip_suffix(')').unwrap_or(&body).to_string();
                parts.push(Part::Arith(body, quoted));
            }
            Some(b'(') => {
                self.i += 1;
                let body = self.balanced(1)?;
                parts.push(Part::Cmd(body, quoted));
            }
            Some(b'{') => {
                self.i += 1;
                let start = self.i;
                while self.peek().is_some_and(|c| c != b'}') {
                    self.i += 1;
                }
                let name = String::from_utf8_lossy(&self.s[start..self.i]).into_owned();
                self.i += 1;
                parts.push(Part::Var(name, quoted));
            }
            Some(c)
                if matches!(c, b'?' | b'$' | b'!' | b'#' | b'@' | b'*') || c.is_ascii_digit() =>
            {
                self.i += 1;
                parts.push(Part::Var(String::from(c as char), quoted));
            }
            Some(c) if is_name_char(c as char) => {
                let start = self.i;
                while self.peek().is_some_and(|c| is_name_char(c as char)) {
                    self.i += 1;
                }
                let name = String::from_utf8_lossy(&self.s[start..self.i]).into_owned();
                parts.push(Part::Var(name, quoted));
            }
            _ => parts.push(Part::Lit(String::from("$"), quoted)),
        }
        Ok(())
    }

    fn word(&mut self) -> Result<Word, String> {
        let mut parts: Word = Vec::new();
        let mut lit = String::new();
        let flush = |lit: &mut String, parts: &mut Word, q: bool| {
            if !lit.is_empty() {
                parts.push(Part::Lit(core::mem::take(lit), q));
            }
        };
        while let Some(c) = self.peek() {
            match c {
                b' ' | b'\t' | b'\n' | b';' | b'&' | b'|' | b'<' | b'>' | b'(' | b')' => break,
                b'\\' => {
                    self.i += 1;
                    if let Some(n) = self.peek() {
                        flush(&mut lit, &mut parts, false);
                        parts.push(Part::Lit(String::from(n as char), true));
                        self.i += 1;
                    }
                }
                b'\'' => {
                    flush(&mut lit, &mut parts, false);
                    self.i += 1;
                    let start = self.i;
                    while self.peek().is_some_and(|c| c != b'\'') {
                        self.i += 1;
                    }
                    if self.peek().is_none() {
                        return Err(String::from("unterminated '"));
                    }
                    let s = String::from_utf8_lossy(&self.s[start..self.i]).into_owned();
                    parts.push(Part::Lit(s, true));
                    self.i += 1;
                }
                b'"' => {
                    flush(&mut lit, &mut parts, false);
                    self.i += 1;
                    // Mark an empty quoted string so "" yields a field.
                    parts.push(Part::Lit(String::new(), true));
                    let mut q = String::new();
                    loop {
                        match self.peek() {
                            None => return Err(String::from("unterminated \"")),
                            Some(b'"') => {
                                self.i += 1;
                                break;
                            }
                            Some(b'\\') => {
                                self.i += 1;
                                if let Some(n) = self.peek() {
                                    if !matches!(n, b'$' | b'"' | b'\\' | b'`' | b'\n') {
                                        q.push('\\');
                                    }
                                    q.push(n as char);
                                    self.i += 1;
                                }
                            }
                            Some(b'$') => {
                                if !q.is_empty() {
                                    parts.push(Part::Lit(core::mem::take(&mut q), true));
                                }
                                self.dollar(true, &mut parts)?;
                            }
                            Some(_) => {
                                // Take a whole UTF-8 sequence.
                                let start = self.i;
                                self.i += 1;
                                while self.peek().is_some_and(|b| b & 0xc0 == 0x80) {
                                    self.i += 1;
                                }
                                q.push_str(&String::from_utf8_lossy(&self.s[start..self.i]));
                            }
                        }
                    }
                    if !q.is_empty() {
                        parts.push(Part::Lit(q, true));
                    }
                }
                b'$' => {
                    flush(&mut lit, &mut parts, false);
                    self.dollar(false, &mut parts)?;
                }
                _ => {
                    let start = self.i;
                    self.i += 1;
                    while self.peek().is_some_and(|b| b & 0xc0 == 0x80) {
                        self.i += 1;
                    }
                    lit.push_str(&String::from_utf8_lossy(&self.s[start..self.i]));
                }
            }
        }
        flush(&mut lit, &mut parts, false);
        Ok(parts)
    }

    fn tokens(&mut self) -> Result<Vec<Tok>, String> {
        let mut out = Vec::new();
        loop {
            while self.peek().is_some_and(|c| c == b' ' || c == b'\t') {
                self.i += 1;
            }
            let Some(c) = self.peek() else { break };
            let two = (c, self.peek_at(1));
            match two {
                (b'#', _) => {
                    while self.peek().is_some_and(|c| c != b'\n') {
                        self.i += 1;
                    }
                }
                (b'\n', _) => {
                    self.i += 1;
                    out.push(Tok::Newline);
                }
                (b'&', Some(b'&')) => {
                    self.i += 2;
                    out.push(Tok::Op("&&"));
                }
                (b'|', Some(b'|')) => {
                    self.i += 2;
                    out.push(Tok::Op("||"));
                }
                (b';', Some(b';')) => {
                    self.i += 2;
                    out.push(Tok::Op(";;"));
                }
                (b'&', Some(b'>')) => {
                    self.i += 2;
                    let append = self.peek() == Some(b'>');
                    if append {
                        self.i += 1;
                    }
                    let w = self.redir_target()?;
                    out.push(Tok::Redir(1, if append { ">>" } else { ">" }, Some(w), 0));
                    out.push(Tok::Redir(2, ">&", None, 1));
                }
                (b'&', _) | (b';', _) | (b'|', _) | (b'(', _) | (b')', _) => {
                    self.i += 1;
                    out.push(Tok::Op(match c {
                        b'&' => "&",
                        b';' => ";",
                        b'|' => "|",
                        b'(' => "(",
                        _ => ")",
                    }));
                }
                (b'<', _) | (b'>', _) => out.push(self.redir(None)?),
                (d, Some(b'>')) | (d, Some(b'<')) if d.is_ascii_digit() => {
                    self.i += 1;
                    let fd = (d - b'0') as i32;
                    out.push(self.redir(Some(fd))?);
                }
                _ => {
                    let w = self.word()?;
                    if w.is_empty() {
                        return Err(format!("unexpected character '{}'", c as char));
                    }
                    out.push(Tok::Word(w));
                }
            }
        }
        Ok(out)
    }

    fn redir_target(&mut self) -> Result<Word, String> {
        while self.peek().is_some_and(|c| c == b' ' || c == b'\t') {
            self.i += 1;
        }
        let w = self.word()?;
        if w.is_empty() {
            return Err(String::from("missing redirection target"));
        }
        Ok(w)
    }

    fn redir(&mut self, fd: Option<i32>) -> Result<Tok, String> {
        let c = self.peek().unwrap();
        self.i += 1;
        if c == b'<' {
            let w = self.redir_target()?;
            return Ok(Tok::Redir(fd.unwrap_or(0), "<", Some(w), 0));
        }
        let fd = fd.unwrap_or(1);
        if self.peek() == Some(b'>') {
            self.i += 1;
            let w = self.redir_target()?;
            return Ok(Tok::Redir(fd, ">>", Some(w), 0));
        }
        if self.peek() == Some(b'&') {
            self.i += 1;
            let d = self.peek().ok_or("bad >&")?;
            if !d.is_ascii_digit() {
                return Err(String::from("bad >& target"));
            }
            self.i += 1;
            return Ok(Tok::Redir(fd, ">&", None, (d - b'0') as i32));
        }
        let w = self.redir_target()?;
        Ok(Tok::Redir(fd, ">", Some(w), 0))
    }
}

// ---------------------------------------------------------------------------
// Parser

#[derive(Debug, Clone)]
struct Redir {
    fd: i32,
    kind: &'static str,
    target: Option<Word>,
    dup: i32,
}

#[derive(Debug, Clone)]
enum Cmd {
    Simple {
        assigns: Vec<(String, Word)>,
        words: Vec<Word>,
        redirs: Vec<Redir>,
    },
    Pipeline(Vec<Cmd>, bool),
    And(Box<Cmd>, Box<Cmd>),
    Or(Box<Cmd>, Box<Cmd>),
    /// Commands with a "run in background" flag.
    List(Vec<(Cmd, bool)>),
    If(Vec<(Cmd, Cmd)>, Option<Box<Cmd>>),
    While(Box<Cmd>, Box<Cmd>, bool),
    For(String, Vec<Word>, Box<Cmd>),
    Group(Box<Cmd>, bool, Vec<Redir>),
}

struct Parser {
    toks: Vec<Tok>,
    i: usize,
}

fn word_lit(w: &Word) -> Option<String> {
    let mut s = String::new();
    for p in w {
        match p {
            Part::Lit(t, false) => s.push_str(t),
            _ => return None,
        }
    }
    Some(s)
}

const KEYWORDS: &[&str] = &[
    "if", "then", "elif", "else", "fi", "while", "until", "do", "done", "for", "in", "{", "}", "!",
];

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.i)
    }

    fn is_kw(&self, kw: &str) -> bool {
        matches!(self.peek(), Some(Tok::Word(w)) if word_lit(w).as_deref() == Some(kw))
    }

    fn expect_kw(&mut self, kw: &str) -> Result<(), String> {
        self.skip_newlines();
        if self.is_kw(kw) {
            self.i += 1;
            Ok(())
        } else {
            Err(format!("syntax error: expected '{kw}'"))
        }
    }

    fn skip_newlines(&mut self) {
        while matches!(self.peek(), Some(Tok::Newline) | Some(Tok::Op(";"))) {
            self.i += 1;
        }
    }

    /// list := and_or ((';' | '&' | newline) and_or)*  — stops at keywords
    /// in `stop` or `)`.
    fn list(&mut self, stop: &[&str]) -> Result<Cmd, String> {
        let mut items = Vec::new();
        loop {
            self.skip_newlines();
            match self.peek() {
                None => break,
                Some(Tok::Op(")")) => break,
                Some(Tok::Word(w)) if word_lit(w).is_some_and(|s| stop.contains(&s.as_str())) => {
                    break
                }
                _ => {}
            }
            let c = self.and_or()?;
            let bg = matches!(self.peek(), Some(Tok::Op("&")));
            if bg || matches!(self.peek(), Some(Tok::Op(";")) | Some(Tok::Newline)) {
                self.i += 1;
            }
            items.push((c, bg));
        }
        Ok(Cmd::List(items))
    }

    fn and_or(&mut self) -> Result<Cmd, String> {
        let mut left = self.pipeline()?;
        loop {
            match self.peek() {
                Some(Tok::Op("&&")) => {
                    self.i += 1;
                    self.skip_newlines();
                    left = Cmd::And(Box::new(left), Box::new(self.pipeline()?));
                }
                Some(Tok::Op("||")) => {
                    self.i += 1;
                    self.skip_newlines();
                    left = Cmd::Or(Box::new(left), Box::new(self.pipeline()?));
                }
                _ => return Ok(left),
            }
        }
    }

    fn pipeline(&mut self) -> Result<Cmd, String> {
        let negate = self.is_kw("!");
        if negate {
            self.i += 1;
        }
        let mut cmds = vec![self.command()?];
        while matches!(self.peek(), Some(Tok::Op("|"))) {
            self.i += 1;
            self.skip_newlines();
            cmds.push(self.command()?);
        }
        Ok(Cmd::Pipeline(cmds, negate))
    }

    fn redirs(&mut self) -> Vec<Redir> {
        let mut r = Vec::new();
        while let Some(Tok::Redir(fd, kind, target, dup)) = self.peek().cloned() {
            self.i += 1;
            r.push(Redir {
                fd,
                kind,
                target,
                dup,
            });
        }
        r
    }

    fn command(&mut self) -> Result<Cmd, String> {
        if self.is_kw("if") {
            self.i += 1;
            let mut arms = Vec::new();
            let cond = self.list(&["then"])?;
            self.expect_kw("then")?;
            let body = self.list(&["elif", "else", "fi"])?;
            arms.push((cond, body));
            let mut els = None;
            loop {
                self.skip_newlines();
                if self.is_kw("elif") {
                    self.i += 1;
                    let c = self.list(&["then"])?;
                    self.expect_kw("then")?;
                    let b = self.list(&["elif", "else", "fi"])?;
                    arms.push((c, b));
                } else if self.is_kw("else") {
                    self.i += 1;
                    els = Some(Box::new(self.list(&["fi"])?));
                } else {
                    break;
                }
            }
            self.expect_kw("fi")?;
            return Ok(Cmd::If(arms, els));
        }
        if self.is_kw("while") || self.is_kw("until") {
            let until = self.is_kw("until");
            self.i += 1;
            let cond = self.list(&["do"])?;
            self.expect_kw("do")?;
            let body = self.list(&["done"])?;
            self.expect_kw("done")?;
            return Ok(Cmd::While(Box::new(cond), Box::new(body), until));
        }
        if self.is_kw("for") {
            self.i += 1;
            let var = match self.peek() {
                Some(Tok::Word(w)) => word_lit(w).ok_or("bad for variable")?,
                _ => return Err(String::from("syntax error: for needs a variable")),
            };
            self.i += 1;
            let mut items = Vec::new();
            self.skip_newlines_only();
            if self.is_kw("in") {
                self.i += 1;
                while let Some(Tok::Word(w)) = self.peek() {
                    items.push(w.clone());
                    self.i += 1;
                }
            } else {
                items.push(vec![Part::Var(String::from("@"), false)]);
            }
            self.expect_kw("do")?;
            let body = self.list(&["done"])?;
            self.expect_kw("done")?;
            return Ok(Cmd::For(var, items, Box::new(body)));
        }
        if self.is_kw("{") {
            self.i += 1;
            let body = self.list(&["}"])?;
            self.expect_kw("}")?;
            let r = self.redirs();
            return Ok(Cmd::Group(Box::new(body), false, r));
        }
        if matches!(self.peek(), Some(Tok::Op("("))) {
            self.i += 1;
            let body = self.list(&[])?;
            if !matches!(self.peek(), Some(Tok::Op(")"))) {
                return Err(String::from("syntax error: expected ')'"));
            }
            self.i += 1;
            let r = self.redirs();
            return Ok(Cmd::Group(Box::new(body), true, r));
        }
        let mut assigns = Vec::new();
        let mut words = Vec::new();
        let mut redirs = Vec::new();
        loop {
            match self.peek().cloned() {
                Some(Tok::Word(w)) => {
                    if words.is_empty() {
                        if let Some(Part::Lit(first, false)) = w.first() {
                            if let Some(eq) = first.find('=') {
                                let name = &first[..eq];
                                if !name.is_empty() && name.chars().all(is_name_char) {
                                    let mut val = w.clone();
                                    val[0] = Part::Lit(first[eq + 1..].to_string(), false);
                                    assigns.push((name.to_string(), val));
                                    self.i += 1;
                                    continue;
                                }
                            }
                        }
                        if word_lit(&w)
                            .is_some_and(|s| KEYWORDS.contains(&s.as_str()) && s != "!" && s != "{")
                        {
                            break;
                        }
                    }
                    words.push(w);
                    self.i += 1;
                }
                Some(Tok::Redir(fd, kind, target, dup)) => {
                    self.i += 1;
                    redirs.push(Redir {
                        fd,
                        kind,
                        target,
                        dup,
                    });
                }
                _ => break,
            }
        }
        if words.is_empty() && assigns.is_empty() && redirs.is_empty() {
            return Err(match self.peek() {
                Some(Tok::Word(w)) => {
                    format!("syntax error near '{}'", word_lit(w).unwrap_or_default())
                }
                Some(Tok::Op(o)) => format!("syntax error near '{o}'"),
                _ => String::from("syntax error: unexpected end of input"),
            });
        }
        Ok(Cmd::Simple {
            assigns,
            words,
            redirs,
        })
    }

    fn skip_newlines_only(&mut self) {
        while matches!(self.peek(), Some(Tok::Newline)) {
            self.i += 1;
        }
    }
}

/// Whether more input is needed to complete `src` (open quotes or blocks).
fn incomplete(src: &str) -> bool {
    let mut lx = Lexer {
        s: src.as_bytes(),
        i: 0,
    };
    match lx.tokens() {
        Err(e) => e.starts_with("unterminated"),
        Ok(toks) => {
            let mut p = Parser { toks, i: 0 };
            match p.list(&[]) {
                Err(e) => e.contains("expected") || e.contains("end of input"),
                Ok(_) => false,
            }
        }
    }
}

fn parse(src: &str) -> Result<Cmd, String> {
    let toks = Lexer {
        s: src.as_bytes(),
        i: 0,
    }
    .tokens()?;
    let mut p = Parser { toks, i: 0 };
    let c = p.list(&[])?;
    if p.i < p.toks.len() {
        return Err(String::from("syntax error near ')'"));
    }
    Ok(c)
}

// ---------------------------------------------------------------------------
// Shell state

#[derive(Clone, Copy, PartialEq, Debug)]
enum JobState {
    Running,
    Stopped,
    Done(i32),
}

struct Job {
    id: usize,
    pgid: u32,
    pids: Vec<u32>,
    cmd: String,
    state: JobState,
}

struct Shell {
    vars: BTreeMap<String, (String, bool)>,
    positional: Vec<String>,
    last_status: i32,
    last_bg: u32,
    interactive: bool,
    jobs: Vec<Job>,
    shell_pgid: u32,
    /// Process id of the shell itself (`$$`, also inside subshells).
    pid: u32,
    loop_break: u32,
    loop_continue: bool,
    exit_requested: Option<i32>,
}

/// Restores the shell's stdio after a builtin's redirections.
struct SavedFds(Vec<(i32, i32)>);

impl Drop for SavedFds {
    fn drop(&mut self) {
        for &(fd, saved) in self.0.iter().rev() {
            if saved >= 0 {
                let _ = sys::dup2(saved, fd);
                let _ = sys::close(saved);
            } else {
                let _ = sys::close(fd);
            }
        }
    }
}

impl Shell {
    fn new() -> Shell {
        let mut vars = BTreeMap::new();
        for (k, v) in env::vars() {
            vars.insert(k.clone(), (v.clone(), true));
        }
        vars.entry(String::from("PATH"))
            .or_insert((String::from("/bin:/sbin"), true));
        vars.entry(String::from("HOME"))
            .or_insert((String::from("/root"), true));
        Shell {
            vars,
            positional: Vec::new(),
            last_status: 0,
            last_bg: 0,
            interactive: false,
            jobs: Vec::new(),
            shell_pgid: sys::getpid(),
            pid: sys::getpid(),
            loop_break: 0,
            loop_continue: false,
            exit_requested: None,
        }
    }

    fn get(&self, name: &str) -> String {
        match name {
            "?" => format!("{}", self.last_status),
            "$" => format!("{}", self.pid),
            "!" => format!("{}", self.last_bg),
            "#" => format!("{}", self.positional.len()),
            "@" | "*" => self.positional.join(" "),
            "0" => String::from("sh"),
            n if n.chars().all(|c| c.is_ascii_digit()) => {
                let i: usize = n.parse().unwrap_or(0);
                self.positional.get(i - 1).cloned().unwrap_or_default()
            }
            n => {
                if let Some((v, _)) = self.vars.get(n) {
                    return v.clone();
                }
                // ${X:-default}
                if let Some((k, d)) = n.split_once(":-") {
                    let v = self.get(k);
                    return if v.is_empty() { String::from(d) } else { v };
                }
                if let Some(k) = n.strip_prefix('#') {
                    return format!("{}", self.get(k).chars().count());
                }
                String::new()
            }
        }
    }

    fn set(&mut self, name: &str, value: &str) {
        let exported = self.vars.get(name).is_some_and(|v| v.1);
        self.vars
            .insert(String::from(name), (String::from(value), exported));
    }

    fn envp(&self) -> Vec<String> {
        self.vars
            .iter()
            .filter(|(_, (_, e))| *e)
            .map(|(k, (v, _))| format!("{k}={v}"))
            .collect()
    }

    // ---- expansion ----

    /// Expands a word into fields (with splitting and globbing).
    fn expand(&mut self, w: &Word) -> Vec<String> {
        // Each field is (text, mask of quoted chars).
        let mut fields: Vec<(String, Vec<bool>)> = Vec::new();
        let mut cur = (String::new(), Vec::new());
        let mut have = false;
        let push_str = |cur: &mut (String, Vec<bool>), s: &str, q: bool| {
            for ch in s.chars() {
                cur.0.push(ch);
                cur.1.push(q);
            }
        };
        for p in w {
            let (text, quoted, splittable) = match p {
                Part::Lit(s, q) => (s.clone(), *q, false),
                Part::Var(n, q) => (self.get(n), *q, !*q),
                Part::Cmd(c, q) => (self.command_output(c), *q, !*q),
                Part::Arith(e, q) => (format!("{}", self.arith(e)), *q, false),
            };
            if quoted {
                have = true;
            }
            if splittable {
                let mut pieces = text.split([' ', '\t', '\n']).peekable();
                let mut first = true;
                while let Some(piece) = pieces.next() {
                    if !first {
                        if have || !cur.0.is_empty() {
                            fields.push(core::mem::take(&mut cur));
                        }
                        have = false;
                    }
                    first = false;
                    if !piece.is_empty() {
                        push_str(&mut cur, piece, false);
                        have = true;
                    }
                    let _ = pieces.peek();
                }
            } else {
                if !text.is_empty() {
                    have = true;
                }
                push_str(&mut cur, &text, quoted);
            }
        }
        if have || !cur.0.is_empty() {
            fields.push(cur);
        }
        let mut out = Vec::new();
        for (text, mask) in fields {
            let globby = text
                .chars()
                .zip(mask.iter())
                .any(|(c, q)| !q && (c == '*' || c == '?' || c == '['));
            if globby {
                let mut m = glob(&text);
                if m.is_empty() {
                    out.push(text);
                } else {
                    m.sort();
                    out.extend(m);
                }
            } else {
                out.push(text);
            }
        }
        // `~` at the start of an unquoted literal word.
        if let (Some(Part::Lit(first, false)), Some(f)) = (w.first(), out.first_mut()) {
            if first == "~" || first.starts_with("~/") {
                let home = self.get("HOME");
                *f = format!("{home}{}", &f[1..]);
            }
        }
        out
    }

    /// Expands a word to a single string (no splitting/globbing).
    fn expand_one(&mut self, w: &Word) -> String {
        let mut s = String::new();
        for p in w {
            match p {
                Part::Lit(t, _) => s.push_str(t),
                Part::Var(n, _) => s.push_str(&self.get(n)),
                Part::Cmd(c, _) => s.push_str(&self.command_output(c)),
                Part::Arith(e, _) => s.push_str(&format!("{}", self.arith(e))),
            }
        }
        if s == "~" || s.starts_with("~/") {
            s = format!("{}{}", self.get("HOME"), &s[1..]);
        }
        s
    }

    fn command_output(&mut self, src: &str) -> String {
        let Ok(cmd) = parse(src) else {
            return String::new();
        };
        let Ok([r, w]) = sys::pipe() else {
            return String::new();
        };
        match sys::fork() {
            Ok(0) => {
                let _ = sys::close(r);
                let _ = sys::dup2(w, 1);
                let _ = sys::close(w);
                self.interactive = false;
                let st = self.run(&cmd);
                process::exit(st);
            }
            Ok(pid) => {
                let _ = sys::close(w);
                let out = io::read_to_end(r).unwrap_or_default();
                let _ = sys::close(r);
                if let Ok(st) = process::wait(pid) {
                    self.last_status = process::status_code(st);
                }
                let mut s = String::from_utf8_lossy(&out).into_owned();
                while s.ends_with('\n') {
                    s.pop();
                }
                s
            }
            Err(_) => String::new(),
        }
    }

    fn arith(&mut self, expr: &str) -> i64 {
        // Expand $vars first, then evaluate.
        let mut lx = Lexer {
            s: expr.as_bytes(),
            i: 0,
        };
        let mut text = String::new();
        if let Ok(w) = lx.word() {
            text = self.expand_one(&w);
        }
        text.push_str(&String::from_utf8_lossy(&expr.as_bytes()[lx.i..]));
        let mut e = Arith {
            s: text.as_bytes(),
            i: 0,
            sh: self,
        };
        e.expr()
    }

    // ---- execution ----

    fn run(&mut self, cmd: &Cmd) -> i32 {
        if self.exit_requested.is_some() {
            return self.last_status;
        }
        let st = match cmd {
            Cmd::List(items) => {
                let mut st = self.last_status;
                for (c, bg) in items {
                    if self.loop_break > 0 || self.loop_continue || self.exit_requested.is_some() {
                        break;
                    }
                    st = if *bg {
                        self.run_background(c)
                    } else {
                        self.run(c)
                    };
                    self.last_status = st;
                }
                st
            }
            Cmd::And(a, b) => {
                let s = self.run(a);
                self.last_status = s;
                if s == 0 {
                    self.run(b)
                } else {
                    s
                }
            }
            Cmd::Or(a, b) => {
                let s = self.run(a);
                self.last_status = s;
                if s != 0 {
                    self.run(b)
                } else {
                    s
                }
            }
            Cmd::Pipeline(cmds, negate) => {
                let s = self.run_pipeline(cmds, true);
                if *negate {
                    (s == 0) as i32
                } else {
                    s
                }
            }
            Cmd::If(arms, els) => {
                for (c, b) in arms {
                    if self.run(c) == 0 {
                        return self.run(b);
                    }
                }
                match els {
                    Some(e) => self.run(e),
                    None => 0,
                }
            }
            Cmd::While(c, b, until) => {
                let mut st = 0;
                loop {
                    let ok = self.run(c) == 0;
                    if ok == *until || self.exit_requested.is_some() {
                        break;
                    }
                    st = self.run(b);
                    if self.loop_break > 0 {
                        self.loop_break -= 1;
                        break;
                    }
                    self.loop_continue = false;
                }
                st
            }
            Cmd::For(var, items, body) => {
                let mut values = Vec::new();
                for w in items {
                    values.extend(self.expand(w));
                }
                let mut st = 0;
                for v in values {
                    self.set(var, &v);
                    st = self.run(body);
                    if self.loop_break > 0 {
                        self.loop_break -= 1;
                        break;
                    }
                    self.loop_continue = false;
                    if self.exit_requested.is_some() {
                        break;
                    }
                }
                st
            }
            Cmd::Group(body, subshell, redirs) => {
                if *subshell {
                    match sys::fork() {
                        Ok(0) => {
                            self.interactive = false;
                            if self.apply_redirs(redirs).is_err() {
                                process::exit(1);
                            }
                            let st = self.run(body);
                            process::exit(st);
                        }
                        Ok(pid) => process::status_code(process::wait(pid).unwrap_or(0)),
                        Err(e) => {
                            eprintln!("sh: fork: {e}");
                            1
                        }
                    }
                } else {
                    match self.apply_redirs_saved(redirs) {
                        Ok(_saved) => self.run(body),
                        Err(_) => 1,
                    }
                }
            }
            Cmd::Simple { .. } => self.run_pipeline(core::slice::from_ref(cmd), true),
        };
        self.last_status = st;
        st
    }

    fn run_background(&mut self, c: &Cmd) -> i32 {
        let cmds = match c {
            Cmd::Pipeline(cmds, false) => cmds.clone(),
            other => vec![Cmd::Group(Box::new(other.clone()), true, Vec::new())],
        };
        self.run_pipeline(&cmds, false);
        0
    }

    /// Opens a redirection target.
    fn open_redir(&mut self, r: &Redir) -> Result<Option<i32>, ()> {
        use abi::fcntl::*;
        if r.kind == ">&" {
            return Ok(None);
        }
        let path = self.expand_one(r.target.as_ref().unwrap());
        let flags = match r.kind {
            "<" => O_RDONLY,
            ">" => O_WRONLY | O_CREAT | O_TRUNC,
            _ => O_WRONLY | O_CREAT | O_APPEND,
        };
        match sys::openat(AT_FDCWD, &fs::cstr(&path), flags, 0o644) {
            Ok(fd) => Ok(Some(fd)),
            Err(e) => {
                eprintln!("sh: {path}: {e}");
                Err(())
            }
        }
    }

    /// Applies redirections in the current process (used in children).
    fn apply_redirs(&mut self, redirs: &[Redir]) -> Result<(), ()> {
        for r in redirs {
            match self.open_redir(r)? {
                Some(fd) => {
                    if fd != r.fd {
                        let _ = sys::dup2(fd, r.fd);
                        let _ = sys::close(fd);
                    }
                }
                None => {
                    let _ = sys::dup2(r.dup, r.fd);
                }
            }
        }
        Ok(())
    }

    /// Applies redirections, remembering the old descriptors.
    fn apply_redirs_saved(&mut self, redirs: &[Redir]) -> Result<SavedFds, ()> {
        let mut saved = SavedFds(Vec::new());
        for r in redirs {
            let old = sys::fcntl(r.fd, 1030, 10).map(|f| f as i32).unwrap_or(-1);
            saved.0.push((r.fd, old));
            match self.open_redir(r)? {
                Some(fd) => {
                    let _ = sys::dup2(fd, r.fd);
                    let _ = sys::close(fd);
                }
                None => {
                    let _ = sys::dup2(r.dup, r.fd);
                }
            }
        }
        Ok(saved)
    }

    fn run_pipeline(&mut self, cmds: &[Cmd], foreground: bool) -> i32 {
        // A single builtin or assignment runs in the shell itself.
        if cmds.len() == 1 && foreground {
            if let Cmd::Simple {
                assigns,
                words,
                redirs,
            } = &cmds[0]
            {
                let mut argv = Vec::new();
                for w in words {
                    argv.extend(self.expand(w));
                }
                if argv.is_empty() {
                    for (k, v) in assigns {
                        let val = self.expand_one(v);
                        self.set(k, &val);
                    }
                    return match self.apply_redirs_saved(redirs) {
                        Ok(_) => 0,
                        Err(_) => 1,
                    };
                }
                if is_builtin(&argv[0]) {
                    let saved = match self.apply_redirs_saved(redirs) {
                        Ok(s) => s,
                        Err(_) => return 1,
                    };
                    let st = self.builtin(&argv);
                    drop(saved);
                    return st;
                }
            }
            if let c @ (Cmd::If(..) | Cmd::While(..) | Cmd::For(..) | Cmd::Group(..)) = &cmds[0] {
                return self.run(c);
            }
        }

        let text = cmds.iter().map(describe).collect::<Vec<_>>().join(" | ");
        let mut pgid = 0u32;
        let mut pids = Vec::new();
        let mut prev_read: i32 = -1;
        for (i, c) in cmds.iter().enumerate() {
            let last = i + 1 == cmds.len();
            let (r, w) = if last {
                (-1, -1)
            } else {
                match sys::pipe() {
                    Ok([r, w]) => (r, w),
                    Err(e) => {
                        eprintln!("sh: pipe: {e}");
                        return 1;
                    }
                }
            };
            match sys::fork() {
                Ok(0) => {
                    if self.interactive {
                        let me = sys::getpid();
                        let g = if pgid == 0 { me } else { pgid };
                        let _ = sys::setpgid(0, g);
                        if foreground {
                            set_fg(g);
                        }
                        for s in [SIGINT, SIGQUIT, SIGTSTP, SIGTTIN, SIGTTOU, SIGCHLD] {
                            let _ = sig::signal(s, Handler::Default);
                        }
                    }
                    if prev_read >= 0 {
                        let _ = sys::dup2(prev_read, 0);
                        let _ = sys::close(prev_read);
                    }
                    if w >= 0 {
                        let _ = sys::close(r);
                        let _ = sys::dup2(w, 1);
                        let _ = sys::close(w);
                    }
                    self.interactive = false;
                    let st = self.exec_in_child(c);
                    process::exit(st);
                }
                Ok(pid) => {
                    if self.interactive {
                        if pgid == 0 {
                            pgid = pid;
                        }
                        let _ = sys::setpgid(pid, pgid);
                    } else if pgid == 0 {
                        pgid = pid;
                    }
                    pids.push(pid);
                    if prev_read >= 0 {
                        let _ = sys::close(prev_read);
                    }
                    if w >= 0 {
                        let _ = sys::close(w);
                    }
                    prev_read = r;
                }
                Err(e) => {
                    eprintln!("sh: fork: {e}");
                    return 1;
                }
            }
        }
        if !foreground {
            let id = self.jobs.iter().map(|j| j.id).max().unwrap_or(0) + 1;
            if self.interactive {
                println!("[{id}] {}", pids.last().unwrap());
            }
            self.last_bg = *pids.last().unwrap();
            self.jobs.push(Job {
                id,
                pgid,
                pids,
                cmd: text,
                state: JobState::Running,
            });
            return 0;
        }
        let id = self.jobs.iter().map(|j| j.id).max().unwrap_or(0) + 1;
        let job = Job {
            id,
            pgid,
            pids,
            cmd: text,
            state: JobState::Running,
        };
        self.wait_foreground(job)
    }

    /// Waits for a foreground job; keeps it in the job table if it stops.
    fn wait_foreground(&mut self, mut job: Job) -> i32 {
        if self.interactive {
            set_fg(job.pgid);
        }
        let mut status = 0;
        let mut remaining: Vec<u32> = job.pids.clone();
        let last = *job.pids.last().unwrap();
        let mut stopped = false;
        // Wait for each process of the job (by pid, so this also works
        // when no process group was set up, i.e. in non-interactive shells).
        while let Some(&pid) = remaining.first() {
            match sys::wait4(pid as i32, WUNTRACED) {
                Ok((_, st)) => {
                    if if_stopped(st) {
                        stopped = true;
                        break;
                    }
                    remaining.retain(|&p| p != pid);
                    if pid == last {
                        status = st;
                    }
                }
                Err(Errno(abi::errno::EINTR)) => continue,
                Err(_) => {
                    remaining.retain(|&p| p != pid);
                }
            }
        }
        if self.interactive {
            set_fg(self.shell_pgid);
        }
        if stopped {
            job.state = JobState::Stopped;
            job.pids = remaining;
            println!("\n[{}]+  Stopped                 {}", job.id, job.cmd);
            let id = job.id;
            self.jobs.retain(|j| j.id != id);
            self.jobs.push(job);
            return 128 + SIGTSTP as i32;
        }
        if if_signaled(status) {
            let s = term_sig(status);
            if s != SIGINT && s != SIGPIPE {
                println!("{}", signal_name(s));
            } else if s == SIGINT && self.interactive {
                println!();
            }
        }
        process::status_code(status)
    }

    fn exec_in_child(&mut self, c: &Cmd) -> i32 {
        match c {
            Cmd::Simple {
                assigns,
                words,
                redirs,
            } => {
                let mut argv = Vec::new();
                for w in words {
                    argv.extend(self.expand(w));
                }
                for (k, v) in assigns {
                    let val = self.expand_one(v);
                    self.set(k, &val);
                    if let Some(e) = self.vars.get_mut(k) {
                        e.1 = true;
                    }
                }
                if self.apply_redirs(redirs).is_err() {
                    return 1;
                }
                if argv.is_empty() {
                    return 0;
                }
                if is_builtin(&argv[0]) {
                    return self.builtin(&argv);
                }
                self.exec_external(&argv)
            }
            other => self.run(other),
        }
    }

    fn exec_external(&mut self, argv: &[String]) -> i32 {
        let path_var = self.get("PATH");
        let path = if argv[0].contains('/') {
            Some(argv[0].clone())
        } else {
            path_var
                .split(':')
                .map(|d| fs::join(if d.is_empty() { "." } else { d }, &argv[0]))
                .find(|p| {
                    fs::stat(p).is_ok_and(|s| s.mode & abi::mode::S_IFMT == abi::mode::S_IFREG)
                })
        };
        let Some(path) = path else {
            eprintln!("sh: {}: command not found", argv[0]);
            return 127;
        };
        let args: Vec<&str> = argv.iter().map(|s| s.as_str()).collect();
        let envs = self.envp();
        let env_refs: Vec<&str> = envs.iter().map(|s| s.as_str()).collect();
        let e = process::exec_env(&path, &args, &env_refs);
        if e.0 == abi::errno::ENOEXEC {
            // Not an ELF binary: run it as a shell script.
            if let Ok(src) = fs::read_to_string(&path) {
                self.positional = argv[1..].to_vec();
                return self.run_source(&src);
            }
        }
        eprintln!("sh: {}: {e}", argv[0]);
        if e.0 == abi::errno::ENOENT {
            127
        } else {
            126
        }
    }

    fn run_source(&mut self, src: &str) -> i32 {
        match parse(src) {
            Ok(c) => self.run(&c),
            Err(e) => {
                eprintln!("sh: {e}");
                2
            }
        }
    }

    /// Reports finished background jobs.
    fn reap_jobs(&mut self) {
        loop {
            match sys::wait4(-1, WNOHANG | WUNTRACED) {
                Ok((0, _)) | Err(_) => break,
                Ok((pid, st)) => {
                    for j in self.jobs.iter_mut() {
                        if j.pids.contains(&pid) {
                            if if_stopped(st) {
                                j.state = JobState::Stopped;
                            } else {
                                j.pids.retain(|&p| p != pid);
                                if j.pids.is_empty() {
                                    j.state = JobState::Done(process::status_code(st));
                                }
                            }
                        }
                    }
                }
            }
        }
        let mut done = Vec::new();
        self.jobs.retain(|j| {
            if let JobState::Done(code) = j.state {
                done.push((j.id, code, j.cmd.clone()));
                false
            } else {
                true
            }
        });
        if self.interactive {
            for (id, code, cmd) in done {
                if code == 0 {
                    println!("[{id}]+  Done                    {cmd}");
                } else {
                    println!("[{id}]+  Exit {code}                  {cmd}");
                }
            }
        }
    }

    fn find_job(&self, arg: Option<&String>) -> Option<usize> {
        match arg {
            None => (!self.jobs.is_empty()).then(|| self.jobs.len() - 1),
            Some(a) => {
                let n: usize = a.trim_start_matches('%').parse().ok()?;
                self.jobs.iter().position(|j| j.id == n)
            }
        }
    }

    fn builtin(&mut self, argv: &[String]) -> i32 {
        let arg = |i: usize| argv.get(i).map(|s| s.as_str());
        match argv[0].as_str() {
            ":" | "true" => 0,
            "false" => 1,
            "exit" => {
                let code = arg(1)
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(self.last_status);
                self.exit_requested = Some(code);
                code
            }
            "cd" => {
                let target = match arg(1) {
                    None => self.get("HOME"),
                    Some("-") => {
                        let o = self.get("OLDPWD");
                        println!("{o}");
                        o
                    }
                    Some(d) => String::from(d),
                };
                let old = fs::getcwd().unwrap_or_default();
                match fs::chdir(&target) {
                    Ok(()) => {
                        self.set("OLDPWD", &old);
                        let cwd = fs::getcwd().unwrap_or_default();
                        self.set("PWD", &cwd);
                        0
                    }
                    Err(e) => {
                        eprintln!("cd: {target}: {e}");
                        1
                    }
                }
            }
            "pwd" => {
                println!("{}", fs::getcwd().unwrap_or_default());
                0
            }
            "export" => {
                if argv.len() == 1 {
                    for (k, (v, e)) in &self.vars {
                        if *e {
                            println!("export {k}=\"{v}\"");
                        }
                    }
                }
                for a in &argv[1..] {
                    let (k, v) = match a.split_once('=') {
                        Some((k, v)) => (k.to_string(), Some(v.to_string())),
                        None => (a.clone(), None),
                    };
                    let val = v.unwrap_or_else(|| self.get(&k));
                    self.vars.insert(k, (val, true));
                }
                0
            }
            "unset" => {
                for a in &argv[1..] {
                    self.vars.remove(a);
                }
                0
            }
            "set" => {
                if argv.len() > 1 {
                    self.positional = argv[1..].iter().filter(|a| *a != "--").cloned().collect();
                } else {
                    for (k, (v, _)) in &self.vars {
                        println!("{k}={v}");
                    }
                }
                0
            }
            "shift" => {
                let n = arg(1)
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(1)
                    .min(self.positional.len());
                self.positional.drain(..n);
                0
            }
            "read" => {
                let mut line = Vec::new();
                let mut b = [0u8; 1];
                let mut got = false;
                while let Ok(1) = sys::read(0, &mut b) {
                    got = true;
                    if b[0] == b'\n' {
                        break;
                    }
                    line.push(b[0]);
                }
                let text = String::from_utf8_lossy(&line).into_owned();
                let names: Vec<&String> =
                    argv[1..].iter().filter(|a| !a.starts_with('-')).collect();
                if names.is_empty() {
                    self.set("REPLY", &text);
                } else {
                    let mut parts = text.split_whitespace();
                    for (i, n) in names.iter().enumerate() {
                        let v = if i + 1 == names.len() {
                            parts.clone().collect::<Vec<_>>().join(" ")
                        } else {
                            parts.next().unwrap_or("").to_string()
                        };
                        self.set(n, &v);
                    }
                }
                if got {
                    0
                } else {
                    1
                }
            }
            "jobs" => {
                self.reap_jobs();
                for j in &self.jobs {
                    let st = match j.state {
                        JobState::Running => "Running",
                        JobState::Stopped => "Stopped",
                        JobState::Done(_) => "Done",
                    };
                    println!("[{}]  {:<24}{}", j.id, st, j.cmd);
                }
                0
            }
            "fg" | "bg" => {
                let Some(i) = self.find_job(argv.get(1)) else {
                    eprintln!("{}: no such job", argv[0]);
                    return 1;
                };
                let mut job = self.jobs.remove(i);
                println!("{}", job.cmd);
                let _ = sys::kill(-(job.pgid as i32), SIGCONT);
                if argv[0] == "bg" {
                    job.state = JobState::Running;
                    self.jobs.push(job);
                    0
                } else {
                    job.state = JobState::Running;
                    self.wait_foreground(job)
                }
            }
            "wait" => {
                while let Ok((pid, st)) = sys::wait4(-1, 0) {
                    for j in self.jobs.iter_mut() {
                        j.pids.retain(|&p| p != pid);
                    }
                    self.last_status = process::status_code(st);
                }
                self.jobs.retain(|j| !j.pids.is_empty());
                0
            }
            "kill" => {
                // Builtin so that %job specs work.
                let mut sig = SIGTERM;
                let mut st = 0;
                for a in &argv[1..] {
                    if let Some(s) = a.strip_prefix('-') {
                        if let Ok(n) = s.parse() {
                            sig = n;
                            continue;
                        }
                        let name = s.trim_start_matches("SIG");
                        sig = match name {
                            "HUP" => SIGHUP,
                            "INT" => SIGINT,
                            "QUIT" => SIGQUIT,
                            "KILL" => SIGKILL,
                            "TERM" => SIGTERM,
                            "STOP" => SIGSTOP,
                            "CONT" => SIGCONT,
                            "TSTP" => SIGTSTP,
                            "USR1" => SIGUSR1,
                            "USR2" => SIGUSR2,
                            _ => {
                                eprintln!("kill: {s}: invalid signal");
                                return 1;
                            }
                        };
                        continue;
                    }
                    let target = if a.starts_with('%') {
                        match self.find_job(Some(a)) {
                            Some(i) => -(self.jobs[i].pgid as i32),
                            None => {
                                eprintln!("kill: {a}: no such job");
                                st = 1;
                                continue;
                            }
                        }
                    } else {
                        match a.parse() {
                            Ok(p) => p,
                            Err(_) => {
                                eprintln!("kill: {a}: arguments must be process or job IDs");
                                st = 1;
                                continue;
                            }
                        }
                    };
                    if let Err(e) = sys::kill(target, sig) {
                        eprintln!("kill: {a}: {e}");
                        st = 1;
                    }
                }
                st
            }
            "exec" => {
                if argv.len() == 1 {
                    return 0;
                }
                let st = self.exec_external(&argv[1..]);
                self.exit_requested = Some(st);
                st
            }
            "umask" => {
                match arg(1) {
                    Some(m) => {
                        sys::umask(u32::from_str_radix(m, 8).unwrap_or(0o022));
                    }
                    None => {
                        let m = sys::umask(0o022);
                        sys::umask(m);
                        println!("{m:04o}");
                    }
                }
                0
            }
            "." | "source" => {
                let Some(f) = arg(1) else {
                    eprintln!("source: filename argument required");
                    return 2;
                };
                match fs::read_to_string(f) {
                    Ok(src) => self.run_source(&src),
                    Err(e) => {
                        eprintln!("source: {f}: {e}");
                        1
                    }
                }
            }
            "break" => {
                self.loop_break = arg(1).and_then(|s| s.parse().ok()).unwrap_or(1);
                0
            }
            "continue" => {
                self.loop_continue = true;
                0
            }
            "type" => {
                let mut st = 0;
                for a in &argv[1..] {
                    if is_builtin(a) {
                        println!("{a} is a shell builtin");
                    } else if let Some(p) = process::find_in_path(a) {
                        println!("{a} is {p}");
                    } else {
                        println!("{a}: not found");
                        st = 1;
                    }
                }
                st
            }
            "help" => {
                println!("Rux32 sh builtins:");
                println!("  cd [dir]  pwd  exit [n]  export [k=v]  unset k  set [args]  shift");
                println!("  read [var...]  jobs  fg [%n]  bg [%n]  wait  exec cmd  umask [mode]");
                println!("  . file  source file  type cmd  break  continue  help");
                println!(
                    "Syntax: a | b, a && b, a || b, a; b, a &, (a), {{ a; }}, < > >> 2> 2>&1 &>"
                );
                println!("  if c; then a; elif d; then b; else e; fi");
                println!("  while c; do a; done   until c; do a; done   for x in w...; do a; done");
                println!("  $VAR ${{VAR}} $? $$ $! $# $1.. $(cmd) $((1+2)) * ? [abc] ~");
                println!("Programs are in /bin (try: ls /bin).");
                0
            }
            _ => 127,
        }
    }
}

fn is_builtin(name: &str) -> bool {
    matches!(
        name,
        ":" | "true"
            | "false"
            | "exit"
            | "cd"
            | "pwd"
            | "export"
            | "unset"
            | "set"
            | "shift"
            | "read"
            | "jobs"
            | "fg"
            | "bg"
            | "wait"
            | "exec"
            | "umask"
            | "."
            | "source"
            | "break"
            | "continue"
            | "type"
            | "help"
            | "kill"
    )
}

fn describe(c: &Cmd) -> String {
    match c {
        Cmd::Simple { words, .. } => words
            .iter()
            .map(|w| {
                w.iter()
                    .map(|p| match p {
                        Part::Lit(s, _) => s.clone(),
                        Part::Var(n, _) => format!("${n}"),
                        Part::Cmd(s, _) => format!("$({s})"),
                        Part::Arith(s, _) => format!("$(({s}))"),
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::from("(compound)"),
    }
}

fn signal_name(s: u32) -> &'static str {
    abi::signal::name(s)
}

fn set_fg(pgid: u32) {
    let p = pgid;
    let _ = sys::ioctl(0, abi::ioctl::TIOCSPGRP, &p as *const u32 as usize);
}

// ---------------------------------------------------------------------------
// Globbing

fn glob_match(pat: &[char], s: &[char]) -> bool {
    match pat.first() {
        None => s.is_empty(),
        Some('*') => (0..=s.len()).any(|i| glob_match(&pat[1..], &s[i..])),
        Some('?') => !s.is_empty() && glob_match(&pat[1..], &s[1..]),
        Some('[') => {
            let Some(end) = pat.iter().position(|&c| c == ']') else {
                return !s.is_empty() && s[0] == '[' && glob_match(&pat[1..], &s[1..]);
            };
            if s.is_empty() {
                return false;
            }
            let set = &pat[1..end];
            let (neg, set) = match set.first() {
                Some('!') | Some('^') => (true, &set[1..]),
                _ => (false, set),
            };
            let mut hit = false;
            let mut i = 0;
            while i < set.len() {
                if i + 2 < set.len() && set[i + 1] == '-' {
                    if set[i] <= s[0] && s[0] <= set[i + 2] {
                        hit = true;
                    }
                    i += 3;
                } else {
                    if set[i] == s[0] {
                        hit = true;
                    }
                    i += 1;
                }
            }
            hit != neg && glob_match(&pat[end + 1..], &s[1..])
        }
        Some(c) => !s.is_empty() && s[0] == *c && glob_match(&pat[1..], &s[1..]),
    }
}

fn glob(pattern: &str) -> Vec<String> {
    let absolute = pattern.starts_with('/');
    let comps: Vec<&str> = pattern.split('/').filter(|c| !c.is_empty()).collect();
    let mut paths = vec![String::from(if absolute { "/" } else { "" })];
    for (i, comp) in comps.iter().enumerate() {
        let last = i + 1 == comps.len();
        let mut next = Vec::new();
        let has_meta = comp.contains(['*', '?', '[']);
        for base in &paths {
            let dir = if base.is_empty() { "." } else { base.as_str() };
            let join = |name: &str| {
                if base.is_empty() {
                    String::from(name)
                } else {
                    fs::join(base, name)
                }
            };
            if !has_meta {
                let p = join(comp);
                if (last && fs::lstat(&p).is_ok()) || (!last && fs::is_dir(&p)) {
                    next.push(p);
                }
                continue;
            }
            let pat: Vec<char> = comp.chars().collect();
            if let Ok(entries) = fs::read_dir(dir) {
                for e in entries {
                    if e.name == "." || e.name == ".." {
                        continue;
                    }
                    if e.name.starts_with('.') && !comp.starts_with('.') {
                        continue;
                    }
                    let name: Vec<char> = e.name.chars().collect();
                    if glob_match(&pat, &name) {
                        let p = join(&e.name);
                        if last || fs::is_dir(&p) {
                            next.push(p);
                        }
                    }
                }
            }
        }
        paths = next;
    }
    if comps.is_empty() {
        return Vec::new();
    }
    paths
}

// ---------------------------------------------------------------------------
// Arithmetic

struct Arith<'a, 'b> {
    s: &'a [u8],
    i: usize,
    sh: &'b mut Shell,
}

impl Arith<'_, '_> {
    fn ws(&mut self) {
        while self.s.get(self.i).is_some_and(|c| c.is_ascii_whitespace()) {
            self.i += 1;
        }
    }
    fn eat(&mut self, op: &str) -> bool {
        self.ws();
        if self.s[self.i..].starts_with(op.as_bytes()) {
            self.i += op.len();
            true
        } else {
            false
        }
    }
    fn expr(&mut self) -> i64 {
        self.or()
    }
    fn or(&mut self) -> i64 {
        let mut v = self.and();
        while self.eat("||") {
            let r = self.and();
            v = (v != 0 || r != 0) as i64;
        }
        v
    }
    fn and(&mut self) -> i64 {
        let mut v = self.cmp();
        while self.eat("&&") {
            let r = self.cmp();
            v = (v != 0 && r != 0) as i64;
        }
        v
    }
    fn cmp(&mut self) -> i64 {
        let mut v = self.add();
        loop {
            if self.eat("==") {
                v = (v == self.add()) as i64;
            } else if self.eat("!=") {
                v = (v != self.add()) as i64;
            } else if self.eat("<=") {
                v = (v <= self.add()) as i64;
            } else if self.eat(">=") {
                v = (v >= self.add()) as i64;
            } else if self.eat("<") {
                v = (v < self.add()) as i64;
            } else if self.eat(">") {
                v = (v > self.add()) as i64;
            } else {
                return v;
            }
        }
    }
    fn add(&mut self) -> i64 {
        let mut v = self.mul();
        loop {
            if self.eat("+") {
                v = v.wrapping_add(self.mul());
            } else if self.eat("-") {
                v = v.wrapping_sub(self.mul());
            } else {
                return v;
            }
        }
    }
    fn mul(&mut self) -> i64 {
        let mut v = self.unary();
        loop {
            if self.eat("*") {
                v = v.wrapping_mul(self.unary());
            } else if self.eat("/") {
                let d = self.unary();
                v = if d == 0 { 0 } else { v / d };
            } else if self.eat("%") {
                let d = self.unary();
                v = if d == 0 { 0 } else { v % d };
            } else {
                return v;
            }
        }
    }
    fn unary(&mut self) -> i64 {
        if self.eat("-") {
            return -self.unary();
        }
        if self.eat("!") {
            return (self.unary() == 0) as i64;
        }
        if self.eat("(") {
            let v = self.expr();
            self.eat(")");
            return v;
        }
        self.ws();
        let start = self.i;
        while self.s.get(self.i).is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        if self.i > start {
            return core::str::from_utf8(&self.s[start..self.i])
                .unwrap()
                .parse()
                .unwrap_or(0);
        }
        while self.s.get(self.i).is_some_and(|&c| is_name_char(c as char)) {
            self.i += 1;
        }
        if self.i > start {
            let name = String::from_utf8_lossy(&self.s[start..self.i]).into_owned();
            return self.sh.get(&name).trim().parse().unwrap_or(0);
        }
        if self.i < self.s.len() {
            self.i += 1;
        }
        0
    }
}

// ---------------------------------------------------------------------------
// Main

fn prompt(sh: &Shell) -> String {
    let cwd = fs::getcwd().unwrap_or_default();
    let home = sh.get("HOME");
    let shown = if !home.is_empty() && cwd.starts_with(&home) {
        format!("~{}", &cwd[home.len()..])
    } else {
        cwd
    };
    if let Some((ps1, _)) = sh.vars.get("PS1") {
        return ps1.replace("\\w", &shown);
    }
    let user = if sys::geteuid() == 0 { "root" } else { "user" };
    format!("{user}@rux32:{shown}$ ")
}

#[no_mangle]
pub fn main() -> i32 {
    let mut sh = Shell::new();
    let args = env::args();
    // sh -c "command" [args]
    if args.len() >= 3 && args[1] == "-c" {
        sh.positional = args[3..].to_vec();
        let st = sh.run_source(&args[2]);
        return sh.exit_requested.unwrap_or(st);
    }
    // sh script [args]
    if args.len() >= 2 && !args[1].starts_with('-') {
        sh.positional = args[2..].to_vec();
        return match fs::read_to_string(&args[1]) {
            Ok(src) => {
                let st = sh.run_source(&src);
                sh.exit_requested.unwrap_or(st)
            }
            Err(e) => {
                eprintln!("sh: {}: {e}", args[1]);
                127
            }
        };
    }

    let mut t = abi::termios::Termios::default();
    sh.interactive = sys::ioctl(0, abi::ioctl::TCGETS, &mut t as *mut _ as usize).is_ok();
    if sh.interactive {
        let pid = sys::getpid();
        let _ = sys::setpgid(0, pid);
        sh.shell_pgid = pid;
        set_fg(pid);
        for s in [SIGINT, SIGQUIT, SIGTSTP, SIGTTIN, SIGTTOU] {
            let _ = sig::signal(s, Handler::Ignore);
        }
        if args.first().is_some_and(|a| a.starts_with('-')) {
            if let Ok(src) = fs::read_to_string("/etc/profile") {
                sh.run_source(&src);
            }
        }
    }

    let mut reader = io::LineReader::new(0);
    let mut pending = String::new();
    loop {
        sh.reap_jobs();
        if let Some(code) = sh.exit_requested {
            return code;
        }
        if sh.interactive {
            if pending.is_empty() {
                print!("{}", prompt(&sh));
            } else {
                print!("> ");
            }
        }
        let line = match reader.read_line() {
            Ok(Some(l)) => l,
            Ok(None) => {
                if sh.interactive {
                    println!("exit");
                }
                return sh.last_status;
            }
            Err(_) => continue, // interrupted
        };
        pending.push_str(&String::from_utf8_lossy(&line));
        pending.push('\n');
        if incomplete(&pending) {
            continue;
        }
        let src = core::mem::take(&mut pending);
        match parse(&src) {
            Ok(cmd) => {
                sh.run(&cmd);
            }
            Err(e) => {
                eprintln!("sh: {e}");
                sh.last_status = 2;
            }
        }
        sh.loop_break = 0;
        sh.loop_continue = false;
    }
}
