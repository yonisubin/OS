//! awk: pattern scanning and processing language (POSIX awk).
//!
//! Patterns (BEGIN, END, expressions, regexes, ranges), actions, user
//! functions, associative arrays, getline, output redirection (`>`, `>>`,
//! `|`), and the standard built-in functions and variables.
#![no_std]
#![no_main]

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use apps::Out;
use textkit::fmath;
use textkit::regex::Regex;
use ulib::prelude::*;

extern crate alloc;

// ---------------------------------------------------------------------------
// Lexer

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Str(String),
    Regex(String),
    Name(String),
    Func(String), // name immediately followed by '('
    Builtin(String),
    Kw(&'static str),
    Op(&'static str),
    Newline,
    Eof,
}

const KEYWORDS: &[&str] = &[
    "BEGIN", "END", "function", "func", "if", "else", "while", "for", "do", "break", "continue",
    "next", "nextfile", "exit", "return", "delete", "in", "getline", "print", "printf",
];
const BUILTINS: &[&str] = &[
    "length", "substr", "index", "split", "sub", "gsub", "match", "sprintf", "tolower", "toupper",
    "int", "sqrt", "exp", "log", "sin", "cos", "atan2", "rand", "srand", "system", "close",
    "fflush",
];
const OPS: &[&str] = &[
    "+=", "-=", "*=", "/=", "%=", "^=", "**=", "==", "<=", ">=", "!=", "++", "--", "&&", "||",
    ">>", "!~", "**", "{", "}", "(", ")", "[", "]", ";", ",", "+", "-", "*", "/", "%", "^", "!",
    ">", "<", "|", "?", ":", "~", "$", "=",
];

fn lex(src: &str) -> Result<Vec<Tok>, String> {
    let s: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut out: Vec<Tok> = Vec::new();
    while i < s.len() {
        let c = s[i];
        if c == ' ' || c == '\t' || c == '\r' {
            i += 1;
            continue;
        }
        if c == '\\' && s.get(i + 1) == Some(&'\n') {
            i += 2;
            continue;
        }
        if c == '#' {
            while i < s.len() && s[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '\n' {
            out.push(Tok::Newline);
            i += 1;
            continue;
        }
        if c.is_ascii_digit() || (c == '.' && s.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
            let st = i;
            if c == '0' && matches!(s.get(i + 1), Some('x') | Some('X')) {
                i += 2;
                while i < s.len() && s[i].is_ascii_hexdigit() {
                    i += 1;
                }
                let t: String = s[st + 2..i].iter().collect();
                out.push(Tok::Num(i64::from_str_radix(&t, 16).unwrap_or(0) as f64));
                continue;
            }
            while i < s.len() && (s[i].is_ascii_digit() || s[i] == '.') {
                i += 1;
            }
            if i < s.len() && (s[i] == 'e' || s[i] == 'E') {
                let save = i;
                i += 1;
                if i < s.len() && (s[i] == '+' || s[i] == '-') {
                    i += 1;
                }
                if i < s.len() && s[i].is_ascii_digit() {
                    while i < s.len() && s[i].is_ascii_digit() {
                        i += 1;
                    }
                } else {
                    i = save;
                }
            }
            let t: String = s[st..i].iter().collect();
            out.push(Tok::Num(t.parse().map_err(|_| format!("bad number {t}"))?));
            continue;
        }
        if c.is_alphabetic() || c == '_' {
            let st = i;
            while i < s.len() && (s[i].is_alphanumeric() || s[i] == '_') {
                i += 1;
            }
            let w: String = s[st..i].iter().collect();
            if let Some(k) = KEYWORDS.iter().find(|k| **k == w) {
                out.push(Tok::Kw(k));
            } else if BUILTINS.contains(&w.as_str()) {
                out.push(Tok::Builtin(w));
            } else if s.get(i) == Some(&'(') {
                out.push(Tok::Func(w));
            } else {
                out.push(Tok::Name(w));
            }
            continue;
        }
        if c == '"' {
            i += 1;
            let mut t = String::new();
            loop {
                let Some(&ch) = s.get(i) else {
                    return Err(String::from("unterminated string"));
                };
                i += 1;
                match ch {
                    '"' => break,
                    '\\' => {
                        let e = s.get(i).copied().unwrap_or('\\');
                        i += 1;
                        match e {
                            'n' => t.push('\n'),
                            't' => t.push('\t'),
                            'r' => t.push('\r'),
                            '\\' => t.push('\\'),
                            '"' => t.push('"'),
                            '/' => t.push('/'),
                            'a' => t.push('\x07'),
                            'b' => t.push('\x08'),
                            'f' => t.push('\x0c'),
                            'v' => t.push('\x0b'),
                            '0'..='7' => {
                                let mut v = e as u32 - '0' as u32;
                                for _ in 0..2 {
                                    match s.get(i) {
                                        Some(d @ '0'..='7') => {
                                            v = v * 8 + (*d as u32 - '0' as u32);
                                            i += 1;
                                        }
                                        _ => break,
                                    }
                                }
                                t.push(char::from_u32(v).unwrap_or('?'));
                            }
                            '\n' => {}
                            o => {
                                t.push('\\');
                                t.push(o);
                            }
                        }
                    }
                    _ => t.push(ch),
                }
            }
            out.push(Tok::Str(t));
            continue;
        }
        if c == '/' && regex_allowed(out.last()) {
            i += 1;
            let mut t = String::new();
            let mut in_class = false;
            loop {
                let Some(&ch) = s.get(i) else {
                    return Err(String::from("unterminated regex"));
                };
                i += 1;
                if ch == '\n' {
                    return Err(String::from("newline in regex"));
                }
                if ch == '\\' {
                    let n = s.get(i).copied().unwrap_or('\\');
                    i += 1;
                    if n == '/' {
                        t.push('/');
                    } else {
                        t.push('\\');
                        t.push(n);
                    }
                    continue;
                }
                if ch == '[' {
                    in_class = true;
                } else if ch == ']' {
                    in_class = false;
                } else if ch == '/' && !in_class {
                    break;
                }
                t.push(ch);
            }
            out.push(Tok::Regex(t));
            continue;
        }
        let rest: String = s[i..(i + 3).min(s.len())].iter().collect();
        match OPS.iter().find(|o| rest.starts_with(**o)) {
            Some(o) => {
                out.push(Tok::Op(o));
                i += o.chars().count();
            }
            None => return Err(format!("unexpected character '{c}'")),
        }
    }
    out.push(Tok::Eof);
    Ok(out)
}

fn regex_allowed(prev: Option<&Tok>) -> bool {
    !matches!(
        prev,
        Some(Tok::Num(_))
            | Some(Tok::Str(_))
            | Some(Tok::Name(_))
            | Some(Tok::Builtin(_))
            | Some(Tok::Op(")"))
            | Some(Tok::Op("]"))
            | Some(Tok::Op("$"))
            | Some(Tok::Op("++"))
            | Some(Tok::Op("--"))
    )
}

// ---------------------------------------------------------------------------
// AST

#[derive(Debug, Clone)]
enum Lv {
    Var(String),
    Field(Box<Expr>),
    Elem(String, Vec<Expr>),
}

#[derive(Debug, Clone)]
enum Expr {
    Num(f64),
    Str(String),
    Regex(Rc<Regex>),
    Lv(Lv),
    Assign(&'static str, Lv, Box<Expr>),
    Cond(Box<Expr>, Box<Expr>, Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    In(Vec<Expr>, String),
    Match(bool, Box<Expr>, Box<Expr>),
    Bin(&'static str, Box<Expr>, Box<Expr>),
    Concat(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    Neg(Box<Expr>),
    Plus(Box<Expr>),
    IncDec(bool, bool, Lv), // (increment?, prefix?, target)
    Call(String, Vec<Expr>),
    Builtin(String, Vec<Expr>),
    /// getline [var] [< file] / cmd | getline [var]
    Getline(Option<Lv>, Option<Box<Expr>>, bool),
    Group(Box<Expr>),
}

#[derive(Debug, Clone)]
enum Redirect {
    None,
    File(Expr, bool),
    Pipe(Expr),
}

#[derive(Debug, Clone)]
enum Stmt {
    Expr(Expr),
    Print(Vec<Expr>, Redirect),
    Printf(Vec<Expr>, Redirect),
    If(Expr, Box<Stmt>, Option<Box<Stmt>>),
    While(Expr, Box<Stmt>),
    Do(Box<Stmt>, Expr),
    For(
        Option<Box<Stmt>>,
        Option<Expr>,
        Option<Box<Stmt>>,
        Box<Stmt>,
    ),
    ForIn(String, String, Box<Stmt>),
    Block(Vec<Stmt>),
    Next,
    NextFile,
    Exit(Option<Expr>),
    Return(Option<Expr>),
    Break,
    Continue,
    Delete(String, Option<Vec<Expr>>),
    Getline(Expr),
}

/// A parsed program: pattern-action items and functions.
type Program = (Vec<(Pattern, Option<Stmt>)>, BTreeMap<String, Rc<Func>>);

enum Pattern {
    Begin,
    End,
    All,
    Expr(Expr),
    Range(Expr, Expr, bool),
}

struct Func {
    params: Vec<String>,
    body: Stmt,
}

// ---------------------------------------------------------------------------
// Parser

struct P {
    t: Vec<Tok>,
    i: usize,
    /// Inside `print` arguments: `>` is a redirection, not a comparison.
    no_gt: bool,
    /// Inside a `for (x in a)` header guess.
    no_in: bool,
}

impl P {
    fn peek(&self) -> &Tok {
        &self.t[self.i]
    }
    fn next(&mut self) -> Tok {
        let t = self.t[self.i].clone();
        if self.i < self.t.len() - 1 {
            self.i += 1;
        }
        t
    }
    fn is_op(&self, o: &str) -> bool {
        matches!(self.peek(), Tok::Op(x) if *x == o)
    }
    fn is_kw(&self, k: &str) -> bool {
        matches!(self.peek(), Tok::Kw(x) if *x == k)
    }
    fn eat_op(&mut self, o: &str) -> bool {
        if self.is_op(o) {
            self.next();
            true
        } else {
            false
        }
    }
    fn expect(&mut self, o: &str) -> Result<(), String> {
        if self.eat_op(o) {
            Ok(())
        } else {
            Err(format!(
                "syntax error: expected '{o}' near {:?}",
                self.peek()
            ))
        }
    }
    fn nl(&mut self) {
        while matches!(self.peek(), Tok::Newline) {
            self.next();
        }
    }
    fn terms(&mut self) {
        while matches!(self.peek(), Tok::Newline | Tok::Op(";")) {
            self.next();
        }
    }

    fn program(&mut self) -> Result<Program, String> {
        let mut items = Vec::new();
        let mut funcs = BTreeMap::new();
        loop {
            self.terms();
            if matches!(self.peek(), Tok::Eof) {
                break;
            }
            if self.is_kw("function") || self.is_kw("func") {
                self.next();
                let name = match self.next() {
                    Tok::Func(n) | Tok::Name(n) => n,
                    t => return Err(format!("bad function name {t:?}")),
                };
                self.expect("(")?;
                let mut params = Vec::new();
                while !self.is_op(")") {
                    match self.next() {
                        Tok::Name(n) => params.push(n),
                        t => return Err(format!("bad parameter {t:?}")),
                    }
                    self.nl();
                    if !self.eat_op(",") {
                        break;
                    }
                    self.nl();
                }
                self.expect(")")?;
                self.nl();
                let body = self.block()?;
                funcs.insert(name, Rc::new(Func { params, body }));
                continue;
            }
            let pat = if self.is_kw("BEGIN") {
                self.next();
                Pattern::Begin
            } else if self.is_kw("END") {
                self.next();
                Pattern::End
            } else if self.is_op("{") {
                Pattern::All
            } else {
                let a = self.expr()?;
                if self.eat_op(",") {
                    self.nl();
                    let b = self.expr()?;
                    Pattern::Range(a, b, false)
                } else {
                    Pattern::Expr(a)
                }
            };
            let action = if self.is_op("{") {
                Some(self.block()?)
            } else {
                None
            };
            if action.is_none() && matches!(pat, Pattern::Begin | Pattern::End) {
                return Err(String::from("BEGIN/END need an action"));
            }
            items.push((pat, action));
        }
        Ok((items, funcs))
    }

    fn block(&mut self) -> Result<Stmt, String> {
        self.expect("{")?;
        let mut v = Vec::new();
        loop {
            self.terms();
            if self.eat_op("}") {
                break;
            }
            if matches!(self.peek(), Tok::Eof) {
                return Err(String::from("unexpected end of program, missing '}'"));
            }
            v.push(self.stmt()?);
        }
        Ok(Stmt::Block(v))
    }

    fn simple_end(&mut self) -> Result<(), String> {
        if self.eat_op(";") || matches!(self.peek(), Tok::Newline) {
            self.nl();
            return Ok(());
        }
        if self.is_op("}") || matches!(self.peek(), Tok::Eof) {
            return Ok(());
        }
        Err(format!("syntax error near {:?}", self.peek()))
    }

    fn stmt(&mut self) -> Result<Stmt, String> {
        if self.is_op("{") {
            return self.block();
        }
        if self.eat_op(";") {
            return Ok(Stmt::Block(Vec::new()));
        }
        if let Tok::Kw(k) = self.peek().clone() {
            match k {
                "if" => {
                    self.next();
                    self.expect("(")?;
                    let c = self.expr()?;
                    self.expect(")")?;
                    self.nl();
                    let t = self.stmt()?;
                    let save = self.i;
                    self.terms();
                    if self.is_kw("else") {
                        self.next();
                        self.nl();
                        let e = self.stmt()?;
                        return Ok(Stmt::If(c, Box::new(t), Some(Box::new(e))));
                    }
                    self.i = save;
                    return Ok(Stmt::If(c, Box::new(t), None));
                }
                "while" => {
                    self.next();
                    self.expect("(")?;
                    let c = self.expr()?;
                    self.expect(")")?;
                    if self.eat_op(";") {
                        return Ok(Stmt::While(c, Box::new(Stmt::Block(Vec::new()))));
                    }
                    self.nl();
                    return Ok(Stmt::While(c, Box::new(self.stmt()?)));
                }
                "do" => {
                    self.next();
                    self.nl();
                    let b = self.stmt()?;
                    self.terms();
                    if !self.is_kw("while") {
                        return Err(String::from("expected 'while' after 'do'"));
                    }
                    self.next();
                    self.expect("(")?;
                    let c = self.expr()?;
                    self.expect(")")?;
                    self.simple_end()?;
                    return Ok(Stmt::Do(Box::new(b), c));
                }
                "for" => {
                    self.next();
                    self.expect("(")?;
                    // for (k in a)
                    if let (Tok::Name(k), Tok::Kw("in"), Tok::Name(a), Tok::Op(")")) = (
                        self.t[self.i].clone(),
                        self.t[self.i + 1].clone(),
                        self.t.get(self.i + 2).cloned().unwrap_or(Tok::Eof),
                        self.t.get(self.i + 3).cloned().unwrap_or(Tok::Eof),
                    ) {
                        self.i += 4;
                        self.nl();
                        return Ok(Stmt::ForIn(k, a, Box::new(self.stmt()?)));
                    }
                    let init = if self.is_op(";") {
                        None
                    } else {
                        Some(Box::new(self.simple_stmt()?))
                    };
                    self.expect(";")?;
                    self.nl();
                    let cond = if self.is_op(";") {
                        None
                    } else {
                        Some(self.expr()?)
                    };
                    self.expect(";")?;
                    self.nl();
                    let step = if self.is_op(")") {
                        None
                    } else {
                        Some(Box::new(self.simple_stmt()?))
                    };
                    self.expect(")")?;
                    if self.eat_op(";") {
                        return Ok(Stmt::For(
                            init,
                            cond,
                            step,
                            Box::new(Stmt::Block(Vec::new())),
                        ));
                    }
                    self.nl();
                    return Ok(Stmt::For(init, cond, step, Box::new(self.stmt()?)));
                }
                "next" | "nextfile" | "break" | "continue" => {
                    self.next();
                    self.simple_end()?;
                    return Ok(match k {
                        "next" => Stmt::Next,
                        "nextfile" => Stmt::NextFile,
                        "break" => Stmt::Break,
                        _ => Stmt::Continue,
                    });
                }
                "exit" | "return" => {
                    self.next();
                    let e = if matches!(
                        self.peek(),
                        Tok::Newline | Tok::Op(";") | Tok::Op("}") | Tok::Eof
                    ) {
                        None
                    } else {
                        Some(self.expr()?)
                    };
                    self.simple_end()?;
                    return Ok(if k == "exit" {
                        Stmt::Exit(e)
                    } else {
                        Stmt::Return(e)
                    });
                }
                _ => {}
            }
        }
        let s = self.simple_stmt()?;
        self.simple_end()?;
        Ok(s)
    }

    fn simple_stmt(&mut self) -> Result<Stmt, String> {
        if self.is_kw("print") || self.is_kw("printf") {
            let printf = self.is_kw("printf");
            self.next();
            let mut args = Vec::new();
            let saved = self.no_gt;
            self.no_gt = true;
            if !matches!(
                self.peek(),
                Tok::Newline
                    | Tok::Op(";")
                    | Tok::Op("}")
                    | Tok::Op(">")
                    | Tok::Op(">>")
                    | Tok::Op("|")
                    | Tok::Eof
            ) {
                // print (a, b) > f
                let paren_list = self.is_op("(") && self.paren_list_ahead();
                if paren_list {
                    self.next();
                    self.no_gt = false;
                    loop {
                        self.nl();
                        args.push(self.expr()?);
                        self.nl();
                        if !self.eat_op(",") {
                            break;
                        }
                    }
                    self.expect(")")?;
                    self.no_gt = true;
                } else {
                    loop {
                        args.push(self.expr()?);
                        if !self.eat_op(",") {
                            break;
                        }
                        self.nl();
                    }
                }
            }
            self.no_gt = saved;
            let redir = if self.eat_op(">") {
                Redirect::File(self.concat_expr()?, false)
            } else if self.eat_op(">>") {
                Redirect::File(self.concat_expr()?, true)
            } else if self.eat_op("|") {
                Redirect::Pipe(self.concat_expr()?)
            } else {
                Redirect::None
            };
            return Ok(if printf {
                Stmt::Printf(args, redir)
            } else {
                Stmt::Print(args, redir)
            });
        }
        if self.is_kw("delete") {
            self.next();
            let name = match self.next() {
                Tok::Name(n) => n,
                t => return Err(format!("bad delete target {t:?}")),
            };
            if self.eat_op("[") {
                let idx = self.expr_list("]")?;
                return Ok(Stmt::Delete(name, Some(idx)));
            }
            return Ok(Stmt::Delete(name, None));
        }
        let e = self.expr()?;
        if let Expr::Getline(..) = e {
            return Ok(Stmt::Getline(e));
        }
        Ok(Stmt::Expr(e))
    }

    /// Whether `( ... )` starting here is a parenthesized print list
    /// (contains a top-level comma) followed by a statement end/redirect.
    fn paren_list_ahead(&self) -> bool {
        let mut depth = 0;
        let mut comma = false;
        for (k, t) in self.t[self.i..].iter().enumerate() {
            match t {
                Tok::Op("(") | Tok::Op("[") => depth += 1,
                Tok::Op(")") | Tok::Op("]") => {
                    depth -= 1;
                    if depth == 0 {
                        let after = self.t.get(self.i + k + 1);
                        return comma
                            && matches!(
                                after,
                                Some(Tok::Newline)
                                    | Some(Tok::Op(";"))
                                    | Some(Tok::Op("}"))
                                    | Some(Tok::Op(">"))
                                    | Some(Tok::Op(">>"))
                                    | Some(Tok::Op("|"))
                                    | Some(Tok::Eof)
                            );
                    }
                }
                Tok::Op(",") if depth == 1 => comma = true,
                Tok::Eof => return false,
                _ => {}
            }
        }
        false
    }

    fn expr_list(&mut self, close: &str) -> Result<Vec<Expr>, String> {
        let mut v = Vec::new();
        loop {
            self.nl();
            v.push(self.expr()?);
            self.nl();
            if !self.eat_op(",") {
                break;
            }
        }
        self.expect(close)?;
        Ok(v)
    }

    fn expr(&mut self) -> Result<Expr, String> {
        self.ternary()
    }

    fn ternary(&mut self) -> Result<Expr, String> {
        let c = self.or()?;
        if self.eat_op("?") {
            self.nl();
            let a = self.ternary()?;
            self.nl();
            self.expect(":")?;
            self.nl();
            let b = self.ternary()?;
            return Ok(Expr::Cond(Box::new(c), Box::new(a), Box::new(b)));
        }
        // Assignment (right associative); the left side must be an lvalue.
        if let Tok::Op(op) = self.peek().clone() {
            if matches!(op, "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "^=" | "**=") {
                if let Expr::Lv(lv) = c {
                    self.next();
                    self.nl();
                    let r = self.ternary()?;
                    let op = if op == "**=" { "^=" } else { op };
                    return Ok(Expr::Assign(op, lv, Box::new(r)));
                }
            }
        }
        Ok(c)
    }

    fn or(&mut self) -> Result<Expr, String> {
        let mut l = self.and()?;
        while self.eat_op("||") {
            self.nl();
            l = Expr::Or(Box::new(l), Box::new(self.and()?));
        }
        Ok(l)
    }

    fn and(&mut self) -> Result<Expr, String> {
        let mut l = self.in_expr()?;
        while self.eat_op("&&") {
            self.nl();
            l = Expr::And(Box::new(l), Box::new(self.in_expr()?));
        }
        Ok(l)
    }

    fn in_expr(&mut self) -> Result<Expr, String> {
        let mut l = self.match_expr()?;
        while self.is_kw("in") && !self.no_in {
            self.next();
            let a = match self.next() {
                Tok::Name(n) => n,
                t => return Err(format!("expected array after 'in', got {t:?}")),
            };
            let keys = match l {
                Expr::Group(g) => vec![*g],
                other => vec![other],
            };
            l = Expr::In(keys, a);
        }
        Ok(l)
    }

    fn match_expr(&mut self) -> Result<Expr, String> {
        let mut l = self.cmp()?;
        loop {
            let neg = if self.eat_op("~") {
                false
            } else if self.eat_op("!~") {
                true
            } else {
                return Ok(l);
            };
            let r = self.cmp()?;
            l = Expr::Match(neg, Box::new(l), Box::new(r));
        }
    }

    fn cmp(&mut self) -> Result<Expr, String> {
        let l = self.concat_expr()?;
        let op = match self.peek() {
            Tok::Op(o @ ("<" | "<=" | "==" | "!=" | ">=")) => *o,
            Tok::Op(">") if !self.no_gt => ">",
            _ => return Ok(l),
        };
        self.next();
        let r = self.concat_expr()?;
        Ok(Expr::Bin(op, Box::new(l), Box::new(r)))
    }

    fn concat_expr(&mut self) -> Result<Expr, String> {
        let mut l = self.additive()?;
        loop {
            let starts = match self.peek() {
                Tok::Num(_)
                | Tok::Str(_)
                | Tok::Regex(_)
                | Tok::Name(_)
                | Tok::Func(_)
                | Tok::Builtin(_) => true,
                Tok::Op("$")
                | Tok::Op("!")
                | Tok::Op("(")
                | Tok::Op("-")
                | Tok::Op("+")
                | Tok::Op("++")
                | Tok::Op("--") => true,
                Tok::Kw("getline") => false,
                _ => false,
            };
            if !starts || (self.is_kw("in")) {
                return Ok(l);
            }
            // `a - b` is subtraction, handled in additive; a leading
            // '-' here would already have been consumed.
            if self.is_op("-") || self.is_op("+") {
                return Ok(l);
            }
            let r = self.additive()?;
            l = Expr::Concat(Box::new(l), Box::new(r));
        }
    }

    fn additive(&mut self) -> Result<Expr, String> {
        let mut l = self.mul()?;
        loop {
            let op = if self.is_op("+") {
                "+"
            } else if self.is_op("-") {
                "-"
            } else {
                return Ok(l);
            };
            self.next();
            l = Expr::Bin(op, Box::new(l), Box::new(self.mul()?));
        }
    }

    fn mul(&mut self) -> Result<Expr, String> {
        let mut l = self.unary()?;
        loop {
            let op = match self.peek() {
                Tok::Op(o @ ("*" | "/" | "%")) => *o,
                _ => return Ok(l),
            };
            self.next();
            l = Expr::Bin(op, Box::new(l), Box::new(self.unary()?));
        }
    }

    fn unary(&mut self) -> Result<Expr, String> {
        if self.eat_op("!") {
            return Ok(Expr::Not(Box::new(self.unary()?)));
        }
        if self.eat_op("-") {
            return Ok(Expr::Neg(Box::new(self.unary()?)));
        }
        if self.eat_op("+") {
            return Ok(Expr::Plus(Box::new(self.unary()?)));
        }
        self.power()
    }

    fn power(&mut self) -> Result<Expr, String> {
        let b = self.postfix()?;
        if self.eat_op("^") || self.eat_op("**") {
            // right associative, binds tighter than unary minus on the left
            let e = self.unary_power()?;
            return Ok(Expr::Bin("^", Box::new(b), Box::new(e)));
        }
        Ok(b)
    }

    fn unary_power(&mut self) -> Result<Expr, String> {
        if self.eat_op("-") {
            return Ok(Expr::Neg(Box::new(self.unary_power()?)));
        }
        if self.eat_op("+") {
            return self.unary_power();
        }
        self.power()
    }

    fn postfix(&mut self) -> Result<Expr, String> {
        if self.eat_op("++") || {
            let d = self.is_op("--");
            if d {
                self.next();
            }
            if d {
                let lv = self.lvalue()?;
                return Ok(Expr::IncDec(false, true, lv));
            }
            false
        } {
            let lv = self.lvalue()?;
            return Ok(Expr::IncDec(true, true, lv));
        }
        let e = self.primary()?;
        if let Expr::Lv(lv) = &e {
            if self.eat_op("++") {
                return Ok(Expr::IncDec(true, false, lv.clone()));
            }
            if self.eat_op("--") {
                return Ok(Expr::IncDec(false, false, lv.clone()));
            }
        }
        // cmd | getline [var]
        if self.is_op("|") && matches!(self.t.get(self.i + 1), Some(Tok::Kw("getline"))) {
            self.i += 2;
            let var = self.opt_lvalue()?;
            return Ok(Expr::Getline(var, Some(Box::new(e)), true));
        }
        Ok(e)
    }

    fn opt_lvalue(&mut self) -> Result<Option<Lv>, String> {
        if matches!(self.peek(), Tok::Name(_)) || self.is_op("$") {
            Ok(Some(self.lvalue()?))
        } else {
            Ok(None)
        }
    }

    fn lvalue(&mut self) -> Result<Lv, String> {
        match self.next() {
            Tok::Op("$") => Ok(Lv::Field(Box::new(self.field_index()?))),
            Tok::Name(n) => {
                if self.eat_op("[") {
                    Ok(Lv::Elem(n, self.expr_list("]")?))
                } else {
                    Ok(Lv::Var(n))
                }
            }
            t => Err(format!("expected a variable, got {t:?}")),
        }
    }

    fn field_index(&mut self) -> Result<Expr, String> {
        if self.eat_op("++") {
            return Ok(Expr::IncDec(true, true, self.lvalue()?));
        }
        if self.eat_op("--") {
            return Ok(Expr::IncDec(false, true, self.lvalue()?));
        }
        if self.eat_op("-") {
            return Ok(Expr::Neg(Box::new(self.primary()?)));
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<Expr, String> {
        match self.next() {
            Tok::Num(n) => Ok(Expr::Num(n)),
            Tok::Str(s) => Ok(Expr::Str(s)),
            Tok::Regex(r) => Ok(Expr::Regex(Rc::new(
                Regex::new(&r, true, false).map_err(|e| format!("regex /{r}/: {e}"))?,
            ))),
            Tok::Op("$") => Ok(Expr::Lv(Lv::Field(Box::new(self.field_index()?)))),
            Tok::Op("(") => {
                let saved = (self.no_gt, self.no_in);
                self.no_gt = false;
                self.no_in = false;
                self.nl();
                let e = self.expr()?;
                self.nl();
                // (a, b) in arr
                if self.is_op(",") {
                    let mut keys = vec![e];
                    while self.eat_op(",") {
                        self.nl();
                        keys.push(self.expr()?);
                    }
                    self.expect(")")?;
                    self.no_gt = saved.0;
                    self.no_in = saved.1;
                    if !self.is_kw("in") {
                        return Err(String::from("expected 'in' after (a, b)"));
                    }
                    self.next();
                    let a = match self.next() {
                        Tok::Name(n) => n,
                        t => return Err(format!("expected array, got {t:?}")),
                    };
                    return Ok(Expr::In(keys, a));
                }
                self.expect(")")?;
                self.no_gt = saved.0;
                self.no_in = saved.1;
                Ok(Expr::Group(Box::new(e)))
            }
            Tok::Name(n) => {
                if self.eat_op("[") {
                    Ok(Expr::Lv(Lv::Elem(n, self.expr_list("]")?)))
                } else {
                    Ok(Expr::Lv(Lv::Var(n)))
                }
            }
            Tok::Func(n) => {
                self.expect("(")?;
                let args = if self.eat_op(")") {
                    Vec::new()
                } else {
                    self.expr_list(")")?
                };
                Ok(Expr::Call(n, args))
            }
            Tok::Builtin(n) => {
                if self.eat_op("(") {
                    let args = if self.eat_op(")") {
                        Vec::new()
                    } else {
                        self.expr_list(")")?
                    };
                    Ok(Expr::Builtin(n, args))
                } else if n == "length" {
                    Ok(Expr::Builtin(n, Vec::new()))
                } else {
                    Err(format!("{n} needs arguments"))
                }
            }
            Tok::Kw("getline") => {
                let var = self.opt_lvalue()?;
                let file = if self.eat_op("<") {
                    Some(Box::new(self.primary()?))
                } else {
                    None
                };
                Ok(Expr::Getline(var, file, false))
            }
            t => Err(format!("syntax error at {t:?}")),
        }
    }
}

// ---------------------------------------------------------------------------
// Values

#[derive(Clone, Debug)]
enum Val {
    Num(f64),
    Str(String),
    /// Input data that looks numeric (compared as a number).
    StrNum(String, f64),
    Uninit,
}

fn looks_numeric(s: &str) -> Option<f64> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    let lower = t.to_ascii_lowercase();
    if lower.contains("inf") || lower.contains("nan") || lower.starts_with("0x") {
        return None;
    }
    t.parse::<f64>().ok()
}

/// Numeric prefix of a string (like strtod).
fn str_to_num(s: &str) -> f64 {
    let t = s.trim_start();
    let b = t.as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    let digits_start = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
    }
    if i == digits_start || (i == digits_start + 1 && b[digits_start] == b'.') {
        return 0.0;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let save = i;
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        if i < b.len() && b[i].is_ascii_digit() {
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
        } else {
            i = save;
        }
    }
    t[..i].parse().unwrap_or(0.0)
}

fn num_to_str(n: f64, fmt: &str) -> String {
    if n == fmath::trunc(n) && n.abs() < 1e16 {
        return format!("{}", n as i64);
    }
    // CONVFMT/OFMT: only %.Ng is supported in practice.
    let prec = fmt
        .strip_prefix("%.")
        .and_then(|r| r.trim_end_matches(['g', 'G', 'f', 'e']).parse().ok())
        .unwrap_or(6);
    if fmt.ends_with('f') {
        format!("{n:.prec$}")
    } else if fmt.ends_with('e') {
        fmath::fmt_e(n, prec, false)
    } else {
        fmath::fmt_g(n, prec, false)
    }
}

impl Val {
    fn num(&self) -> f64 {
        match self {
            Val::Num(n) | Val::StrNum(_, n) => *n,
            Val::Str(s) => str_to_num(s),
            Val::Uninit => 0.0,
        }
    }
    fn str_with(&self, convfmt: &str) -> String {
        match self {
            Val::Num(n) => num_to_str(*n, convfmt),
            Val::Str(s) | Val::StrNum(s, _) => s.clone(),
            Val::Uninit => String::new(),
        }
    }
    fn truthy(&self) -> bool {
        match self {
            Val::Num(n) => *n != 0.0,
            Val::Str(s) => !s.is_empty(),
            Val::StrNum(_, n) => *n != 0.0,
            Val::Uninit => false,
        }
    }
    fn from_input(s: String) -> Val {
        match looks_numeric(&s) {
            Some(n) => Val::StrNum(s, n),
            None => Val::Str(s),
        }
    }
}

// ---------------------------------------------------------------------------
// Interpreter

enum Flow {
    Normal,
    Next,
    NextFile,
    Exit,
    Return(Val),
    Break,
    Continue,
}

type Array = BTreeMap<String, Val>;

enum Local {
    Scalar(Val),
    Array(Rc<core::cell::RefCell<Array>>),
}

struct Awk {
    globals: BTreeMap<String, Val>,
    arrays: BTreeMap<String, Rc<core::cell::RefCell<Array>>>,
    funcs: BTreeMap<String, Rc<Func>>,
    frames: Vec<BTreeMap<String, Local>>,
    record: String,
    fields: Vec<String>,
    fields_valid: bool,
    nf: usize,
    out: Out,
    outputs: BTreeMap<String, (i32, bool)>, // name -> (fd, is_pipe child pid?)
    pipes: Vec<(String, i32, u32)>,
    readers: BTreeMap<String, Reader>,
    exit_code: i32,
    rand_state: u64,
    re_cache: BTreeMap<String, Rc<Regex>>,
    // main input
    files: Vec<String>,
    file_idx: usize,
    cur: Option<Reader>,
    /// `exit` was called inside a function or a pattern.
    pending_exit: bool,
    in_end: bool,
}

struct Reader {
    data: Vec<u8>,
    pos: usize,
    fd: i32,
    eof: bool,
    pid: u32,
}

impl Reader {
    fn from_fd(fd: i32, pid: u32) -> Reader {
        Reader {
            data: Vec::new(),
            pos: 0,
            fd,
            eof: false,
            pid,
        }
    }

    fn fill(&mut self) -> bool {
        if self.eof {
            return false;
        }
        let mut buf = [0u8; 4096];
        match sys::read(self.fd, &mut buf) {
            Ok(0) | Err(_) => {
                self.eof = true;
                false
            }
            Ok(n) => {
                if self.pos > 0 && self.pos == self.data.len() {
                    self.data.clear();
                    self.pos = 0;
                }
                self.data.extend_from_slice(&buf[..n]);
                true
            }
        }
    }

    /// Reads one record separated by `rs` ("" = paragraph mode).
    fn record(&mut self, rs: &str) -> Option<String> {
        if rs.is_empty() {
            // Paragraph mode: skip leading newlines, end at a blank line.
            loop {
                while self.pos < self.data.len() && self.data[self.pos] == b'\n' {
                    self.pos += 1;
                }
                if self.pos < self.data.len() || !self.fill() {
                    break;
                }
            }
            loop {
                if let Some(i) = self.data[self.pos..].windows(2).position(|w| w == b"\n\n") {
                    let r =
                        String::from_utf8_lossy(&self.data[self.pos..self.pos + i]).into_owned();
                    self.pos += i + 2;
                    return Some(r);
                }
                if !self.fill() {
                    if self.pos >= self.data.len() {
                        return None;
                    }
                    let mut r = String::from_utf8_lossy(&self.data[self.pos..]).into_owned();
                    self.pos = self.data.len();
                    while r.ends_with('\n') {
                        r.pop();
                    }
                    return Some(r);
                }
            }
        }
        let sep = rs.as_bytes()[0];
        loop {
            if let Some(i) = self.data[self.pos..].iter().position(|&b| b == sep) {
                let r = String::from_utf8_lossy(&self.data[self.pos..self.pos + i]).into_owned();
                self.pos += i + 1;
                return Some(r);
            }
            if !self.fill() {
                if self.pos >= self.data.len() {
                    return None;
                }
                let r = String::from_utf8_lossy(&self.data[self.pos..]).into_owned();
                self.pos = self.data.len();
                return Some(r);
            }
        }
    }
}

impl Awk {
    fn var(&self, n: &str) -> Val {
        if let Some(f) = self.frames.last() {
            if let Some(Local::Scalar(v)) = f.get(n) {
                return v.clone();
            }
        }
        match n {
            "NF" => Val::Num(self.nf_now() as f64),
            _ => self.globals.get(n).cloned().unwrap_or(Val::Uninit),
        }
    }

    fn nf_now(&self) -> usize {
        if self.fields_valid {
            self.nf
        } else {
            self.split_record_count()
        }
    }

    fn split_record_count(&self) -> usize {
        split_fields(&self.record, &self.sv("FS")).len()
    }

    fn sv(&self, n: &str) -> String {
        let cf = self.convfmt();
        self.globals
            .get(n)
            .map(|v| v.str_with(&cf))
            .unwrap_or_default()
    }

    fn convfmt(&self) -> String {
        match self.globals.get("CONVFMT") {
            Some(Val::Str(s)) => s.clone(),
            _ => String::from("%.6g"),
        }
    }

    fn set_var(&mut self, n: &str, v: Val) {
        if let Some(f) = self.frames.last_mut() {
            if let Some(Local::Scalar(slot)) = f.get_mut(n) {
                *slot = v;
                return;
            }
        }
        if n == "NF" {
            self.ensure_fields();
            let k = v.num().max(0.0) as usize;
            self.fields.resize(k, String::new());
            self.nf = k;
            self.rebuild();
            return;
        }
        self.globals.insert(String::from(n), v);
    }

    fn array(&mut self, n: &str) -> Rc<core::cell::RefCell<Array>> {
        if let Some(f) = self.frames.last_mut() {
            if let Some(slot) = f.get_mut(n) {
                match slot {
                    Local::Array(a) => return a.clone(),
                    Local::Scalar(Val::Uninit) => {
                        let a = Rc::new(core::cell::RefCell::new(BTreeMap::new()));
                        *slot = Local::Array(a.clone());
                        return a;
                    }
                    Local::Scalar(_) => {}
                }
            }
        }
        self.arrays
            .entry(String::from(n))
            .or_insert_with(|| Rc::new(core::cell::RefCell::new(BTreeMap::new())))
            .clone()
    }

    fn ensure_fields(&mut self) {
        if !self.fields_valid {
            self.fields = split_fields(&self.record, &self.sv("FS"));
            self.nf = self.fields.len();
            self.fields_valid = true;
        }
    }

    fn set_record(&mut self, r: String) {
        self.record = r;
        self.fields_valid = false;
    }

    fn rebuild(&mut self) {
        let ofs = self.sv("OFS");
        self.record = self.fields[..self.nf].join(&ofs);
    }

    fn field(&mut self, i: usize) -> Val {
        if i == 0 {
            return Val::from_input(self.record.clone());
        }
        self.ensure_fields();
        match self.fields.get(i - 1) {
            Some(f) if i <= self.nf => Val::from_input(f.clone()),
            _ => Val::Uninit,
        }
    }

    fn set_field(&mut self, i: usize, v: String) {
        if i == 0 {
            self.set_record(v);
            return;
        }
        self.ensure_fields();
        if i > self.nf {
            self.fields.resize(i, String::new());
            self.nf = i;
        }
        self.fields[i - 1] = v;
        self.rebuild();
    }

    fn key(&mut self, idx: &[Expr]) -> Result<String, String> {
        let mut parts = Vec::new();
        for e in idx {
            let v = self.eval(e)?;
            parts.push(self.to_str(&v));
        }
        let sep = self.sv("SUBSEP");
        Ok(parts.join(&sep))
    }

    fn to_str(&self, v: &Val) -> String {
        v.str_with(&self.convfmt())
    }

    fn out_str(&self, v: &Val) -> String {
        match v {
            Val::Num(n) => {
                let of = match self.globals.get("OFMT") {
                    Some(Val::Str(s)) => s.clone(),
                    _ => String::from("%.6g"),
                };
                num_to_str(*n, &of)
            }
            other => self.to_str(other),
        }
    }

    fn get_lv(&mut self, lv: &Lv) -> Result<Val, String> {
        match lv {
            Lv::Var(n) => Ok(self.var(n)),
            Lv::Field(e) => {
                let i = self.eval(e)?.num();
                if i < 0.0 {
                    return Err(format!("trying to access out of range field {}", i as i64));
                }
                Ok(self.field(i as usize))
            }
            Lv::Elem(n, idx) => {
                let k = self.key(idx)?;
                let a = self.array(n);
                let mut a = a.borrow_mut();
                Ok(a.entry(k).or_insert(Val::Uninit).clone())
            }
        }
    }

    fn set_lv(&mut self, lv: &Lv, v: Val) -> Result<(), String> {
        match lv {
            Lv::Var(n) => self.set_var(n, v),
            Lv::Field(e) => {
                let i = self.eval(e)?.num();
                if i < 0.0 {
                    return Err(String::from("negative field index"));
                }
                let s = self.to_str(&v);
                self.set_field(i as usize, s);
            }
            Lv::Elem(n, idx) => {
                let k = self.key(idx)?;
                self.array(n).borrow_mut().insert(k, v);
            }
        }
        Ok(())
    }

    fn regex(&mut self, v: &Val) -> Result<Rc<Regex>, String> {
        let s = self.to_str(v);
        if let Some(r) = self.re_cache.get(&s) {
            return Ok(r.clone());
        }
        let r = Rc::new(Regex::new(&s, true, false).map_err(|e| format!("regex {s}: {e}"))?);
        if self.re_cache.len() > 100 {
            self.re_cache.clear();
        }
        self.re_cache.insert(s, r.clone());
        Ok(r)
    }

    fn re_of(&mut self, e: &Expr) -> Result<Rc<Regex>, String> {
        match e {
            Expr::Regex(r) => Ok(r.clone()),
            other => {
                let v = self.eval(other)?;
                self.regex(&v)
            }
        }
    }

    fn compare(&self, op: &str, a: &Val, b: &Val) -> bool {
        let numeric = matches!(a, Val::Num(_) | Val::StrNum(..) | Val::Uninit)
            && matches!(b, Val::Num(_) | Val::StrNum(..) | Val::Uninit);
        let ord = if numeric {
            a.num()
                .partial_cmp(&b.num())
                .unwrap_or(core::cmp::Ordering::Equal)
        } else {
            self.to_str(a).cmp(&self.to_str(b))
        };
        use core::cmp::Ordering::*;
        match op {
            "<" => ord == Less,
            "<=" => ord != Greater,
            ">" => ord == Greater,
            ">=" => ord != Less,
            "==" => ord == Equal,
            _ => ord != Equal,
        }
    }

    fn arith(&self, op: &str, a: f64, b: f64) -> Result<f64, String> {
        Ok(match op {
            "+" => a + b,
            "-" => a - b,
            "*" => a * b,
            "/" => {
                if b == 0.0 {
                    return Err(String::from("division by zero"));
                }
                a / b
            }
            "%" => {
                if b == 0.0 {
                    return Err(String::from("division by zero in %"));
                }
                fmath::fmod(a, b)
            }
            _ => fmath::pow(a, b),
        })
    }

    fn eval(&mut self, e: &Expr) -> Result<Val, String> {
        Ok(match e {
            Expr::Num(n) => Val::Num(*n),
            Expr::Str(s) => Val::Str(s.clone()),
            Expr::Regex(r) => {
                let rec = self.record.clone();
                Val::Num(r.is_match(&rec) as i32 as f64)
            }
            Expr::Group(g) => self.eval(g)?,
            Expr::Lv(lv) => self.get_lv(lv)?,
            Expr::Assign(op, lv, r) => {
                let rv = self.eval(r)?;
                let v = if *op == "=" {
                    rv
                } else {
                    let cur = self.get_lv(lv)?.num();
                    Val::Num(self.arith(&op[..1], cur, rv.num())?)
                };
                self.set_lv(lv, v.clone())?;
                v
            }
            Expr::Cond(c, a, b) => {
                if self.eval(c)?.truthy() {
                    self.eval(a)?
                } else {
                    self.eval(b)?
                }
            }
            Expr::And(a, b) => {
                Val::Num((self.eval(a)?.truthy() && self.eval(b)?.truthy()) as i32 as f64)
            }
            Expr::Or(a, b) => {
                Val::Num((self.eval(a)?.truthy() || self.eval(b)?.truthy()) as i32 as f64)
            }
            Expr::In(keys, a) => {
                let k = self.key(keys)?;
                let arr = self.array(a);
                let has = arr.borrow().contains_key(&k);
                Val::Num(has as i32 as f64)
            }
            Expr::Match(neg, l, r) => {
                let lv = self.eval(l)?;
                let s = self.to_str(&lv);
                let re = self.re_of(r)?;
                Val::Num((re.is_match(&s) != *neg) as i32 as f64)
            }
            Expr::Bin(op, a, b) => {
                let av = self.eval(a)?;
                let bv = self.eval(b)?;
                match *op {
                    "<" | "<=" | ">" | ">=" | "==" | "!=" => {
                        Val::Num(self.compare(op, &av, &bv) as i32 as f64)
                    }
                    _ => Val::Num(self.arith(op, av.num(), bv.num())?),
                }
            }
            Expr::Concat(a, b) => {
                let av = self.eval(a)?;
                let bv = self.eval(b)?;
                let mut s = self.to_str(&av);
                s.push_str(&self.to_str(&bv));
                Val::Str(s)
            }
            Expr::Not(a) => Val::Num((!self.eval(a)?.truthy()) as i32 as f64),
            Expr::Neg(a) => Val::Num(-self.eval(a)?.num()),
            Expr::Plus(a) => Val::Num(self.eval(a)?.num()),
            Expr::IncDec(inc, prefix, lv) => {
                let old = self.get_lv(lv)?.num();
                let new = if *inc { old + 1.0 } else { old - 1.0 };
                self.set_lv(lv, Val::Num(new))?;
                Val::Num(if *prefix { new } else { old })
            }
            Expr::Call(name, args) => self.call(name, args)?,
            Expr::Builtin(name, args) => self.builtin(name, args)?,
            Expr::Getline(var, src, is_cmd) => {
                self.getline(var.as_ref(), src.as_deref(), *is_cmd)?
            }
        })
    }

    fn call(&mut self, name: &str, args: &[Expr]) -> Result<Val, String> {
        let f = self
            .funcs
            .get(name)
            .cloned()
            .ok_or_else(|| format!("calling undefined function {name}"))?;
        if args.len() > f.params.len() {
            return Err(format!("function {name} called with too many arguments"));
        }
        if self.frames.len() > 500 {
            return Err(String::from("function call nesting too deep"));
        }
        let mut frame = BTreeMap::new();
        for (i, p) in f.params.iter().enumerate() {
            let local = match args.get(i) {
                // Arrays are passed by reference.
                Some(Expr::Lv(Lv::Var(n))) if self.is_array_name(n) => Local::Array(self.array(n)),
                Some(e) => Local::Scalar(self.eval(e)?),
                None => Local::Scalar(Val::Uninit),
            };
            frame.insert(p.clone(), local);
        }
        // An untyped variable passed to a function that uses it as an array
        // becomes a global array.
        self.frames.push(frame);
        let r = self.exec(&f.body);
        self.frames.pop();
        match r? {
            Flow::Return(v) => Ok(v),
            Flow::Exit => {
                self.pending_exit = true;
                Ok(Val::Uninit)
            }
            _ => Ok(Val::Uninit),
        }
    }

    fn is_array_name(&self, n: &str) -> bool {
        if let Some(f) = self.frames.last() {
            if let Some(l) = f.get(n) {
                return matches!(l, Local::Array(_));
            }
        }
        self.arrays.contains_key(n) || !self.globals.contains_key(n)
    }

    fn arg_str(&mut self, args: &[Expr], i: usize) -> Result<String, String> {
        match args.get(i) {
            Some(e) => {
                let v = self.eval(e)?;
                Ok(self.to_str(&v))
            }
            None => Ok(String::new()),
        }
    }

    fn arg_num(&mut self, args: &[Expr], i: usize) -> Result<f64, String> {
        match args.get(i) {
            Some(e) => Ok(self.eval(e)?.num()),
            None => Ok(0.0),
        }
    }

    fn builtin(&mut self, name: &str, args: &[Expr]) -> Result<Val, String> {
        Ok(match name {
            "length" => {
                if args.is_empty() {
                    Val::Num(self.record.chars().count() as f64)
                } else if let Expr::Lv(Lv::Var(n)) = &args[0] {
                    if self.arrays.contains_key(n.as_str())
                        || self
                            .frames
                            .last()
                            .is_some_and(|f| matches!(f.get(n.as_str()), Some(Local::Array(_))))
                    {
                        let a = self.array(n);
                        let l = a.borrow().len();
                        Val::Num(l as f64)
                    } else {
                        Val::Num(self.arg_str(args, 0)?.chars().count() as f64)
                    }
                } else {
                    Val::Num(self.arg_str(args, 0)?.chars().count() as f64)
                }
            }
            "substr" => {
                let s: Vec<char> = self.arg_str(args, 0)?.chars().collect();
                let m = round(self.arg_num(args, 1)?);
                let n = if args.len() > 2 {
                    round(self.arg_num(args, 2)?)
                } else {
                    f64::INFINITY
                };
                let start = m.max(1.0);
                let end = (m + n).min(s.len() as f64 + 1.0);
                if end <= start {
                    Val::Str(String::new())
                } else {
                    Val::Str(s[start as usize - 1..end as usize - 1].iter().collect())
                }
            }
            "index" => {
                let s = self.arg_str(args, 0)?;
                let t = self.arg_str(args, 1)?;
                Val::Num(s.find(&t).map_or(0, |b| s[..b].chars().count() + 1) as f64)
            }
            "split" => {
                let s = self.arg_str(args, 0)?;
                let Some(Expr::Lv(Lv::Var(an))) = args.get(1) else {
                    return Err(String::from("split: second argument must be an array"));
                };
                let parts = if args.len() > 2 {
                    match &args[2] {
                        Expr::Regex(r) => split_re(&s, r),
                        e => {
                            let fs = {
                                let v = self.eval(e)?;
                                self.to_str(&v)
                            };
                            split_fields(&s, &fs)
                        }
                    }
                } else {
                    let fs = self.sv("FS");
                    split_fields(&s, &fs)
                };
                let a = self.array(an);
                let mut a = a.borrow_mut();
                a.clear();
                for (i, p) in parts.iter().enumerate() {
                    a.insert(format!("{}", i + 1), Val::from_input(p.clone()));
                }
                Val::Num(parts.len() as f64)
            }
            "sub" | "gsub" => {
                let re = self.re_of(args.first().ok_or("sub: missing regex")?)?;
                let rep = self.arg_str(args, 1)?;
                let target = match args.get(2) {
                    Some(Expr::Lv(lv)) => lv.clone(),
                    Some(Expr::Group(g)) if matches!(**g, Expr::Lv(_)) => match &**g {
                        Expr::Lv(lv) => lv.clone(),
                        _ => unreachable!(),
                    },
                    Some(_) => return Err(String::from("sub: third argument must be a variable")),
                    None => Lv::Field(Box::new(Expr::Num(0.0))),
                };
                let cur = self.get_lv(&target)?;
                let s = self.to_str(&cur);
                // awk replacement: & = match, \& = literal &.
                let mut r = String::new();
                let mut it = rep.chars().peekable();
                while let Some(c) = it.next() {
                    match c {
                        '\\' if it.peek() == Some(&'&') => {
                            it.next();
                            r.push_str("\\&");
                        }
                        '\\' if it.peek() == Some(&'\\') => {
                            it.next();
                            r.push_str("\\\\");
                        }
                        '\\' => r.push_str("\\\\"),
                        c => r.push(c),
                    }
                }
                let (n, out) = count_replace(&re, &s, &r, name == "gsub");
                if n > 0 {
                    self.set_lv(&target, Val::Str(out))?;
                }
                Val::Num(n as f64)
            }
            "match" => {
                let s: Vec<char> = self.arg_str(args, 0)?.chars().collect();
                let re = self.re_of(args.get(1).ok_or("match: missing regex")?)?;
                let (start, len) = match re.find_at(&s, 0) {
                    Some((a, b)) => (a as f64 + 1.0, (b - a) as f64),
                    None => (0.0, -1.0),
                };
                self.globals.insert(String::from("RSTART"), Val::Num(start));
                self.globals.insert(String::from("RLENGTH"), Val::Num(len));
                Val::Num(start)
            }
            "sprintf" => {
                if args.is_empty() {
                    return Err(String::from("sprintf: no format"));
                }
                Val::Str(self.format(args)?)
            }
            "tolower" => Val::Str(self.arg_str(args, 0)?.to_lowercase()),
            "toupper" => Val::Str(self.arg_str(args, 0)?.to_uppercase()),
            "int" => Val::Num(fmath::trunc(self.arg_num(args, 0)?)),
            "sqrt" => Val::Num(fmath::sqrt(self.arg_num(args, 0)?)),
            "exp" => Val::Num(fmath::exp(self.arg_num(args, 0)?)),
            "log" => Val::Num(fmath::ln(self.arg_num(args, 0)?)),
            "sin" => Val::Num(fmath::sin(self.arg_num(args, 0)?)),
            "cos" => Val::Num(fmath::cos(self.arg_num(args, 0)?)),
            "atan2" => {
                let y = self.arg_num(args, 0)?;
                let x = self.arg_num(args, 1)?;
                Val::Num(fmath::atan2(y, x))
            }
            "rand" => {
                let mut x = self.rand_state;
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                self.rand_state = x;
                Val::Num((x >> 11) as f64 / (1u64 << 53) as f64)
            }
            "srand" => {
                let prev = self.globals.get("\x01seed").map_or(0.0, |v| v.num());
                let seed = if args.is_empty() {
                    ulib::time::now() as f64
                } else {
                    self.arg_num(args, 0)?
                };
                self.rand_state = (seed as i64 as u64).wrapping_mul(6364136223846793005) | 1;
                self.globals
                    .insert(String::from("\x01seed"), Val::Num(seed));
                Val::Num(prev)
            }
            "system" => {
                let cmd = self.arg_str(args, 0)?;
                self.flush_all();
                let st = process::run("sh", &["sh", "-c", &cmd]).unwrap_or(127 << 8);
                Val::Num(process::status_code(st) as f64)
            }
            "close" => {
                let n = self.arg_str(args, 0)?;
                Val::Num(self.close(&n) as f64)
            }
            "fflush" => {
                self.flush_all();
                Val::Num(0.0)
            }
            _ => return Err(format!("unknown function {name}")),
        })
    }

    fn format(&mut self, args: &[Expr]) -> Result<String, String> {
        let fmt = self.arg_str(args, 0)?;
        let mut vals = Vec::new();
        for e in &args[1..] {
            let v = self.eval(e)?;
            vals.push(match v {
                Val::Num(n) => {
                    if n == fmath::trunc(n) && n.abs() < 1e16 {
                        format!("{}", n as i64)
                    } else {
                        format!("{n}")
                    }
                }
                other => self.to_str(&other),
            });
        }
        // awk's printf does not reuse the format and treats %c of a number
        // as a character code.
        let mut out = String::new();
        let mut i = 0;
        let chars: Vec<char> = fmt.chars().collect();
        let mut vi = 0;
        while i < chars.len() {
            if chars[i] != '%' {
                out.push(chars[i]);
                i += 1;
                continue;
            }
            let st = i;
            i += 1;
            while i < chars.len() && "-+ #0123456789.*".contains(chars[i]) {
                i += 1;
            }
            let Some(&conv) = chars.get(i) else {
                out.push('%');
                break;
            };
            i += 1;
            let spec: String = chars[st..i].iter().collect();
            if conv == '%' {
                out.push('%');
                continue;
            }
            let stars = spec.matches('*').count();
            let mut sub_args: Vec<String> = Vec::new();
            for _ in 0..stars {
                sub_args.push(vals.get(vi).cloned().unwrap_or_default());
                vi += 1;
            }
            let mut v = vals.get(vi).cloned().unwrap_or_default();
            vi += 1;
            let mut spec = spec;
            if conv == 'c' {
                if let Some(e) = args.get(vi) {
                    let _ = e;
                }
                if let Ok(n) = v.parse::<f64>() {
                    if !v.is_empty()
                        && v.chars()
                            .all(|c| c.is_ascii_digit() || c == '.' || c == '-')
                    {
                        v = String::from(char::from_u32(n as u32).unwrap_or('?'));
                    }
                }
                spec = spec.replace('c', "s");
                spec = spec.replace("%s", "%.1s");
                if !spec.contains('.') {
                    spec.insert_str(spec.len() - 1, ".1");
                }
            }
            sub_args.push(v);
            let (s, _) = apps::shutil::printf(&spec, &sub_args, &mut |_| {});
            out.push_str(&s);
        }
        Ok(out)
    }

    fn flush_all(&mut self) {
        self.out.flush();
    }

    fn close(&mut self, name: &str) -> i32 {
        if let Some((fd, _)) = self.outputs.remove(name) {
            let _ = sys::close(fd);
            if let Some(i) = self.pipes.iter().position(|(n, _, _)| n == name) {
                let (_, _, pid) = self.pipes.remove(i);
                return process::status_code(process::wait(pid).unwrap_or(0));
            }
            return 0;
        }
        if let Some(r) = self.readers.remove(name) {
            if r.fd > 2 {
                let _ = sys::close(r.fd);
            }
            if r.pid != 0 {
                return process::status_code(process::wait(r.pid).unwrap_or(0));
            }
            return 0;
        }
        -1
    }

    fn output_fd(&mut self, r: &Redirect) -> Result<Option<i32>, String> {
        let (name, kind) = match r {
            Redirect::None => return Ok(None),
            Redirect::File(e, append) => {
                let v = self.eval(e)?;
                (self.to_str(&v), if *append { 1 } else { 0 })
            }
            Redirect::Pipe(e) => {
                let v = self.eval(e)?;
                (self.to_str(&v), 2)
            }
        };
        if let Some((fd, _)) = self.outputs.get(&name) {
            return Ok(Some(*fd));
        }
        self.out.flush();
        let fd = if kind == 2 {
            let [rd, wr] = sys::pipe().map_err(|e| format!("pipe: {e}"))?;
            match sys::fork().map_err(|e| format!("fork: {e}"))? {
                0 => {
                    let _ = sys::close(wr);
                    let _ = sys::dup2(rd, 0);
                    let _ = sys::close(rd);
                    let e = process::exec("/bin/sh", &["sh", "-c", &name]);
                    eprintln!("awk: sh: {e}");
                    process::exit(127);
                }
                pid => {
                    let _ = sys::close(rd);
                    self.pipes.push((name.clone(), wr, pid));
                    wr
                }
            }
        } else if name == "/dev/stdout" || name == "-" {
            1
        } else if name == "/dev/stderr" {
            2
        } else {
            use abi::fcntl::*;
            let flags = O_WRONLY | O_CREAT | if kind == 1 { O_APPEND } else { O_TRUNC };
            sys::openat(AT_FDCWD, &fs::cstr(&name), flags, 0o644)
                .map_err(|e| format!("can't redirect to {name}: {e}"))?
        };
        self.outputs.insert(name, (fd, kind == 2));
        Ok(Some(fd))
    }

    fn emit(&mut self, r: &Redirect, text: &str) -> Result<(), String> {
        match self.output_fd(r)? {
            None | Some(1) if !matches!(r, Redirect::Pipe(_)) => {
                self.out.str(text);
                Ok(())
            }
            Some(fd) => {
                let _ = io::write_all(fd, text.as_bytes());
                Ok(())
            }
            None => Ok(()),
        }
    }

    fn getline(
        &mut self,
        var: Option<&Lv>,
        src: Option<&Expr>,
        is_cmd: bool,
    ) -> Result<Val, String> {
        let rs = self.sv("RS");
        let rec = match src {
            None => {
                // From the main input.
                match self.next_main_record(&rs) {
                    Some(r) => {
                        let nr = self.var("NR").num() + 1.0;
                        self.globals.insert(String::from("NR"), Val::Num(nr));
                        let fnr = self.var("FNR").num() + 1.0;
                        self.globals.insert(String::from("FNR"), Val::Num(fnr));
                        r
                    }
                    None => return Ok(Val::Num(0.0)),
                }
            }
            Some(e) => {
                let v = self.eval(e)?;
                let name = self.to_str(&v);
                if !self.readers.contains_key(&name) {
                    self.out.flush();
                    let reader = if is_cmd {
                        let [rd, wr] = sys::pipe().map_err(|e| format!("pipe: {e}"))?;
                        match sys::fork().map_err(|e| format!("fork: {e}"))? {
                            0 => {
                                let _ = sys::close(rd);
                                let _ = sys::dup2(wr, 1);
                                let _ = sys::close(wr);
                                let e = process::exec("/bin/sh", &["sh", "-c", &name]);
                                eprintln!("awk: sh: {e}");
                                process::exit(127);
                            }
                            pid => {
                                let _ = sys::close(wr);
                                Reader::from_fd(rd, pid)
                            }
                        }
                    } else if name == "-" || name == "/dev/stdin" {
                        Reader::from_fd(0, 0)
                    } else {
                        match fs::File::open(&name) {
                            Ok(f) => Reader::from_fd(f.into_raw(), 0),
                            Err(_) => return Ok(Val::Num(-1.0)),
                        }
                    };
                    self.readers.insert(name.clone(), reader);
                }
                match self.readers.get_mut(&name).unwrap().record(&rs) {
                    Some(r) => {
                        if var.is_none() {
                            let nr = self.var("NR").num() + 1.0;
                            self.globals.insert(String::from("NR"), Val::Num(nr));
                        }
                        r
                    }
                    None => return Ok(Val::Num(0.0)),
                }
            }
        };
        match var {
            Some(lv) => self.set_lv(lv, Val::from_input(rec))?,
            None => self.set_record(rec),
        }
        Ok(Val::Num(1.0))
    }

    /// Next record from the input files (handles `var=value` operands).
    fn next_main_record(&mut self, rs: &str) -> Option<String> {
        loop {
            if self.cur.is_none() {
                if self.file_idx >= self.files.len() {
                    return None;
                }
                let f = self.files[self.file_idx].clone();
                self.file_idx += 1;
                if let Some((k, v)) = f.split_once('=') {
                    if !k.is_empty()
                        && k.chars().all(|c| c.is_alphanumeric() || c == '_')
                        && !k.starts_with(|c: char| c.is_ascii_digit())
                    {
                        let (v, _) = apps::shutil::unescape(v, false);
                        self.globals.insert(String::from(k), Val::from_input(v));
                        continue;
                    }
                }
                let fd = if f == "-" {
                    0
                } else {
                    match fs::File::open(&f) {
                        Ok(h) => h.into_raw(),
                        Err(e) => {
                            eprintln!("awk: can't open file {f}: {e}");
                            self.exit_code = 2;
                            continue;
                        }
                    }
                };
                self.globals.insert(String::from("FILENAME"), Val::Str(f));
                self.globals.insert(String::from("FNR"), Val::Num(0.0));
                self.cur = Some(Reader::from_fd(fd, 0));
            }
            if let Some(r) = self.cur.as_mut().unwrap().record(rs) {
                return Some(r);
            }
            let r = self.cur.take().unwrap();
            if r.fd > 2 {
                let _ = sys::close(r.fd);
            }
        }
    }

    fn exec(&mut self, s: &Stmt) -> Result<Flow, String> {
        match s {
            Stmt::Expr(e) | Stmt::Getline(e) => {
                self.eval(e)?;
                if self.pending_exit {
                    return Ok(Flow::Exit);
                }
            }
            Stmt::Print(args, r) => {
                let ofs = self.sv("OFS");
                let ors = self.sv("ORS");
                let mut line = if args.is_empty() {
                    self.record.clone()
                } else {
                    let mut parts = Vec::new();
                    for a in args {
                        let v = self.eval(a)?;
                        parts.push(self.out_str(&v));
                    }
                    parts.join(&ofs)
                };
                line.push_str(&ors);
                self.emit(r, &line)?;
            }
            Stmt::Printf(args, r) => {
                if args.is_empty() {
                    return Err(String::from("printf: no format"));
                }
                let s = self.format(args)?;
                self.emit(r, &s)?;
            }
            Stmt::If(c, t, e) => {
                if self.eval(c)?.truthy() {
                    return self.exec(t);
                } else if let Some(e) = e {
                    return self.exec(e);
                }
            }
            Stmt::While(c, b) => {
                while self.eval(c)?.truthy() {
                    match self.exec(b)? {
                        Flow::Break => break,
                        Flow::Normal | Flow::Continue => {}
                        f => return Ok(f),
                    }
                }
            }
            Stmt::Do(b, c) => loop {
                match self.exec(b)? {
                    Flow::Break => break,
                    Flow::Normal | Flow::Continue => {}
                    f => return Ok(f),
                }
                if !self.eval(c)?.truthy() {
                    break;
                }
            },
            Stmt::For(init, cond, step, body) => {
                if let Some(i) = init {
                    self.exec(i)?;
                }
                loop {
                    if let Some(c) = cond {
                        if !self.eval(c)?.truthy() {
                            break;
                        }
                    }
                    match self.exec(body)? {
                        Flow::Break => break,
                        Flow::Normal | Flow::Continue => {}
                        f => return Ok(f),
                    }
                    if let Some(s) = step {
                        self.exec(s)?;
                    }
                }
            }
            Stmt::ForIn(k, a, body) => {
                let keys: Vec<String> = self.array(a).borrow().keys().cloned().collect();
                let keys = sort_keys(keys);
                for key in keys {
                    if !self.array(a).borrow().contains_key(&key) {
                        continue;
                    }
                    self.set_var(k, Val::from_input(key));
                    match self.exec(body)? {
                        Flow::Break => break,
                        Flow::Normal | Flow::Continue => {}
                        f => return Ok(f),
                    }
                }
            }
            Stmt::Block(v) => {
                for st in v {
                    match self.exec(st)? {
                        Flow::Normal => {}
                        f => return Ok(f),
                    }
                }
            }
            Stmt::Next => return Ok(Flow::Next),
            Stmt::NextFile => return Ok(Flow::NextFile),
            Stmt::Break => return Ok(Flow::Break),
            Stmt::Continue => return Ok(Flow::Continue),
            Stmt::Exit(e) => {
                if let Some(e) = e {
                    self.exit_code = self.eval(e)?.num() as i32;
                }
                return Ok(Flow::Exit);
            }
            Stmt::Return(e) => {
                let v = match e {
                    Some(e) => self.eval(e)?,
                    None => Val::Uninit,
                };
                return Ok(Flow::Return(v));
            }
            Stmt::Delete(a, idx) => match idx {
                Some(idx) => {
                    let k = self.key(idx)?;
                    self.array(a).borrow_mut().remove(&k);
                }
                None => self.array(a).borrow_mut().clear(),
            },
        }
        Ok(Flow::Normal)
    }
}

/// Numeric keys in numeric order, then the rest in string order.
fn sort_keys(mut keys: Vec<String>) -> Vec<String> {
    keys.sort_by(|a, b| match (a.parse::<i64>(), b.parse::<i64>()) {
        (Ok(x), Ok(y)) => x.cmp(&y),
        (Ok(_), Err(_)) => core::cmp::Ordering::Less,
        (Err(_), Ok(_)) => core::cmp::Ordering::Greater,
        _ => a.cmp(b),
    });
    keys
}

fn round(x: f64) -> f64 {
    fmath::floor(x + 0.5)
}

fn split_fields(s: &str, fs: &str) -> Vec<String> {
    if fs == " " {
        return s
            .split([' ', '\t', '\n'])
            .filter(|w| !w.is_empty())
            .map(String::from)
            .collect();
    }
    if s.is_empty() {
        return Vec::new();
    }
    if fs.chars().count() == 1 && fs != "\\" {
        let c = fs.chars().next().unwrap();
        if c == '\t' || !".[]()*+?{}|^$\\".contains(c) {
            return s.split(c).map(String::from).collect();
        }
    }
    match Regex::new(fs, true, false) {
        Ok(r) => split_re(s, &r),
        Err(_) => s.split(fs).map(String::from).collect(),
    }
}

fn split_re(s: &str, r: &Regex) -> Vec<String> {
    if s.is_empty() {
        return Vec::new();
    }
    let chars: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut start = 0;
    let mut pos = 0;
    while pos <= chars.len() {
        match r.find_at(&chars, pos) {
            Some((a, b)) if b > a => {
                out.push(chars[start..a].iter().collect());
                start = b;
                pos = b;
            }
            Some((a, _)) => pos = a + 1,
            None => break,
        }
    }
    out.push(chars[start..].iter().collect());
    out
}

fn count_replace(re: &Regex, s: &str, rep: &str, global: bool) -> (usize, String) {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut pos = 0;
    let mut n = 0;
    while pos <= chars.len() {
        let Some((a, b)) = re.find_at(&chars, pos) else {
            break;
        };
        n += 1;
        out.extend(&chars[pos..a]);
        let mut it = rep.chars();
        while let Some(c) = it.next() {
            match c {
                '&' => out.extend(&chars[a..b]),
                '\\' => {
                    if let Some(n) = it.next() {
                        out.push(n);
                    }
                }
                c => out.push(c),
            }
        }
        if b == a {
            if a < chars.len() {
                out.push(chars[a]);
            }
            pos = a + 1;
        } else {
            pos = b;
        }
        if !global {
            break;
        }
    }
    if pos < chars.len() {
        out.extend(&chars[pos..]);
    }
    (n, out)
}

impl Awk {
    #[allow(clippy::new_ret_no_self)]
    fn run(&mut self, items: &mut [(Pattern, Option<Stmt>)]) -> Result<(), String> {
        // BEGIN
        for (p, a) in items.iter() {
            if matches!(p, Pattern::Begin) {
                if let Flow::Exit = self.exec(a.as_ref().unwrap())? {
                    return self.run_end(items, true);
                }
            }
        }
        let has_main = items
            .iter()
            .any(|(p, _)| !matches!(p, Pattern::Begin | Pattern::End));
        let has_end = items.iter().any(|(p, _)| matches!(p, Pattern::End));
        if !has_main && !has_end {
            return Ok(());
        }
        let rs = self.sv("RS");
        'records: while let Some(rec) = {
            let rs = if self.globals.contains_key("RS") {
                self.sv("RS")
            } else {
                rs.clone()
            };
            self.next_main_record(&rs)
        } {
            let nr = self.var("NR").num() + 1.0;
            self.globals.insert(String::from("NR"), Val::Num(nr));
            let fnr = self.var("FNR").num() + 1.0;
            self.globals.insert(String::from("FNR"), Val::Num(fnr));
            self.set_record(rec);
            for idx in 0..items.len() {
                let matched = match &items[idx].0 {
                    Pattern::Begin | Pattern::End => continue,
                    Pattern::All => true,
                    Pattern::Expr(e) => {
                        let e = e.clone();
                        self.eval(&e)?.truthy()
                    }
                    Pattern::Range(a, b, active) => {
                        let (a, b, active) = (a.clone(), b.clone(), *active);
                        if active {
                            if self.eval(&b)?.truthy() {
                                items[idx].0 = Pattern::Range(a, b, false);
                            }
                            true
                        } else if self.eval(&a)?.truthy() {
                            let end = self.eval(&b)?.truthy();
                            items[idx].0 = Pattern::Range(a, b, !end);
                            true
                        } else {
                            false
                        }
                    }
                };
                if self.pending_exit {
                    return self.run_end(items, true);
                }
                if !matched {
                    continue;
                }
                let flow = match &items[idx].1 {
                    Some(st) => {
                        let st = st.clone();
                        self.exec(&st)?
                    }
                    None => {
                        let mut r = self.record.clone();
                        r.push_str(&self.sv("ORS"));
                        self.out.str(&r);
                        Flow::Normal
                    }
                };
                match flow {
                    Flow::Next => continue 'records,
                    Flow::NextFile => {
                        if let Some(r) = self.cur.take() {
                            if r.fd > 2 {
                                let _ = sys::close(r.fd);
                            }
                        }
                        continue 'records;
                    }
                    Flow::Exit => return self.run_end(items, true),
                    _ => {}
                }
            }
        }
        self.run_end(items, false)
    }

    fn run_end(&mut self, items: &[(Pattern, Option<Stmt>)], exiting: bool) -> Result<(), String> {
        if exiting && self.in_end {
            return Ok(());
        }
        self.in_end = true;
        self.pending_exit = false;
        for (p, a) in items {
            if matches!(p, Pattern::End) {
                if let Flow::Exit = self.exec(a.as_ref().unwrap())? {
                    break;
                }
            }
        }
        Ok(())
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut i = 1;
    let mut fs_opt: Option<String> = None;
    let mut assigns: Vec<(String, String)> = Vec::new();
    let mut progfiles: Vec<String> = Vec::new();
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            i += 1;
            break;
        }
        if a == "-F" {
            fs_opt = args.get(i + 1).cloned();
            i += 2;
        } else if let Some(f) = a.strip_prefix("-F") {
            fs_opt = Some(String::from(f));
            i += 1;
        } else if a == "-v" {
            if let Some((k, v)) = args.get(i + 1).and_then(|s| s.split_once('=')) {
                assigns.push((String::from(k), String::from(v)));
            }
            i += 2;
        } else if let Some(kv) = a.strip_prefix("-v") {
            if let Some((k, v)) = kv.split_once('=') {
                assigns.push((String::from(k), String::from(v)));
            }
            i += 1;
        } else if a == "-f" {
            progfiles.push(args.get(i + 1).cloned().unwrap_or_default());
            i += 2;
        } else if a.starts_with('-') && a.len() > 1 {
            eprintln!("awk: unknown option {a}");
            return 2;
        } else {
            break;
        }
    }
    let src = if progfiles.is_empty() {
        let Some(p) = args.get(i) else {
            eprintln!("usage: awk [-F fs] [-v var=value] 'program' [file ...]");
            return 2;
        };
        i += 1;
        p.clone()
    } else {
        let mut s = String::new();
        for f in &progfiles {
            match fs::read_to_string(f) {
                Ok(t) => {
                    s.push_str(&t);
                    s.push('\n');
                }
                Err(e) => {
                    eprintln!("awk: {f}: {e}");
                    return 2;
                }
            }
        }
        s
    };
    let toks = match lex(&src) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("awk: {e}");
            return 2;
        }
    };
    let mut p = P {
        t: toks,
        i: 0,
        no_gt: false,
        no_in: false,
    };
    let (mut items, funcs) = match p.program() {
        Ok(v) => v,
        Err(e) => {
            eprintln!("awk: {e}");
            return 2;
        }
    };
    let mut files: Vec<String> = args[i..].to_vec();
    let mut globals = BTreeMap::new();
    let s = |v: &str| Val::Str(String::from(v));
    globals.insert(
        String::from("FS"),
        s(fs_opt
            .as_deref()
            .map(|f| if f == "t" { "\t" } else { f })
            .unwrap_or(" ")),
    );
    globals.insert(String::from("OFS"), s(" "));
    globals.insert(String::from("ORS"), s("\n"));
    globals.insert(String::from("RS"), s("\n"));
    globals.insert(String::from("SUBSEP"), s("\x1c"));
    globals.insert(String::from("CONVFMT"), s("%.6g"));
    globals.insert(String::from("OFMT"), s("%.6g"));
    globals.insert(String::from("NR"), Val::Num(0.0));
    globals.insert(String::from("FNR"), Val::Num(0.0));
    globals.insert(String::from("RSTART"), Val::Num(0.0));
    globals.insert(String::from("RLENGTH"), Val::Num(-1.0));
    globals.insert(String::from("FILENAME"), s(""));
    for (k, v) in &assigns {
        let (v, _) = apps::shutil::unescape(v, false);
        globals.insert(k.clone(), Val::from_input(v));
    }
    let mut arrays = BTreeMap::new();
    let env_arr: Array = env::vars()
        .iter()
        .map(|(k, v)| (k.clone(), Val::from_input(v.clone())))
        .collect();
    arrays.insert(
        String::from("ENVIRON"),
        Rc::new(core::cell::RefCell::new(env_arr)),
    );
    let mut argv_arr: Array = BTreeMap::new();
    argv_arr.insert(String::from("0"), s("awk"));
    for (k, f) in files.iter().enumerate() {
        argv_arr.insert(format!("{}", k + 1), Val::from_input(f.clone()));
    }
    globals.insert(String::from("ARGC"), Val::Num(files.len() as f64 + 1.0));
    arrays.insert(
        String::from("ARGV"),
        Rc::new(core::cell::RefCell::new(argv_arr)),
    );
    if files.is_empty() {
        files.push(String::from("-"));
    }
    let mut awk = Awk {
        globals,
        arrays,
        funcs,
        frames: Vec::new(),
        record: String::new(),
        fields: Vec::new(),
        fields_valid: true,
        nf: 0,
        out: Out::new(),
        outputs: BTreeMap::new(),
        pipes: Vec::new(),
        readers: BTreeMap::new(),
        exit_code: 0,
        rand_state: 0x2545_f491_4f6c_dd1d,
        re_cache: BTreeMap::new(),
        files,
        file_idx: 0,
        cur: None,
        pending_exit: false,
        in_end: false,
    };
    let r = awk.run(&mut items);
    awk.out.flush();
    let names: Vec<String> = awk.outputs.keys().cloned().collect();
    for n in names {
        awk.close(&n);
    }
    if let Err(e) = r {
        eprintln!("awk: {e}");
        return 2;
    }
    awk.exit_code
}
