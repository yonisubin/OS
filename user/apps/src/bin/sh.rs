//! `sh`: the Rux32 shell.
//!
//! Supports pipelines, redirections (`<`, `>`, `>>`, `2>`, `2>&1`, `&>`,
//! `<&`, `>&-`, here-documents `<<`/`<<-` and here-strings `<<<`), `;`, `&`,
//! `&&`, `||`, `!`, `{ }` and `( )` groups, `if`/`while`/`until`/`for`/
//! `case`, functions (with `local` and `return`), aliases, `trap`,
//! variables and parameter expansion (`${X:-w}`, `${#X}`, `${X%p}`, ...),
//! quoting, `$(...)` and backquote command substitution, `$((...))`
//! arithmetic, globbing, job control (`jobs`, `fg`, `bg`, Ctrl-C, Ctrl-Z),
//! and an interactive line editor with history and Tab completion.

#![no_std]
#![no_main]

extern crate alloc;

use abi::signal::*;
use abi::wait::*;
use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use apps::lineedit::{self, Editor};
use core::sync::atomic::{AtomicU32, Ordering};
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
    /// Here-documents whose bodies start after the current line:
    /// (delimiter, strip leading tabs, quoted delimiter).
    heredocs: Vec<(String, bool, bool)>,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str) -> Lexer<'a> {
        Lexer {
            s: src.as_bytes(),
            i: 0,
            heredocs: Vec::new(),
        }
    }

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
                let mut depth = 1;
                let mut quote: Option<u8> = None;
                while let Some(c) = self.peek() {
                    match quote {
                        Some(q) => {
                            if c == q {
                                quote = None;
                            } else if c == b'\\' && q == b'"' {
                                self.i += 1;
                            }
                        }
                        None => match c {
                            b'\'' if !quoted => quote = Some(c),
                            b'"' => quote = Some(c),
                            b'\\' => self.i += 1,
                            b'{' => depth += 1,
                            b'}' => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        },
                    }
                    self.i += 1;
                }
                if self.peek().is_none() {
                    return Err(String::from("unterminated ${"));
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

    /// Reads a backquoted command after the opening backquote.
    fn backquote(&mut self) -> Result<String, String> {
        let mut body = String::new();
        loop {
            match self.peek() {
                None => return Err(String::from("unterminated `")),
                Some(b'`') => {
                    self.i += 1;
                    return Ok(body);
                }
                Some(b'\\') if matches!(self.peek_at(1), Some(b'`') | Some(b'\\') | Some(b'$')) => {
                    body.push(self.peek_at(1).unwrap() as char);
                    self.i += 2;
                }
                Some(_) => {
                    let start = self.i;
                    self.i += 1;
                    while self.peek().is_some_and(|b| b & 0xc0 == 0x80) {
                        self.i += 1;
                    }
                    body.push_str(&String::from_utf8_lossy(&self.s[start..self.i]));
                }
            }
        }
    }

    /// Parses an unquoted here-document body: `$` expansions, backquotes
    /// and backslash escapes of `$`, `` ` ``, `\` and newline.
    fn heredoc_word(&mut self) -> Result<Word, String> {
        let mut parts: Word = vec![Part::Lit(String::new(), true)];
        let mut lit = String::new();
        while let Some(c) = self.peek() {
            match c {
                b'\\' => match self.peek_at(1) {
                    Some(n @ (b'$' | b'`' | b'\\')) => {
                        lit.push(n as char);
                        self.i += 2;
                    }
                    Some(b'\n') => self.i += 2,
                    _ => {
                        lit.push('\\');
                        self.i += 1;
                    }
                },
                b'$' => {
                    if !lit.is_empty() {
                        parts.push(Part::Lit(core::mem::take(&mut lit), true));
                    }
                    self.dollar(true, &mut parts)?;
                }
                b'`' => {
                    if !lit.is_empty() {
                        parts.push(Part::Lit(core::mem::take(&mut lit), true));
                    }
                    self.i += 1;
                    let b = self.backquote()?;
                    parts.push(Part::Cmd(b, true));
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
        if !lit.is_empty() {
            parts.push(Part::Lit(lit, true));
        }
        Ok(parts)
    }

    /// Reads the bodies of pending here-documents (at the start of a line)
    /// and stores them in their redirection tokens.
    fn read_heredocs(&mut self, out: &mut [Tok]) -> Result<(), String> {
        for (delim, strip, quoted) in core::mem::take(&mut self.heredocs) {
            let mut body = String::new();
            loop {
                if self.i >= self.s.len() {
                    return Err(String::from("unterminated here-document"));
                }
                let start = self.i;
                while self.peek().is_some_and(|c| c != b'\n') {
                    self.i += 1;
                }
                let mut line = String::from_utf8_lossy(&self.s[start..self.i]).into_owned();
                let had_nl = self.peek() == Some(b'\n');
                if had_nl {
                    self.i += 1;
                }
                if strip {
                    line = String::from(line.trim_start_matches('\t'));
                }
                if line == delim {
                    break;
                }
                if !had_nl {
                    return Err(String::from("unterminated here-document"));
                }
                body.push_str(&line);
                body.push('\n');
            }
            let word = if quoted {
                vec![Part::Lit(body, true)]
            } else {
                Lexer::new(&body).heredoc_word()?
            };
            let slot = out
                .iter_mut()
                .find(|t| matches!(t, Tok::Redir(_, k, None, _) if *k == "<<" || *k == "<<q"));
            if let Some(Tok::Redir(_, _, target, _)) = slot {
                *target = Some(word);
            }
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
                            Some(b'`') => {
                                if !q.is_empty() {
                                    parts.push(Part::Lit(core::mem::take(&mut q), true));
                                }
                                self.i += 1;
                                let body = self.backquote()?;
                                parts.push(Part::Cmd(body, true));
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
                b'`' => {
                    flush(&mut lit, &mut parts, false);
                    self.i += 1;
                    let body = self.backquote()?;
                    parts.push(Part::Cmd(body, false));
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
                    if !self.heredocs.is_empty() {
                        self.read_heredocs(&mut out)?;
                    }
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
        if !self.heredocs.is_empty() {
            return Err(String::from("unterminated here-document"));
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
            let fd = fd.unwrap_or(0);
            if self.peek() == Some(b'<') {
                self.i += 1;
                if self.peek() == Some(b'<') {
                    self.i += 1;
                    let w = self.redir_target()?;
                    return Ok(Tok::Redir(fd, "<<<", Some(w), 0));
                }
                let strip = self.peek() == Some(b'-');
                if strip {
                    self.i += 1;
                }
                let w = self.redir_target()?;
                let quoted = w.iter().any(|p| matches!(p, Part::Lit(_, true)));
                let delim: String = w
                    .iter()
                    .map(|p| match p {
                        Part::Lit(s, _) => s.clone(),
                        Part::Var(n, _) => format!("${n}"),
                        _ => String::new(),
                    })
                    .collect();
                self.heredocs.push((delim, strip, quoted));
                return Ok(Tok::Redir(fd, if quoted { "<<q" } else { "<<" }, None, 0));
            }
            if self.peek() == Some(b'&') {
                self.i += 1;
                return self.dup_target(fd);
            }
            if self.peek() == Some(b'>') {
                self.i += 1;
                let w = self.redir_target()?;
                return Ok(Tok::Redir(fd, "<>", Some(w), 0));
            }
            let w = self.redir_target()?;
            return Ok(Tok::Redir(fd, "<", Some(w), 0));
        }
        let fd = fd.unwrap_or(1);
        if self.peek() == Some(b'|') {
            self.i += 1;
        }
        if self.peek() == Some(b'>') {
            self.i += 1;
            let w = self.redir_target()?;
            return Ok(Tok::Redir(fd, ">>", Some(w), 0));
        }
        if self.peek() == Some(b'&') {
            self.i += 1;
            return self.dup_target(fd);
        }
        let w = self.redir_target()?;
        Ok(Tok::Redir(fd, ">", Some(w), 0))
    }

    /// `n>&m`, `n<&m` and `n>&-` (close).
    fn dup_target(&mut self, fd: i32) -> Result<Tok, String> {
        let d = self.peek().ok_or("bad >&")?;
        self.i += 1;
        if d == b'-' {
            return Ok(Tok::Redir(fd, ">&", None, -1));
        }
        if !d.is_ascii_digit() {
            return Err(String::from("bad redirection target"));
        }
        Ok(Tok::Redir(fd, ">&", None, (d - b'0') as i32))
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
    Case(Word, Vec<(Vec<Word>, Cmd)>),
    FuncDef(String, Rc<Cmd>),
}

struct Parser<'a> {
    toks: Vec<Tok>,
    i: usize,
    aliases: &'a BTreeMap<String, String>,
    /// Alias expansions in progress: (name, end of its tokens), so an
    /// alias is not expanded again inside its own text.
    active: Vec<(String, usize)>,
}

fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with(|c: char| c.is_ascii_digit())
        && s.chars().all(|c| is_name_char(c) || c == '-' || c == '.')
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
    "if", "then", "elif", "else", "fi", "while", "until", "do", "done", "for", "in", "case",
    "esac", "{", "}", "!",
];

impl Parser<'_> {
    /// Expands an alias in command position (repeatedly, for aliases
    /// whose text starts with another alias).
    fn expand_alias(&mut self) -> Result<(), String> {
        for _ in 0..32 {
            let Some(Tok::Word(w)) = self.peek() else {
                return Ok(());
            };
            let Some(name) = word_lit(w) else {
                return Ok(());
            };
            let Some(text) = self.aliases.get(&name) else {
                return Ok(());
            };
            let i = self.i;
            if self.active.iter().any(|(n, end)| *n == name && *end > i) {
                return Ok(());
            }
            let mut lx = Lexer::new(text);
            let mut new = lx.tokens()?;
            while matches!(new.last(), Some(Tok::Newline)) {
                new.pop();
            }
            let n = new.len();
            self.toks.splice(i..i + 1, new);
            for (_, end) in self.active.iter_mut() {
                if *end > i {
                    *end = *end + n - 1;
                }
            }
            self.active.push((name, i + n));
            if n == 0 {
                return Ok(());
            }
        }
        Ok(())
    }

    /// Wraps a compound command with trailing redirections.
    fn with_redirs(&mut self, c: Cmd) -> Cmd {
        let r = self.redirs();
        if r.is_empty() {
            c
        } else {
            Cmd::Group(Box::new(c), false, r)
        }
    }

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
                Some(Tok::Op(")")) | Some(Tok::Op(";;")) => break,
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
        self.expand_alias()?;
        // name() compound-command
        if let (Some(Tok::Word(w)), Some(Tok::Op("(")), Some(Tok::Op(")"))) = (
            self.toks.get(self.i),
            self.toks.get(self.i + 1),
            self.toks.get(self.i + 2),
        ) {
            if let Some(name) =
                word_lit(w).filter(|n| valid_name(n) && !KEYWORDS.contains(&n.as_str()))
            {
                self.i += 3;
                self.skip_newlines_only();
                let body = self.command()?;
                return Ok(Cmd::FuncDef(name, Rc::new(body)));
            }
        }
        if self.is_kw("function") {
            self.i += 1;
            let name = match self.peek() {
                Some(Tok::Word(w)) => word_lit(w).filter(|n| valid_name(n)),
                _ => None,
            }
            .ok_or("syntax error: bad function name")?;
            self.i += 1;
            if matches!(self.peek(), Some(Tok::Op("(")))
                && matches!(self.toks.get(self.i + 1), Some(Tok::Op(")")))
            {
                self.i += 2;
            }
            self.skip_newlines_only();
            let body = self.command()?;
            return Ok(Cmd::FuncDef(name, Rc::new(body)));
        }
        if self.is_kw("case") {
            self.i += 1;
            let subject = match self.peek() {
                Some(Tok::Word(w)) => w.clone(),
                _ => return Err(String::from("syntax error: case needs a word")),
            };
            self.i += 1;
            self.expect_kw("in")?;
            let mut arms = Vec::new();
            loop {
                self.skip_newlines();
                if self.is_kw("esac") {
                    self.i += 1;
                    break;
                }
                if self.peek().is_none() {
                    return Err(String::from("syntax error: expected 'esac'"));
                }
                if matches!(self.peek(), Some(Tok::Op("("))) {
                    self.i += 1;
                }
                let mut pats = Vec::new();
                loop {
                    match self.peek() {
                        Some(Tok::Word(w)) => {
                            pats.push(w.clone());
                            self.i += 1;
                        }
                        None => return Err(String::from("syntax error: expected 'esac'")),
                        _ => return Err(String::from("syntax error in case pattern")),
                    }
                    if matches!(self.peek(), Some(Tok::Op("|"))) {
                        self.i += 1;
                        continue;
                    }
                    break;
                }
                if !matches!(self.peek(), Some(Tok::Op(")"))) {
                    return Err(String::from("syntax error: expected ')' in case"));
                }
                self.i += 1;
                let body = self.list(&["esac"])?;
                arms.push((pats, body));
                if matches!(self.peek(), Some(Tok::Op(";;"))) {
                    self.i += 1;
                }
            }
            let c = Cmd::Case(subject, arms);
            return Ok(self.with_redirs(c));
        }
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
            let c = Cmd::If(arms, els);
            return Ok(self.with_redirs(c));
        }
        if self.is_kw("while") || self.is_kw("until") {
            let until = self.is_kw("until");
            self.i += 1;
            let cond = self.list(&["do"])?;
            self.expect_kw("do")?;
            let body = self.list(&["done"])?;
            self.expect_kw("done")?;
            let c = Cmd::While(Box::new(cond), Box::new(body), until);
            return Ok(self.with_redirs(c));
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
            let c = Cmd::For(var, items, Box::new(body));
            return Ok(self.with_redirs(c));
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
fn incomplete(src: &str, aliases: &BTreeMap<String, String>) -> bool {
    let mut lx = Lexer::new(src);
    match lx.tokens() {
        Err(e) => e.starts_with("unterminated"),
        Ok(toks) => {
            let mut p = Parser {
                toks,
                i: 0,
                aliases,
                active: Vec::new(),
            };
            match p.list(&[]) {
                Err(e) => e.contains("expected") || e.contains("end of input"),
                Ok(_) => false,
            }
        }
    }
}

fn parse(src: &str, aliases: &BTreeMap<String, String>) -> Result<Cmd, String> {
    let toks = Lexer::new(src).tokens()?;
    let mut p = Parser {
        toks,
        i: 0,
        aliases,
        active: Vec::new(),
    };
    let c = p.list(&[])?;
    if p.i < p.toks.len() {
        let near = match &p.toks[p.i] {
            Tok::Op(o) => String::from(*o),
            Tok::Word(w) => word_lit(w).unwrap_or_default(),
            _ => String::from("newline"),
        };
        return Err(format!("syntax error near '{near}'"));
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

/// Variables saved by `local` in one function call: (name, old value).
type LocalFrame = Vec<(String, Option<(String, bool)>)>;

/// Signals caught by `trap` handlers, not yet acted on.
static PENDING_TRAPS: AtomicU32 = AtomicU32::new(0);

extern "C" fn on_trap_signal(s: u32) {
    PENDING_TRAPS.fetch_or(1 << s, Ordering::SeqCst);
}

struct Shell {
    vars: BTreeMap<String, (String, bool)>,
    positional: Vec<String>,
    functions: BTreeMap<String, Rc<Cmd>>,
    aliases: BTreeMap<String, String>,
    /// Trap commands by signal number (0 = EXIT).
    traps: BTreeMap<u32, String>,
    /// Saved variables of active function calls (for `local`).
    locals: Vec<LocalFrame>,
    func_depth: u32,
    returning: bool,
    /// `$0`.
    arg0: String,
    errexit: bool,
    xtrace: bool,
    /// Depth of conditions (`if`, `while`, `&&`, `||`, `!`), where
    /// `set -e` does not apply.
    cond_depth: u32,
    /// Position inside the current option group for `getopts`.
    getopts_sub: usize,
    editor: Option<Editor>,
    /// Inside `.`/`source` (where `return` is allowed).
    sourcing: bool,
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
            functions: BTreeMap::new(),
            aliases: BTreeMap::new(),
            traps: BTreeMap::new(),
            locals: Vec::new(),
            func_depth: 0,
            returning: false,
            arg0: String::from("sh"),
            errexit: false,
            xtrace: false,
            cond_depth: 0,
            getopts_sub: 0,
            editor: None,
            sourcing: false,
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
            "0" => self.arg0.clone(),
            "RANDOM" if !self.vars.contains_key("RANDOM") => {
                let mut b = [0u8; 2];
                let _ = sys::getrandom(&mut b);
                format!("{}", u16::from_le_bytes(b) & 0x7fff)
            }
            "PPID" if !self.vars.contains_key("PPID") => format!("{}", sys::getppid()),
            "UID" if !self.vars.contains_key("UID") => format!("{}", sys::getuid()),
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

    fn is_set(&self, name: &str) -> bool {
        match name {
            "?" | "$" | "!" | "#" | "@" | "*" | "0" => true,
            n if n.chars().all(|c| c.is_ascii_digit()) => n
                .parse::<usize>()
                .is_ok_and(|i| i >= 1 && i <= self.positional.len()),
            n => self.vars.contains_key(n),
        }
    }

    /// Expands an operand of `${...}` (it may contain quotes and `$`).
    fn word_text(&mut self, s: &str) -> String {
        let mut lx = Lexer::new(s);
        match lx.word() {
            Ok(w) => {
                let mut t = self.expand_one(&w);
                // Anything after a space in the operand is kept literally.
                t.push_str(&String::from_utf8_lossy(&s.as_bytes()[lx.i..]));
                t
            }
            Err(_) => String::from(s),
        }
    }

    /// Pattern text for `case` and `${x%pat}`: quoted characters are
    /// escaped so they match literally.
    fn pattern(&mut self, w: &Word) -> Vec<char> {
        let mut out = Vec::new();
        for p in w {
            let (text, quoted) = match p {
                Part::Lit(t, q) => (t.clone(), *q),
                Part::Var(n, q) => (self.param(n), *q),
                Part::Cmd(c, q) => (self.command_output(c), *q),
                Part::Arith(e, q) => (format!("{}", self.arith(e)), *q),
            };
            for c in text.chars() {
                if quoted && matches!(c, '*' | '?' | '[' | '\\') {
                    out.push('\\');
                }
                out.push(c);
            }
        }
        out
    }

    fn pattern_text(&mut self, s: &str) -> Vec<char> {
        match Lexer::new(s).word() {
            Ok(w) => self.pattern(&w),
            Err(_) => s.chars().collect(),
        }
    }

    /// `${...}` parameter expansion.
    fn param(&mut self, n: &str) -> String {
        if n.is_empty() {
            return String::new();
        }
        let simple =
            n.len() == 1 || n.chars().all(|c| c.is_ascii_digit()) || n.chars().all(is_name_char);
        if simple {
            return self.get(n);
        }
        if let Some(rest) = n.strip_prefix('#') {
            if !rest.is_empty() && (rest.chars().all(is_name_char) || rest.len() == 1) {
                return format!("{}", self.get(rest).chars().count());
            }
        }
        let first = n.chars().next().unwrap();
        let name_end = if "?$!#@*".contains(first) {
            1
        } else if first.is_ascii_digit() {
            n.find(|c: char| !c.is_ascii_digit()).unwrap_or(n.len())
        } else {
            n.find(|c: char| !is_name_char(c)).unwrap_or(n.len())
        };
        let (name, op) = n.split_at(name_end);
        let val = self.get(name);
        let set = self.is_set(name);
        let take = |op: &str, k: usize| String::from(&op[k..]);
        if let Some(w) = op.strip_prefix(":-") {
            return if val.is_empty() {
                self.word_text(w)
            } else {
                val
            };
        }
        if let Some(w) = op.strip_prefix(":=") {
            if val.is_empty() {
                let v = self.word_text(w);
                self.set(name, &v);
                return v;
            }
            return val;
        }
        if let Some(w) = op.strip_prefix(":+") {
            return if val.is_empty() {
                String::new()
            } else {
                self.word_text(w)
            };
        }
        if let Some(w) = op.strip_prefix(":?") {
            if val.is_empty() {
                let msg = if w.is_empty() {
                    String::from("parameter null or not set")
                } else {
                    self.word_text(w)
                };
                eprintln!("sh: {name}: {msg}");
                if !self.interactive {
                    self.exit_requested = Some(1);
                }
            }
            return val;
        }
        if let Some(w) = op.strip_prefix('-') {
            return if set { val } else { self.word_text(w) };
        }
        if let Some(w) = op.strip_prefix('=') {
            if !set {
                let v = self.word_text(w);
                self.set(name, &v);
                return v;
            }
            return val;
        }
        if let Some(w) = op.strip_prefix('+') {
            return if set {
                self.word_text(w)
            } else {
                String::new()
            };
        }
        if let Some(w) = op.strip_prefix('?') {
            if !set {
                eprintln!(
                    "sh: {name}: {}",
                    if w.is_empty() { "parameter not set" } else { w }
                );
                if !self.interactive {
                    self.exit_requested = Some(1);
                }
            }
            return val;
        }
        let chars: Vec<char> = val.chars().collect();
        let collect = |c: &[char]| c.iter().collect::<String>();
        for (prefix, longest, suffix) in [
            ("%%", true, true),
            ("%", false, true),
            ("##", true, false),
            ("#", false, false),
        ] {
            if let Some(p) = op.strip_prefix(prefix) {
                let pat = self.pattern_text(p);
                let n = chars.len();
                let mut cuts: Vec<usize> = (0..=n).collect();
                if suffix != longest {
                    cuts.reverse();
                }
                // suffix: try start positions; prefix: try end positions.
                for k in cuts {
                    if suffix {
                        if glob_match(&pat, &chars[k..]) {
                            return collect(&chars[..k]);
                        }
                    } else if glob_match(&pat, &chars[..k]) {
                        return collect(&chars[k..]);
                    }
                }
                return val;
            }
        }
        if let Some(rest) = op.strip_prefix('/') {
            let (all, rest) = match rest.strip_prefix('/') {
                Some(r) => (true, r),
                None => (false, rest),
            };
            let (pat, rep) = match rest.split_once('/') {
                Some((p, r)) => (p, self.word_text(r)),
                None => (rest, String::new()),
            };
            let pat = self.pattern_text(pat);
            let mut out = String::new();
            let mut i = 0;
            let mut done = false;
            while i < chars.len() {
                if !done {
                    if let Some(end) = (i + 1..=chars.len())
                        .rev()
                        .find(|&e| glob_match(&pat, &chars[i..e]))
                    {
                        out.push_str(&rep);
                        i = end;
                        done = !all;
                        continue;
                    }
                }
                out.push(chars[i]);
                i += 1;
            }
            return out;
        }
        if let Some(rest) = op.strip_prefix(':') {
            let (off, len) = match rest.split_once(':') {
                Some((o, l)) => (o, Some(l)),
                None => (rest, None),
            };
            let n = chars.len() as i64;
            let mut o = self.arith(off.trim());
            if o < 0 {
                o = (n + o).max(0);
            }
            let o = o.min(n) as usize;
            let end = match len {
                Some(l) => {
                    let l = self.arith(l.trim());
                    if l < 0 {
                        (n + l).max(o as i64) as usize
                    } else {
                        (o + l as usize).min(n as usize)
                    }
                }
                None => n as usize,
            };
            let _ = take;
            return collect(&chars[o..end]);
        }
        eprintln!("sh: ${{{n}}}: bad substitution");
        String::new()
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
        // "$@" with no positional parameters produces no field at all.
        let only_at = w
            .iter()
            .any(|p| matches!(p, Part::Var(n, true) if n == "@"))
            && w.iter().all(|p| {
                matches!(p, Part::Var(n, true) if n == "@")
                    || matches!(p, Part::Lit(t, true) if t.is_empty())
            });
        if only_at && self.positional.is_empty() {
            return Vec::new();
        }
        for p in w {
            if let Part::Var(n, true) = p {
                if n == "@" {
                    let ps = self.positional.clone();
                    for (k, a) in ps.iter().enumerate() {
                        if k > 0 {
                            fields.push(core::mem::take(&mut cur));
                        }
                        push_str(&mut cur, a, true);
                        have = true;
                    }
                    continue;
                }
            }
            let (text, quoted, splittable) = match p {
                Part::Lit(s, q) => (s.clone(), *q, false),
                Part::Var(n, q) => (self.param(n), *q, !*q),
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
                Part::Var(n, _) => s.push_str(&self.param(n)),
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
        let Ok(cmd) = parse(src, &self.aliases) else {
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
        // Expand $vars and $(...) anywhere in the expression first.
        let text = match Lexer::new(expr).heredoc_word() {
            Ok(w) => self.expand_one(&w),
            Err(_) => String::from(expr),
        };
        let mut e = Arith {
            s: text.as_bytes(),
            i: 0,
            sh: self,
        };
        e.expr()
    }

    // ---- execution ----

    fn stop_requested(&self) -> bool {
        self.exit_requested.is_some() || self.returning
    }

    /// Runs a condition (where `set -e` does not apply).
    fn run_cond(&mut self, c: &Cmd) -> i32 {
        self.cond_depth += 1;
        let st = self.run(c);
        self.cond_depth -= 1;
        st
    }

    /// Runs the commands of traps whose signals arrived.
    fn check_traps(&mut self) {
        let pending = PENDING_TRAPS.swap(0, Ordering::SeqCst);
        if pending == 0 {
            return;
        }
        for sig in 1..32 {
            if pending & (1 << sig) != 0 {
                if let Some(cmd) = self.traps.get(&sig).cloned() {
                    let st = self.last_status;
                    self.run_source(&cmd);
                    self.last_status = st;
                }
            }
        }
    }

    /// Runs the EXIT trap (once) and returns `code`.
    fn finish(&mut self, code: i32) -> i32 {
        if let Some(cmd) = self.traps.remove(&0) {
            self.exit_requested = None;
            self.returning = false;
            self.last_status = code;
            self.run_source(&cmd);
        }
        code
    }

    fn call_function(&mut self, body: &Rc<Cmd>, argv: &[String]) -> i32 {
        if self.func_depth >= 100 {
            eprintln!("sh: {}: maximum function nesting exceeded", argv[0]);
            return 1;
        }
        let saved = core::mem::replace(&mut self.positional, argv[1..].to_vec());
        self.locals.push(Vec::new());
        self.func_depth += 1;
        let mut st = self.run(body);
        if self.returning {
            self.returning = false;
            st = self.last_status;
        }
        self.func_depth -= 1;
        for (k, old) in self.locals.pop().unwrap_or_default().into_iter().rev() {
            match old {
                Some(v) => {
                    self.vars.insert(k, v);
                }
                None => {
                    self.vars.remove(&k);
                }
            }
        }
        self.positional = saved;
        self.last_status = st;
        st
    }

    fn run(&mut self, cmd: &Cmd) -> i32 {
        if self.stop_requested() {
            return self.last_status;
        }
        let st = match cmd {
            Cmd::List(items) => {
                let mut st = self.last_status;
                for (c, bg) in items {
                    self.check_traps();
                    if self.loop_break > 0 || self.loop_continue || self.stop_requested() {
                        break;
                    }
                    st = if *bg {
                        self.run_background(c)
                    } else {
                        self.run(c)
                    };
                    self.last_status = st;
                    if st != 0 && !*bg && self.errexit && self.cond_depth == 0 && !self.returning {
                        self.exit_requested.get_or_insert(st);
                    }
                }
                st
            }
            Cmd::And(a, b) => {
                let s = self.run_cond(a);
                self.last_status = s;
                if s == 0 && !self.stop_requested() {
                    self.run(b)
                } else {
                    s
                }
            }
            Cmd::Or(a, b) => {
                let s = self.run_cond(a);
                self.last_status = s;
                if s != 0 && !self.stop_requested() {
                    self.run(b)
                } else {
                    s
                }
            }
            Cmd::Pipeline(cmds, negate) => {
                if *negate {
                    self.cond_depth += 1;
                }
                let s = self.run_pipeline(cmds, true);
                if *negate {
                    self.cond_depth -= 1;
                    (s == 0) as i32
                } else {
                    s
                }
            }
            Cmd::If(arms, els) => {
                let mut taken = None;
                for (c, b) in arms {
                    if self.run_cond(c) == 0 {
                        taken = Some(b);
                        break;
                    }
                    if self.stop_requested() {
                        return self.last_status;
                    }
                }
                match (taken, els) {
                    (Some(b), _) => self.run(b),
                    (None, Some(e)) => self.run(e),
                    (None, None) => 0,
                }
            }
            Cmd::While(c, b, until) => {
                let mut st = 0;
                loop {
                    let ok = self.run_cond(c) == 0;
                    if ok == *until || self.stop_requested() {
                        break;
                    }
                    st = self.run(b);
                    if self.loop_break > 0 {
                        self.loop_break -= 1;
                        break;
                    }
                    self.loop_continue = false;
                    if self.stop_requested() {
                        break;
                    }
                }
                st
            }
            Cmd::Case(subject, arms) => {
                let s: Vec<char> = self.expand_one(subject).chars().collect();
                let mut st = 0;
                'arms: for (pats, body) in arms {
                    for p in pats {
                        let pat = self.pattern(p);
                        if glob_match(&pat, &s) {
                            st = self.run(body);
                            break 'arms;
                        }
                    }
                }
                st
            }
            Cmd::FuncDef(name, body) => {
                self.functions.insert(name.clone(), body.clone());
                0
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
                    if self.stop_requested() {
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
        if matches!(r.kind, "<<" | "<<q" | "<<<") {
            let Some(t) = r.target.as_ref() else {
                return Err(());
            };
            let mut text = self.expand_one(t);
            if r.kind == "<<<" {
                text.push('\n');
            }
            return self.text_fd(&text).map(Some);
        }
        let path = self.expand_one(r.target.as_ref().unwrap());
        let flags = match r.kind {
            "<" => O_RDONLY,
            "<>" => O_RDWR | O_CREAT,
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

    /// A readable descriptor whose contents are `text` (here-documents):
    /// a pipe for small texts, otherwise an unlinked temporary file.
    fn text_fd(&mut self, text: &str) -> Result<i32, ()> {
        use abi::fcntl::*;
        if text.len() < 32 * 1024 {
            if let Ok([r, w]) = sys::pipe() {
                let _ = io::write_all(w, text.as_bytes());
                let _ = sys::close(w);
                return Ok(r);
            }
        }
        let mut b = [0u8; 4];
        let _ = sys::getrandom(&mut b);
        let path = format!(
            "/tmp/.sh-heredoc-{}-{}",
            sys::getpid(),
            u32::from_le_bytes(b)
        );
        let fd = sys::openat(AT_FDCWD, &fs::cstr(&path), O_RDWR | O_CREAT | O_EXCL, 0o600)
            .map_err(|e| eprintln!("sh: here-document: {e}"))?;
        let _ = fs::remove_file(&path);
        let _ = io::write_all(fd, text.as_bytes());
        let _ = sys::lseek(fd, 0, SEEK_SET);
        Ok(fd)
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
                None if r.dup < 0 => {
                    let _ = sys::close(r.fd);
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
                None if r.dup < 0 => {
                    let _ = sys::close(r.fd);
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
                    if self.xtrace && !assigns.is_empty() {
                        let a: Vec<String> = assigns
                            .iter()
                            .map(|(k, _)| format!("{k}={}", self.get(k)))
                            .collect();
                        eprintln!("+ {}", a.join(" "));
                    }
                    return match self.apply_redirs_saved(redirs) {
                        Ok(_) => self.last_status,
                        Err(_) => 1,
                    };
                }
                if self.xtrace {
                    eprintln!("+ {}", argv.join(" "));
                }
                if let Some(f) = self.functions.get(&argv[0]).cloned() {
                    for (k, v) in assigns {
                        let val = self.expand_one(v);
                        self.set(k, &val);
                    }
                    let saved = match self.apply_redirs_saved(redirs) {
                        Ok(s) => s,
                        Err(_) => return 1,
                    };
                    let st = self.call_function(&f, &argv);
                    drop(saved);
                    return st;
                }
                if argv.len() == 1 && argv[0] == "exec" {
                    // `exec` with only redirections changes the shell's own
                    // descriptors permanently.
                    return match self.apply_redirs(redirs) {
                        Ok(()) => 0,
                        Err(()) => 1,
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
            if let c @ (Cmd::If(..)
            | Cmd::While(..)
            | Cmd::For(..)
            | Cmd::Group(..)
            | Cmd::Case(..)
            | Cmd::FuncDef(..)) = &cmds[0]
            {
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
                if self.xtrace {
                    eprintln!("+ {}", argv.join(" "));
                }
                if let Some(f) = self.functions.get(&argv[0]).cloned() {
                    return self.call_function(&f, &argv);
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

    /// Parses and runs `src` one complete command at a time, so aliases
    /// and functions defined earlier apply to later lines.
    fn run_source(&mut self, src: &str) -> i32 {
        let mut pending = String::new();
        let mut st = 0;
        let mut lines = src.split_inclusive('\n').peekable();
        while let Some(line) = lines.next() {
            pending.push_str(line);
            if !line.ends_with('\n') {
                pending.push('\n');
            }
            if lines.peek().is_some() && incomplete(&pending, &self.aliases) {
                continue;
            }
            let chunk = core::mem::take(&mut pending);
            match parse(&chunk, &self.aliases) {
                Ok(c) => st = self.run(&c),
                Err(e) => {
                    eprintln!("sh: {e}");
                    self.last_status = 2;
                    return 2;
                }
            }
            if self.stop_requested() || self.loop_break > 0 || self.loop_continue {
                break;
            }
        }
        st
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

    fn history_file(&self) -> String {
        match self.vars.get("HISTFILE") {
            Some((f, _)) => f.clone(),
            None => fs::join(&self.get("HOME"), ".sh_history"),
        }
    }

    /// Runs an external command (no function lookup), in a child.
    fn run_external(&mut self, argv: &[String]) -> i32 {
        match sys::fork() {
            Ok(0) => {
                let st = self.exec_external(argv);
                process::exit(st);
            }
            Ok(pid) => process::status_code(process::wait(pid).unwrap_or(0)),
            Err(e) => {
                eprintln!("sh: fork: {e}");
                1
            }
        }
    }

    fn trap(&mut self, argv: &[String]) -> i32 {
        let sig_of = |s: &str| -> Option<u32> {
            if s == "EXIT" || s == "0" {
                Some(0)
            } else {
                abi::signal::from_name(s).filter(|&n| n != SIGKILL && n != SIGSTOP)
            }
        };
        if argv.len() == 1 {
            for (sig, cmd) in &self.traps {
                let name = if *sig == 0 {
                    "EXIT"
                } else {
                    abi::signal::abbrev(*sig)
                };
                println!("trap -- '{cmd}' {name}");
            }
            return 0;
        }
        if argv[1] == "-l" {
            for (n, name) in abi::signal::ABBREV {
                println!("{n:2}) SIG{name}");
            }
            return 0;
        }
        let reset = argv[1] == "-" || (argv.len() == 2 && sig_of(&argv[1]).is_some());
        let (action, sigs): (Option<&str>, &[String]) = if reset {
            (
                None,
                if argv[1] == "-" {
                    &argv[2..]
                } else {
                    &argv[1..]
                },
            )
        } else {
            (Some(argv[1].as_str()), &argv[2..])
        };
        let mut st = 0;
        for s in sigs {
            let Some(sig) = sig_of(s) else {
                eprintln!("trap: {s}: invalid signal specification");
                st = 1;
                continue;
            };
            let interactive_ignored =
                self.interactive && matches!(sig, SIGINT | SIGQUIT | SIGTSTP | SIGTTIN | SIGTTOU);
            match action {
                None => {
                    self.traps.remove(&sig);
                    if sig != 0 {
                        let h = if interactive_ignored {
                            Handler::Ignore
                        } else {
                            Handler::Default
                        };
                        let _ = sig::signal(sig, h);
                    }
                }
                Some(cmd) => {
                    self.traps.insert(sig, String::from(cmd));
                    if sig != 0 {
                        let h = if cmd.is_empty() {
                            Handler::Ignore
                        } else {
                            Handler::Func(on_trap_signal)
                        };
                        let _ = sig::signal(sig, h);
                    }
                }
            }
        }
        st
    }

    fn getopts(&mut self, argv: &[String]) -> i32 {
        if argv.len() < 3 {
            eprintln!("getopts: usage: getopts optstring name [arg...]");
            return 2;
        }
        let spec = argv[1].clone();
        let name = argv[2].clone();
        let args: Vec<String> = if argv.len() > 3 {
            argv[3..].to_vec()
        } else {
            self.positional.clone()
        };
        let silent = spec.starts_with(':');
        let mut optind: usize = self.get("OPTIND").parse().unwrap_or(1).max(1);
        if optind == 1 && self.getopts_sub > 0 && !self.vars.contains_key("OPTIND") {
            self.getopts_sub = 0;
        }
        if self.getopts_sub == 0 {
            let Some(a) = args.get(optind - 1) else {
                self.set(&name, "?");
                return 1;
            };
            if a == "--" {
                self.set("OPTIND", &format!("{}", optind + 1));
                self.set(&name, "?");
                return 1;
            }
            if !a.starts_with('-') || a == "-" {
                self.set(&name, "?");
                return 1;
            }
            self.getopts_sub = 1;
        }
        let cur: Vec<char> = args[optind - 1].chars().collect();
        let c = cur[self.getopts_sub];
        self.getopts_sub += 1;
        let at_end = self.getopts_sub >= cur.len();
        let pos = spec.chars().position(|x| x == c && x != ':');
        match pos {
            None => {
                if silent {
                    self.set("OPTARG", &String::from(c));
                } else {
                    eprintln!("{}: illegal option -- {c}", self.arg0);
                    self.vars.remove("OPTARG");
                }
                self.set(&name, "?");
                if at_end {
                    optind += 1;
                    self.getopts_sub = 0;
                }
            }
            Some(p) => {
                let wants = spec.chars().nth(p + 1) == Some(':');
                self.set(&name, &String::from(c));
                if wants {
                    if !at_end {
                        let rest: String = cur[self.getopts_sub..].iter().collect();
                        self.set("OPTARG", &rest);
                        optind += 1;
                    } else if let Some(v) = args.get(optind) {
                        let v = v.clone();
                        self.set("OPTARG", &v);
                        optind += 2;
                    } else {
                        if silent {
                            self.set(&name, ":");
                            self.set("OPTARG", &String::from(c));
                        } else {
                            eprintln!("{}: option requires an argument -- {c}", self.arg0);
                            self.set(&name, "?");
                        }
                        optind += 1;
                    }
                    self.getopts_sub = 0;
                } else if at_end {
                    optind += 1;
                    self.getopts_sub = 0;
                }
            }
        }
        self.set("OPTIND", &format!("{optind}"));
        0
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
            "echo" => {
                let out = apps::shutil::echo(argv);
                let _ = io::write_all(1, out.as_bytes());
                0
            }
            "printf" => {
                let Some(fmt) = argv.get(1) else {
                    eprintln!("printf: usage: printf format [args...]");
                    return 2;
                };
                let (out, ok) = apps::shutil::printf(fmt, &argv[2..], &mut |e| eprintln!("{e}"));
                let _ = io::write_all(1, out.as_bytes());
                (!ok) as i32
            }
            "test" | "[" => apps::shutil::test_main(argv, &mut |e| eprintln!("{e}")),
            "alias" => {
                let mut st = 0;
                if argv.len() == 1 {
                    for (k, v) in &self.aliases {
                        println!("alias {k}='{v}'");
                    }
                }
                for a in &argv[1..] {
                    match a.split_once('=') {
                        Some((k, v)) => {
                            self.aliases.insert(String::from(k), String::from(v));
                        }
                        None => match self.aliases.get(a) {
                            Some(v) => println!("alias {a}='{v}'"),
                            None => {
                                eprintln!("alias: {a}: not found");
                                st = 1;
                            }
                        },
                    }
                }
                st
            }
            "unalias" => {
                if arg(1) == Some("-a") {
                    self.aliases.clear();
                    return 0;
                }
                let mut st = 0;
                for a in &argv[1..] {
                    if self.aliases.remove(a).is_none() {
                        eprintln!("unalias: {a}: not found");
                        st = 1;
                    }
                }
                st
            }
            "trap" => self.trap(argv),
            "local" => {
                if self.locals.is_empty() {
                    eprintln!("local: can only be used in a function");
                    return 1;
                }
                for a in &argv[1..] {
                    let (k, v) = match a.split_once('=') {
                        Some((k, v)) => (k, Some(v)),
                        None => (a.as_str(), None),
                    };
                    let frame = self.locals.last().unwrap();
                    if !frame.iter().any(|(n, _)| n == k) {
                        let old = self.vars.get(k).cloned();
                        self.locals.last_mut().unwrap().push((String::from(k), old));
                    }
                    let exported = self.vars.get(k).is_some_and(|e| e.1);
                    let val = match v {
                        Some(v) => String::from(v),
                        None => self.get(k),
                    };
                    self.vars.insert(String::from(k), (val, exported));
                }
                0
            }
            "return" => {
                if self.func_depth == 0 && !self.sourcing {
                    eprintln!("return: can only be used in a function or sourced script");
                    return 1;
                }
                let code = arg(1)
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(self.last_status);
                self.last_status = code;
                self.returning = true;
                code
            }
            "getopts" => self.getopts(argv),
            "eval" => {
                let src = argv[1..].join(" ");
                self.run_source(&src)
            }
            "command" => {
                if matches!(arg(1), Some("-v") | Some("-V")) {
                    let mut st = 0;
                    for a in &argv[2..] {
                        if is_builtin(a) || self.functions.contains_key(a) {
                            println!("{a}");
                        } else if let Some(p) = process::find_in_path(a) {
                            println!("{p}");
                        } else {
                            st = 1;
                        }
                    }
                    return st;
                }
                if argv.len() < 2 {
                    return 0;
                }
                let rest = &argv[1..];
                if is_builtin(&rest[0]) {
                    return self.builtin(rest);
                }
                self.run_external(rest)
            }
            "history" => {
                match arg(1) {
                    Some("-c") => {
                        if let Some(ed) = self.editor.as_mut() {
                            ed.history.clear();
                        }
                        let f = self.history_file();
                        let _ = fs::write(&f, b"");
                    }
                    n => {
                        let hist: Vec<String> = self
                            .editor
                            .as_ref()
                            .map(|e| e.history.clone())
                            .unwrap_or_default();
                        let skip = n
                            .and_then(|n| n.parse::<usize>().ok())
                            .map_or(0, |n| hist.len().saturating_sub(n));
                        for (i, h) in hist.iter().enumerate().skip(skip) {
                            println!("{:5}  {h}", i + 1);
                        }
                    }
                }
                0
            }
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
                if argv.len() == 1 {
                    for (k, (v, _)) in &self.vars {
                        println!("{k}={v}");
                    }
                    return 0;
                }
                let mut i = 1;
                while i < argv.len() {
                    let a = &argv[i];
                    if a == "--" {
                        i += 1;
                        self.positional = argv[i..].to_vec();
                        return 0;
                    }
                    let on = a.starts_with('-');
                    if !(on || a.starts_with('+')) || a.len() < 2 {
                        break;
                    }
                    if &a[1..] == "o" {
                        i += 1;
                        match arg(i) {
                            Some("errexit") => self.errexit = on,
                            Some("xtrace") => self.xtrace = on,
                            Some(o) => {
                                eprintln!("set: {o}: unsupported option");
                                return 2;
                            }
                            None => {
                                println!("errexit\t{}", if self.errexit { "on" } else { "off" });
                                println!("xtrace\t{}", if self.xtrace { "on" } else { "off" });
                            }
                        }
                        i += 1;
                        continue;
                    }
                    for c in a[1..].chars() {
                        match c {
                            'e' => self.errexit = on,
                            'x' => self.xtrace = on,
                            'u' | 'f' | 'm' | 'b' | 'C' | 'h' => {}
                            _ => {
                                eprintln!("set: -{c}: invalid option");
                                return 2;
                            }
                        }
                    }
                    i += 1;
                }
                if i < argv.len() {
                    self.positional = argv[i..].to_vec();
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
                let mut names: Vec<&String> = Vec::new();
                let mut i = 1;
                while i < argv.len() {
                    match argv[i].as_str() {
                        "-r" | "-s" => {}
                        "-p" => {
                            i += 1;
                            if let Some(p) = argv.get(i) {
                                eprint!("{p}");
                            }
                        }
                        _ => names.push(&argv[i]),
                    }
                    i += 1;
                }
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
                if arg(1) == Some("-l") {
                    let names: Vec<&str> = abi::signal::ABBREV.iter().map(|(_, n)| *n).collect();
                    println!("{}", names.join(" "));
                    return 0;
                }
                let mut i = 1;
                while i < argv.len() {
                    let a = &argv[i];
                    i += 1;
                    if a == "-s" {
                        let Some(n) = argv.get(i).and_then(|n| abi::signal::from_name(n)) else {
                            eprintln!("kill: -s: invalid signal");
                            return 1;
                        };
                        sig = n;
                        i += 1;
                        continue;
                    }
                    if let Some(s) = a.strip_prefix('-') {
                        match abi::signal::from_name(s) {
                            Some(n) => sig = n,
                            None => {
                                eprintln!("kill: {s}: invalid signal");
                                return 1;
                            }
                        }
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
                let path = if f.contains('/') || fs::exists(f) {
                    String::from(f)
                } else {
                    process::find_in_path(f).unwrap_or_else(|| String::from(f))
                };
                match fs::read_to_string(&path) {
                    Ok(src) => {
                        let was = core::mem::replace(&mut self.sourcing, true);
                        let saved = (argv.len() > 2)
                            .then(|| core::mem::replace(&mut self.positional, argv[2..].to_vec()));
                        let mut st = self.run_source(&src);
                        if self.returning {
                            self.returning = false;
                            st = self.last_status;
                        }
                        if let Some(p) = saved {
                            self.positional = p;
                        }
                        self.sourcing = was;
                        st
                    }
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
                    if let Some(v) = self.aliases.get(a) {
                        println!("{a} is aliased to '{v}'");
                    } else if KEYWORDS.contains(&a.as_str()) {
                        println!("{a} is a shell keyword");
                    } else if self.functions.contains_key(a) {
                        println!("{a} is a function");
                    } else if is_builtin(a) {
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
                print!(
                    "Rux32 sh builtins:
  cd [dir]  pwd  exit [n]  export [k=v]  unset k  set [-ex] [args]  shift [n]
  read [-p prompt] [var...]  echo  printf  test/[  eval  command  type
  alias [k=v]  unalias  local  return [n]  getopts  trap [cmd] [sig]
  jobs  fg [%n]  bg [%n]  wait  kill  exec cmd  umask [mode]
  . file  source file  history [-c]  break [n]  continue  help
Syntax:
  a | b   a && b   a || b   a; b   a &   (a)   {{ a; }}   ! a
  < > >> 2> 2>&1 &> <&n >&- <<EOF <<-EOF <<'EOF' <<<word
  if c; then a; elif d; then b; else e; fi
  while c; do a; done   until c; do a; done   for x in w...; do a; done
  case $x in a|b) cmd;; *) cmd;; esac      name() {{ cmd; }}
  $VAR ${{VAR}} ${{V:-d}} ${{V:=d}} ${{V:+a}} ${{#V}} ${{V%p}} ${{V#p}} ${{V/a/b}} ${{V:1:2}}
  $? $$ $! $# $@ $* $0 $1.. $(cmd) `cmd` $((1+2)) * ? [abc] ~
Editing keys: arrows, Home/End, ^A ^E ^K ^U ^W ^Y ^L ^R, Tab completes.
Programs are in /bin (try: ls /bin, or man <command>).
"
                );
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
            | "echo"
            | "printf"
            | "test"
            | "["
            | "alias"
            | "unalias"
            | "trap"
            | "local"
            | "return"
            | "getopts"
            | "eval"
            | "command"
            | "history"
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

/// Names of builtins (for completion).
const BUILTINS: &[&str] = &[
    "alias", "bg", "break", "cd", "command", "continue", "echo", "eval", "exec", "exit", "export",
    "false", "fg", "getopts", "help", "history", "jobs", "kill", "local", "printf", "pwd", "read",
    "return", "set", "shift", "source", "test", "trap", "true", "type", "umask", "unalias",
    "unset", "wait",
];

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
        Some('\\') if pat.len() > 1 => {
            !s.is_empty() && s[0] == pat[1] && glob_match(&pat[2..], &s[1..])
        }
        Some('*') => {
            let rest = &pat[1..];
            if rest.is_empty() {
                return true;
            }
            (0..=s.len()).any(|i| glob_match(rest, &s[i..]))
        }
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
// Prompt, completion and history expansion

fn user_name(uid: u32) -> String {
    apps::user_name(uid).unwrap_or_else(|| format!("{uid}"))
}

/// Expands the prompt escapes `\u \h \H \w \W \$ \n \e \[ \] \\ \t`.
fn prompt(sh: &Shell, ps: Option<&str>) -> String {
    let cwd = fs::getcwd().unwrap_or_default();
    let home = sh.get("HOME");
    let short =
        if !home.is_empty() && home != "/" && (cwd == home || cwd.starts_with(&format!("{home}/")))
        {
            format!("~{}", &cwd[home.len()..])
        } else {
            cwd.clone()
        };
    let default = "\\u@\\h:\\w$ ";
    let ps = match ps {
        Some(p) => String::from(p),
        None => sh
            .vars
            .get("PS1")
            .map_or(String::from(default), |v| v.0.clone()),
    };
    let mut out = String::new();
    let mut it = ps.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('u') => out.push_str(&user_name(sys::geteuid())),
            Some('h') | Some('H') => {
                let n = sys::uname().map(|u| {
                    let end = u.nodename.iter().position(|&b| b == 0).unwrap_or(65);
                    String::from_utf8_lossy(&u.nodename[..end]).into_owned()
                });
                let n = n.unwrap_or_else(|_| String::from("rux32"));
                out.push_str(n.split('.').next().unwrap_or(&n));
            }
            Some('w') => out.push_str(&short),
            Some('W') => {
                if short == "~" || cwd == "/" {
                    out.push_str(&short);
                } else {
                    out.push_str(fs::basename(&cwd));
                }
            }
            Some('$') => out.push(if sys::geteuid() == 0 { '#' } else { '$' }),
            Some('n') => out.push('\n'),
            Some('e') => out.push('\x1b'),
            Some('[') => out.push('\x01'),
            Some(']') => out.push('\x02'),
            Some('t') => {
                let t = (ulib::time::now() % 86400) as u32;
                out.push_str(&format!("{:02}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60));
            }
            Some('\\') => out.push('\\'),
            Some('0') => {
                // \033 style octal escape
                let a: String = it.clone().take(2).collect();
                if a == "33" {
                    it.next();
                    it.next();
                    out.push('\x1b');
                } else {
                    out.push('\0');
                }
            }
            Some(o) => {
                out.push('\\');
                out.push(o);
            }
            None => out.push('\\'),
        }
    }
    // The \[ \] markers only matter for width computation.
    out.replace(['\x01', '\x02'], "")
}

/// Tab completion: commands in the first word, files elsewhere.
fn complete(sh: &Shell, line: &str, pos: usize) -> (usize, Vec<String>) {
    let before = &line[..pos];
    let start = before
        .rfind([' ', '\t', '|', ';', '&', '(', '<', '>'])
        .map_or(0, |i| i + 1);
    let word = &before[start..];
    let head = before[..start].trim_end();
    let command_pos = head.is_empty() || head.ends_with(['|', ';', '&', '(']);
    let mut out: Vec<String> = Vec::new();
    if command_pos && !word.contains('/') {
        for b in BUILTINS {
            if b.starts_with(word) {
                out.push(String::from(*b));
            }
        }
        for k in sh.functions.keys().chain(sh.aliases.keys()) {
            if k.starts_with(word) {
                out.push(k.clone());
            }
        }
        for dir in sh.get("PATH").split(':') {
            if let Ok(ents) = fs::read_dir(if dir.is_empty() { "." } else { dir }) {
                for e in ents {
                    if e.name.starts_with(word) && !e.name.starts_with('.') {
                        out.push(e.name);
                    }
                }
            }
        }
    } else {
        // Files: complete the last path component.
        let (dir, base) = match word.rfind('/') {
            Some(i) => (&word[..=i], &word[i + 1..]),
            None => ("", word),
        };
        let real_dir = if let Some(rest) = dir.strip_prefix("~/") {
            format!("{}/{rest}", sh.get("HOME"))
        } else if dir.is_empty() {
            String::from(".")
        } else {
            String::from(dir)
        };
        if let Ok(ents) = fs::read_dir(&real_dir) {
            for e in ents {
                if e.name == "." || e.name == ".." {
                    continue;
                }
                if !e.name.starts_with(base) || (e.name.starts_with('.') && !base.starts_with('.'))
                {
                    continue;
                }
                let mut c = format!("{dir}{}", e.name);
                if fs::is_dir(&fs::join(&real_dir, &e.name)) {
                    c.push('/');
                }
                out.push(c);
            }
        }
    }
    out.sort();
    out.dedup();
    (start, out)
}

/// History expansion: `!!`, `!n`, `!-n`, `!prefix` (outside single quotes).
fn expand_history(line: &str, hist: &[String]) -> Result<Option<String>, String> {
    if !line.contains('!') {
        return Ok(None);
    }
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::new();
    let mut changed = false;
    let mut in_sq = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' {
            in_sq = !in_sq;
        }
        if c == '\\' && i + 1 < chars.len() {
            out.push(c);
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        // `$!` and `${!...}` are parameters, not history references.
        let param =
            i > 0 && (chars[i - 1] == '$' || (chars[i - 1] == '{' && i > 1 && chars[i - 2] == '$'));
        if c != '!' || in_sq || param || i + 1 >= chars.len() {
            out.push(c);
            i += 1;
            continue;
        }
        let n = chars[i + 1];
        let (entry, len): (Option<&String>, usize) = if n == '!' {
            (hist.last(), 2)
        } else if n.is_ascii_digit()
            || (n == '-' && chars.get(i + 2).is_some_and(|c| c.is_ascii_digit()))
        {
            let mut j = i + 2;
            while j < chars.len() && chars[j].is_ascii_digit() {
                j += 1;
            }
            let num: String = chars[i + 1..j].iter().collect();
            let k: i64 = num.parse().unwrap_or(0);
            let idx = if k < 0 { hist.len() as i64 + k } else { k - 1 };
            (usize::try_from(idx).ok().and_then(|i| hist.get(i)), j - i)
        } else if n.is_ascii_alphabetic() || n == '/' || n == '.' {
            let mut j = i + 1;
            while j < chars.len() && !chars[j].is_whitespace() && chars[j] != ';' {
                j += 1;
            }
            let prefix: String = chars[i + 1..j].iter().collect();
            (hist.iter().rev().find(|h| h.starts_with(&prefix)), j - i)
        } else {
            out.push(c);
            i += 1;
            continue;
        };
        match entry {
            Some(e) => {
                out.push_str(e);
                changed = true;
                i += len;
            }
            None => {
                let ev: String = chars[i..i + len].iter().collect();
                return Err(format!("{ev}: event not found"));
            }
        }
    }
    Ok(changed.then_some(out))
}

#[no_mangle]
pub fn main() -> i32 {
    let mut sh = Shell::new();
    let args = env::args();
    let login =
        args.first().is_some_and(|a| a.starts_with('-')) || args.get(1).is_some_and(|a| a == "-l");
    // sh -c "command" [name [args]]
    if args.len() >= 3 && args[1] == "-c" {
        if let Some(n) = args.get(3) {
            sh.arg0 = n.clone();
        }
        sh.positional = args.get(4..).map(|a| a.to_vec()).unwrap_or_default();
        let st = sh.run_source(&args[2]);
        let code = sh.exit_requested.unwrap_or(st);
        return sh.finish(code);
    }
    // sh script [args]
    if args.len() >= 2 && !args[1].starts_with('-') {
        sh.positional = args[2..].to_vec();
        sh.arg0 = args[1].clone();
        return match fs::read_to_string(&args[1]) {
            Ok(src) => {
                let st = sh.run_source(&src);
                let code = sh.exit_requested.unwrap_or(st);
                sh.finish(code)
            }
            Err(e) => {
                eprintln!("sh: {}: {e}", args[1]);
                127
            }
        };
    }
    sh.arg0 = args.first().cloned().unwrap_or_else(|| String::from("sh"));

    sh.interactive = ulib::term::is_tty(0);
    if sh.interactive {
        let pid = sys::getpid();
        let _ = sys::setpgid(0, pid);
        sh.shell_pgid = pid;
        set_fg(pid);
        for s in [SIGINT, SIGQUIT, SIGTSTP, SIGTTIN, SIGTTOU] {
            let _ = sig::signal(s, Handler::Ignore);
        }
    }
    if login {
        for f in ["/etc/profile", &fs::join(&sh.get("HOME"), ".profile")] {
            if let Ok(src) = fs::read_to_string(f) {
                sh.run_source(&src);
            }
        }
    }
    if sh.interactive {
        let rc = match sh.vars.get("ENV") {
            Some((e, _)) => e.clone(),
            None => fs::join(&sh.get("HOME"), ".shrc"),
        };
        if let Ok(src) = fs::read_to_string(&rc) {
            sh.run_source(&src);
        }
        let mut ed = Editor::new();
        ed.load_history(&sh.history_file());
        sh.editor = Some(ed);
    }

    let mut reader = io::LineReader::new(0);
    let mut pending = String::new();
    loop {
        sh.reap_jobs();
        sh.check_traps();
        if let Some(code) = sh.exit_requested {
            return sh.finish(code);
        }
        let line = if let Some(mut ed) = sh.editor.take() {
            let p = if pending.is_empty() {
                prompt(&sh, None)
            } else {
                prompt(&sh, Some(sh.vars.get("PS2").map_or("> ", |v| v.0.as_str())))
            };
            let r = ed.read_line(&p, Some(&mut |l: &str, pos: usize| complete(&sh, l, pos)));
            sh.editor = Some(ed);
            match r {
                lineedit::Read::Line(l) => l.into_bytes(),
                lineedit::Read::Interrupted => {
                    pending.clear();
                    sh.last_status = 130;
                    continue;
                }
                lineedit::Read::Eof => {
                    if !pending.is_empty() {
                        pending.clear();
                        continue;
                    }
                    println!("exit");
                    let code = sh.last_status;
                    return sh.finish(code);
                }
            }
        } else {
            match reader.read_line() {
                Ok(Some(l)) => l,
                Ok(None) => {
                    let code = sh.last_status;
                    return sh.finish(code);
                }
                Err(_) => continue, // interrupted
            }
        };
        let mut text = String::from_utf8_lossy(&line).into_owned();
        if let Some(ed) = sh.editor.as_ref() {
            match expand_history(&text, &ed.history) {
                Ok(Some(t)) => {
                    println!("{t}");
                    text = t;
                }
                Ok(None) => {}
                Err(e) => {
                    eprintln!("sh: {e}");
                    sh.last_status = 1;
                    continue;
                }
            }
        }
        pending.push_str(&text);
        pending.push('\n');
        if incomplete(&pending, &sh.aliases) {
            continue;
        }
        let src = core::mem::take(&mut pending);
        if sh.editor.is_some() {
            let hf = sh.history_file();
            if let Some(ed) = sh.editor.as_mut() {
                ed.add_history(src.trim_end(), Some(&hf));
            }
        }
        match parse(&src, &sh.aliases) {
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
        sh.returning = false;
    }
}
