//! bc: arbitrary-precision calculator. Numbers have unlimited digits;
//! `scale` sets the fractional digits of division, sqrt and powers.
//! Supports variables, arrays, + - * / % ^, comparisons, && || !,
//! = += -= *= /= %= ^= ++ --, if/else, while, for, break, continue,
//! define/return/auto functions, print, quit, ibase/obase (2..16),
//! sqrt(), length(), scale(). -l loads the math library (s c a l e, with
//! about 15 significant digits) and sets scale=20.
#![no_std]
#![no_main]

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use core::cmp::Ordering;
use ulib::prelude::*;

extern crate alloc;

// ---------------------------------------------------------------------------
// Decimal numbers: value = (-1)^neg * digits * 10^-scale, digits little-endian.

#[derive(Clone, Debug)]
struct Num {
    neg: bool,
    d: Vec<u8>,
    scale: usize,
}

impl Num {
    fn zero() -> Num {
        Num {
            neg: false,
            d: Vec::new(),
            scale: 0,
        }
    }

    fn from_i64(v: i64) -> Num {
        let mut n = Num {
            neg: v < 0,
            d: Vec::new(),
            scale: 0,
        };
        let mut u = v.unsigned_abs();
        while u > 0 {
            n.d.push((u % 10) as u8);
            u /= 10;
        }
        n
    }

    fn parse(s: &str, base: u32) -> Num {
        if base != 10 {
            let mut acc = Num::zero();
            let b = Num::from_i64(base as i64);
            let (int, frac) = s.split_once('.').unwrap_or((s, ""));
            for c in int.chars() {
                let v = c.to_digit(16).unwrap_or(0).min(base - 1);
                acc = acc.mul(&b).add(&Num::from_i64(v as i64));
            }
            let _ = frac;
            return acc;
        }
        let (int, frac) = s.split_once('.').unwrap_or((s, ""));
        let mut d: Vec<u8> = frac
            .bytes()
            .rev()
            .chain(int.bytes().rev())
            .map(|c| c.wrapping_sub(b'0').min(9))
            .collect();
        while d.last() == Some(&0) && d.len() > frac.len() {
            d.pop();
        }
        let mut n = Num {
            neg: false,
            d,
            scale: frac.len(),
        };
        n.trim();
        n
    }

    fn trim(&mut self) {
        while self.d.len() > self.scale && self.d.last() == Some(&0) {
            self.d.pop();
        }
        if self.is_zero() {
            self.neg = false;
        }
    }

    fn is_zero(&self) -> bool {
        self.d.iter().all(|&x| x == 0)
    }

    fn with_scale(&self, s: usize) -> Num {
        let mut n = self.clone();
        if s > n.scale {
            let mut d = vec![0u8; s - n.scale];
            d.extend(&n.d);
            n.d = d;
        } else if s < n.scale {
            n.d.drain(..(n.scale - s).min(n.d.len()));
        }
        n.scale = s;
        n.trim();
        n
    }

    fn cmp_abs(a: &Num, b: &Num) -> Ordering {
        let s = a.scale.max(b.scale);
        let (x, y) = (a.with_scale(s), b.with_scale(s));
        let len = x.d.len().max(y.d.len());
        for i in (0..len).rev() {
            let (p, q) = (
                x.d.get(i).copied().unwrap_or(0),
                y.d.get(i).copied().unwrap_or(0),
            );
            if p != q {
                return p.cmp(&q);
            }
        }
        Ordering::Equal
    }

    fn cmp(&self, o: &Num) -> Ordering {
        match (self.neg && !self.is_zero(), o.neg && !o.is_zero()) {
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (false, false) => Num::cmp_abs(self, o),
            (true, true) => Num::cmp_abs(o, self),
        }
    }

    fn add_abs(a: &Num, b: &Num) -> Num {
        let s = a.scale.max(b.scale);
        let (x, y) = (a.with_scale(s), b.with_scale(s));
        let mut d = Vec::new();
        let mut carry = 0;
        for i in 0..x.d.len().max(y.d.len()) {
            let v = x.d.get(i).copied().unwrap_or(0) + y.d.get(i).copied().unwrap_or(0) + carry;
            d.push(v % 10);
            carry = v / 10;
        }
        if carry > 0 {
            d.push(carry);
        }
        let mut n = Num {
            neg: false,
            d,
            scale: s,
        };
        n.trim();
        n
    }

    /// |a| - |b| assuming |a| >= |b|.
    fn sub_abs(a: &Num, b: &Num) -> Num {
        let s = a.scale.max(b.scale);
        let (x, y) = (a.with_scale(s), b.with_scale(s));
        let mut d = Vec::new();
        let mut borrow = 0i8;
        for i in 0..x.d.len() {
            let mut v = x.d[i] as i8 - y.d.get(i).copied().unwrap_or(0) as i8 - borrow;
            borrow = 0;
            if v < 0 {
                v += 10;
                borrow = 1;
            }
            d.push(v as u8);
        }
        let mut n = Num {
            neg: false,
            d,
            scale: s,
        };
        n.trim();
        n
    }

    fn add(&self, o: &Num) -> Num {
        if self.neg == o.neg {
            let mut r = Num::add_abs(self, o);
            r.neg = self.neg;
            r.trim();
            return r;
        }
        match Num::cmp_abs(self, o) {
            Ordering::Less => {
                let mut r = Num::sub_abs(o, self);
                r.neg = o.neg;
                r.trim();
                r
            }
            _ => {
                let mut r = Num::sub_abs(self, o);
                r.neg = self.neg;
                r.trim();
                r
            }
        }
    }

    fn neg(&self) -> Num {
        let mut n = self.clone();
        n.neg = !n.neg;
        n.trim();
        n
    }

    fn sub(&self, o: &Num) -> Num {
        self.add(&o.neg())
    }

    fn mul_raw(&self, o: &Num) -> Num {
        let mut d = vec![0u32; self.d.len() + o.d.len() + 1];
        for (i, &a) in self.d.iter().enumerate() {
            if a == 0 {
                continue;
            }
            for (j, &b) in o.d.iter().enumerate() {
                d[i + j] += a as u32 * b as u32;
            }
        }
        let mut carry = 0;
        for x in d.iter_mut() {
            let v = *x + carry;
            *x = v % 10;
            carry = v / 10;
        }
        let mut n = Num {
            neg: self.neg != o.neg,
            d: d.into_iter().map(|x| x as u8).collect(),
            scale: self.scale + o.scale,
        };
        n.trim();
        n
    }

    /// bc multiplication: result scale = min(a.scale + b.scale, max(scale, a.scale, b.scale)).
    fn mul_scaled(&self, o: &Num, scale: usize) -> Num {
        let r = self.mul_raw(o);
        let s = (self.scale + o.scale).min(scale.max(self.scale).max(o.scale));
        r.with_scale(s)
    }

    fn mul(&self, o: &Num) -> Num {
        self.mul_raw(o)
    }

    /// Integer of the digits (as a big number with scale 0).
    fn shift_int(&self, extra: usize) -> Vec<u8> {
        // value * 10^extra, as integer digits (dropping the fraction).
        let mut d = vec![0u8; extra];
        d.extend(&self.d);
        let drop = self.scale.min(d.len());
        d.drain(..drop);
        d
    }

    fn div(&self, o: &Num, scale: usize) -> Option<Num> {
        if o.is_zero() {
            return None;
        }
        // q = floor(a * 10^(scale + o.scale) / (b * 10^o.scale))
        let a = self.shift_int(scale + o.scale);
        let b = o.shift_int(o.scale);
        let q = long_div(&a, &b).0;
        let mut n = Num {
            neg: self.neg != o.neg,
            d: q,
            scale,
        };
        n.trim();
        Some(n)
    }

    fn rem(&self, o: &Num, scale: usize) -> Option<Num> {
        let q = self.div(o, scale)?;
        let s = (scale + o.scale).max(self.scale);
        Some(self.sub(&q.mul(o)).with_scale(s))
    }

    fn to_i64(&self) -> i64 {
        let i = self.with_scale(0);
        let mut v: i64 = 0;
        for &x in i.d.iter().rev() {
            v = v.saturating_mul(10).saturating_add(x as i64);
        }
        if self.neg {
            -v
        } else {
            v
        }
    }

    fn pow(&self, e: &Num, scale: usize) -> Num {
        let k = e.to_i64();
        let mut result = Num::from_i64(1);
        let mut base = self.clone();
        let mut n = k.unsigned_abs();
        let s = if k >= 0 {
            (self.scale * n as usize).min(scale.max(self.scale))
        } else {
            scale
        };
        while n > 0 {
            if n & 1 == 1 {
                result = result.mul(&base).with_scale(s + 5);
            }
            base = base.mul(&base).with_scale(s + 5);
            n >>= 1;
        }
        if k < 0 {
            return Num::from_i64(1).div(&result, scale).unwrap_or(Num::zero());
        }
        result.with_scale(s)
    }

    fn sqrt(&self, scale: usize) -> Option<Num> {
        if self.neg && !self.is_zero() {
            return None;
        }
        if self.is_zero() {
            return Some(Num::zero());
        }
        let s = scale.max(self.scale);
        let mut x = Num::from_i64(1);
        // Start near the magnitude.
        let int_digits = self.d.len().saturating_sub(self.scale);
        for _ in 0..int_digits / 2 {
            x = x.mul(&Num::from_i64(10));
        }
        let two = Num::from_i64(2);
        for _ in 0..200 {
            let next = x.add(&self.div(&x, s + 2)?).div(&two, s + 2)?;
            if Num::cmp_abs(&next, &x) == Ordering::Equal {
                break;
            }
            x = next;
        }
        Some(x.with_scale(s))
    }

    fn to_f64(&self) -> f64 {
        let s = self.fmt(10);
        s.parse().unwrap_or(0.0)
    }

    fn from_f64(v: f64, scale: usize) -> Num {
        Num::parse(&format!("{:.*}", scale.min(30), v.abs()), 10).with_neg(v < 0.0)
    }

    fn with_neg(mut self, n: bool) -> Num {
        self.neg = n;
        self.trim();
        self
    }

    fn length(&self) -> usize {
        let mut d = self.d.clone();
        while d.len() > self.scale && d.last() == Some(&0) {
            d.pop();
        }
        d.len().max(1)
    }

    fn fmt(&self, obase: u32) -> String {
        if obase != 10 {
            let mut v = self.with_scale(0);
            v.neg = false;
            if v.is_zero() {
                return String::from("0");
            }
            let b = Num::from_i64(obase as i64);
            let mut digits = Vec::new();
            while !v.is_zero() {
                let r = v.rem(&b, 0).unwrap().to_i64();
                digits.push(
                    core::char::from_digit(r as u32, 16)
                        .unwrap()
                        .to_ascii_uppercase(),
                );
                v = v.div(&b, 0).unwrap();
            }
            let s: String = digits.iter().rev().collect();
            return if self.neg { format!("-{s}") } else { s };
        }
        let mut s = String::new();
        if self.neg && !self.is_zero() {
            s.push('-');
        }
        let int: String = self
            .d
            .iter()
            .skip(self.scale)
            .rev()
            .map(|d| (b'0' + d) as char)
            .collect();
        let frac: String = (0..self.scale)
            .rev()
            .map(|i| (b'0' + self.d.get(i).copied().unwrap_or(0)) as char)
            .collect();
        if int.is_empty() && frac.is_empty() {
            return String::from("0");
        }
        s.push_str(if int.is_empty() && self.scale == 0 {
            "0"
        } else {
            &int
        });
        if self.scale > 0 {
            s.push('.');
            s.push_str(&frac);
        }
        s
    }
}

/// Long division of little-endian decimal digit vectors.
fn long_div(a: &[u8], b: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let mut q = vec![0u8; a.len()];
    let mut r: Vec<u8> = Vec::new(); // little-endian
    let bn = Num {
        neg: false,
        d: b.to_vec(),
        scale: 0,
    };
    for i in (0..a.len()).rev() {
        r.insert(0, a[i]);
        let mut digit = 0;
        loop {
            let rn = Num {
                neg: false,
                d: r.clone(),
                scale: 0,
            };
            if Num::cmp_abs(&rn, &bn) == Ordering::Less {
                break;
            }
            r = Num::sub_abs(&rn, &bn).d;
            digit += 1;
        }
        q[i] = digit;
    }
    (q, r)
}

// ---------------------------------------------------------------------------
// Parser

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(String),
    Name(String),
    Str(String),
    Op(&'static str),
    Kw(&'static str),
    Nl,
    Eof,
}

const KWS: &[&str] = &[
    "if", "else", "while", "for", "break", "continue", "define", "return", "auto", "print", "quit",
    "halt", "sqrt", "length", "scale", "ibase", "obase", "last",
];
const OPS: &[&str] = &[
    "++", "--", "+=", "-=", "*=", "/=", "%=", "^=", "==", "<=", ">=", "!=", "&&", "||", "+", "-",
    "*", "/", "%", "^", "=", "<", ">", "!", "(", ")", "[", "]", "{", "}", ",", ";",
];

fn lex(s: &str) -> Result<Vec<Tok>, String> {
    let c: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut t = Vec::new();
    while i < c.len() {
        let ch = c[i];
        if ch == ' ' || ch == '\t' || ch == '\r' {
            i += 1;
        } else if ch == '\\' && c.get(i + 1) == Some(&'\n') {
            i += 2;
        } else if ch == '\n' {
            t.push(Tok::Nl);
            i += 1;
        } else if ch == '#' {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
        } else if ch == '/' && c.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < c.len() && !(c[i] == '*' && c[i + 1] == '/') {
                i += 1;
            }
            i += 2;
        } else if ch.is_ascii_digit() || ch == '.' || ch.is_ascii_uppercase() && ch <= 'F' {
            let st = i;
            while i < c.len()
                && (c[i].is_ascii_digit()
                    || c[i] == '.'
                    || (c[i].is_ascii_uppercase() && c[i] <= 'F'))
            {
                i += 1;
            }
            t.push(Tok::Num(c[st..i].iter().collect()));
        } else if ch.is_ascii_lowercase() || ch == '_' {
            let st = i;
            while i < c.len() && (c[i].is_ascii_lowercase() || c[i].is_ascii_digit() || c[i] == '_')
            {
                i += 1;
            }
            let w: String = c[st..i].iter().collect();
            match KWS.iter().find(|k| **k == w) {
                Some(k) => t.push(Tok::Kw(k)),
                None => t.push(Tok::Name(w)),
            }
        } else if ch == '"' {
            let st = i + 1;
            i += 1;
            while i < c.len() && c[i] != '"' {
                i += 1;
            }
            t.push(Tok::Str(c[st..i.min(c.len())].iter().collect()));
            i += 1;
        } else {
            let rest: String = c[i..(i + 2).min(c.len())].iter().collect();
            match OPS.iter().find(|o| rest.starts_with(**o)) {
                Some(o) => {
                    t.push(Tok::Op(o));
                    i += o.len();
                }
                None => return Err(format!("illegal character: {ch}")),
            }
        }
    }
    t.push(Tok::Eof);
    Ok(t)
}

#[derive(Clone, Debug)]
enum Lv {
    Var(String),
    Elem(String, Box<E>),
}

#[derive(Clone, Debug)]
enum E {
    Num(String),
    Lv(Lv),
    Assign(&'static str, Lv, Box<E>),
    Bin(&'static str, Box<E>, Box<E>),
    Neg(Box<E>),
    Not(Box<E>),
    Inc(bool, bool, Lv), // (increment, prefix)
    Call(String, Vec<E>),
    Sqrt(Box<E>),
    Length(Box<E>),
    ScaleOf(Box<E>),
}

#[derive(Clone, Debug)]
enum S {
    Expr(E),
    Str(String),
    Print(Vec<Result<E, String>>),
    If(E, Box<S>, Option<Box<S>>),
    While(E, Box<S>),
    For(Option<E>, Option<E>, Option<E>, Box<S>),
    Block(Vec<S>),
    Break,
    Continue,
    Return(Option<E>),
    Quit,
    Define(String, Rc<Func>),
    Empty,
}

#[derive(Debug)]
struct Func {
    params: Vec<(String, bool)>,
    autos: Vec<(String, bool)>,
    body: Vec<S>,
}

struct P {
    t: Vec<Tok>,
    i: usize,
}

impl P {
    fn peek(&self) -> &Tok {
        &self.t[self.i]
    }
    fn next(&mut self) -> Tok {
        let t = self.t[self.i].clone();
        if self.i + 1 < self.t.len() {
            self.i += 1;
        }
        t
    }
    fn is(&self, o: &str) -> bool {
        matches!(self.peek(), Tok::Op(x) if *x == o)
    }
    fn eat(&mut self, o: &str) -> bool {
        if self.is(o) {
            self.next();
            true
        } else {
            false
        }
    }
    fn expect(&mut self, o: &str) -> Result<(), String> {
        if self.eat(o) {
            Ok(())
        } else {
            Err(format!("syntax error: expected {o}"))
        }
    }
    fn nls(&mut self) {
        while matches!(self.peek(), Tok::Nl) || self.is(";") {
            self.next();
        }
    }

    fn stmt(&mut self) -> Result<S, String> {
        match self.peek().clone() {
            Tok::Nl | Tok::Op(";") => {
                self.next();
                Ok(S::Empty)
            }
            Tok::Str(s) => {
                self.next();
                Ok(S::Str(s))
            }
            Tok::Op("{") => {
                self.next();
                let mut v = Vec::new();
                loop {
                    self.nls();
                    if self.eat("}") {
                        break;
                    }
                    if matches!(self.peek(), Tok::Eof) {
                        return Err(String::from("unexpected end of input"));
                    }
                    v.push(self.stmt()?);
                }
                Ok(S::Block(v))
            }
            Tok::Kw(k) => {
                self.next();
                match k {
                    "if" => {
                        self.expect("(")?;
                        let c = self.expr()?;
                        self.expect(")")?;
                        self.skip_nl();
                        let t = self.stmt()?;
                        let save = self.i;
                        self.nls();
                        if matches!(self.peek(), Tok::Kw("else")) {
                            self.next();
                            self.skip_nl();
                            let e = self.stmt()?;
                            return Ok(S::If(c, Box::new(t), Some(Box::new(e))));
                        }
                        self.i = save;
                        Ok(S::If(c, Box::new(t), None))
                    }
                    "while" => {
                        self.expect("(")?;
                        let c = self.expr()?;
                        self.expect(")")?;
                        self.skip_nl();
                        Ok(S::While(c, Box::new(self.stmt()?)))
                    }
                    "for" => {
                        self.expect("(")?;
                        let a = if self.is(";") {
                            None
                        } else {
                            Some(self.expr()?)
                        };
                        self.expect(";")?;
                        let b = if self.is(";") {
                            None
                        } else {
                            Some(self.expr()?)
                        };
                        self.expect(";")?;
                        let c = if self.is(")") {
                            None
                        } else {
                            Some(self.expr()?)
                        };
                        self.expect(")")?;
                        self.skip_nl();
                        Ok(S::For(a, b, c, Box::new(self.stmt()?)))
                    }
                    "break" => Ok(S::Break),
                    "continue" => Ok(S::Continue),
                    "quit" | "halt" => Ok(S::Quit),
                    "return" => {
                        if matches!(
                            self.peek(),
                            Tok::Nl | Tok::Op(";") | Tok::Op("}") | Tok::Eof
                        ) {
                            return Ok(S::Return(None));
                        }
                        Ok(S::Return(Some(self.expr()?)))
                    }
                    "print" => {
                        let mut items = Vec::new();
                        loop {
                            match self.peek().clone() {
                                Tok::Str(s) => {
                                    self.next();
                                    items.push(Err(s));
                                }
                                _ => items.push(Ok(self.expr()?)),
                            }
                            if !self.eat(",") {
                                break;
                            }
                        }
                        Ok(S::Print(items))
                    }
                    "define" => {
                        let name = match self.next() {
                            Tok::Name(n) => n,
                            t => return Err(format!("bad function name {t:?}")),
                        };
                        self.expect("(")?;
                        let mut params = Vec::new();
                        while let Tok::Name(n) = self.peek().clone() {
                            self.next();
                            let arr = self.eat("[") && self.eat("]");
                            params.push((n, arr));
                            if !self.eat(",") {
                                break;
                            }
                        }
                        self.expect(")")?;
                        self.skip_nl();
                        self.expect("{")?;
                        let mut autos = Vec::new();
                        let mut body = Vec::new();
                        loop {
                            self.nls();
                            if matches!(self.peek(), Tok::Kw("auto")) {
                                self.next();
                                while let Tok::Name(n) = self.peek().clone() {
                                    self.next();
                                    let arr = self.eat("[") && self.eat("]");
                                    autos.push((n, arr));
                                    if !self.eat(",") {
                                        break;
                                    }
                                }
                                continue;
                            }
                            if self.eat("}") {
                                break;
                            }
                            if matches!(self.peek(), Tok::Eof) {
                                return Err(String::from("unexpected end of function"));
                            }
                            body.push(self.stmt()?);
                        }
                        Ok(S::Define(
                            name,
                            Rc::new(Func {
                                params,
                                autos,
                                body,
                            }),
                        ))
                    }
                    _ => {
                        self.i -= 1;
                        Ok(S::Expr(self.expr()?))
                    }
                }
            }
            _ => Ok(S::Expr(self.expr()?)),
        }
    }

    fn skip_nl(&mut self) {
        while matches!(self.peek(), Tok::Nl) {
            self.next();
        }
    }

    fn expr(&mut self) -> Result<E, String> {
        let l = self.or()?;
        if let Tok::Op(op) = self.peek().clone() {
            if matches!(op, "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "^=") {
                if let E::Lv(lv) = l {
                    self.next();
                    let r = self.expr()?;
                    return Ok(E::Assign(op, lv, Box::new(r)));
                }
                return Err(String::from("assignment to a non-variable"));
            }
        }
        Ok(l)
    }
    fn or(&mut self) -> Result<E, String> {
        let mut l = self.and()?;
        while self.eat("||") {
            l = E::Bin("||", Box::new(l), Box::new(self.and()?));
        }
        Ok(l)
    }
    fn and(&mut self) -> Result<E, String> {
        let mut l = self.not()?;
        while self.eat("&&") {
            l = E::Bin("&&", Box::new(l), Box::new(self.not()?));
        }
        Ok(l)
    }
    fn not(&mut self) -> Result<E, String> {
        if self.eat("!") {
            return Ok(E::Not(Box::new(self.not()?)));
        }
        self.rel()
    }
    fn rel(&mut self) -> Result<E, String> {
        let l = self.add()?;
        for op in ["==", "<=", ">=", "!=", "<", ">"] {
            if self.eat(op) {
                return Ok(E::Bin(op, Box::new(l), Box::new(self.add()?)));
            }
        }
        Ok(l)
    }
    fn add(&mut self) -> Result<E, String> {
        let mut l = self.mul()?;
        loop {
            if self.eat("+") {
                l = E::Bin("+", Box::new(l), Box::new(self.mul()?));
            } else if self.eat("-") {
                l = E::Bin("-", Box::new(l), Box::new(self.mul()?));
            } else {
                return Ok(l);
            }
        }
    }
    fn mul(&mut self) -> Result<E, String> {
        let mut l = self.unary()?;
        loop {
            let op = if self.eat("*") {
                "*"
            } else if self.eat("/") {
                "/"
            } else if self.eat("%") {
                "%"
            } else {
                return Ok(l);
            };
            l = E::Bin(op, Box::new(l), Box::new(self.unary()?));
        }
    }
    fn unary(&mut self) -> Result<E, String> {
        if self.eat("-") {
            return Ok(E::Neg(Box::new(self.unary()?)));
        }
        self.pow()
    }
    fn pow(&mut self) -> Result<E, String> {
        let b = self.post()?;
        if self.eat("^") {
            let e = self.unary()?;
            return Ok(E::Bin("^", Box::new(b), Box::new(e)));
        }
        Ok(b)
    }
    fn post(&mut self) -> Result<E, String> {
        if self.eat("++") {
            return Ok(E::Inc(true, true, self.lvalue()?));
        }
        if self.eat("--") {
            return Ok(E::Inc(false, true, self.lvalue()?));
        }
        let e = self.prim()?;
        if let E::Lv(lv) = &e {
            if self.eat("++") {
                return Ok(E::Inc(true, false, lv.clone()));
            }
            if self.eat("--") {
                return Ok(E::Inc(false, false, lv.clone()));
            }
        }
        Ok(e)
    }
    fn lvalue(&mut self) -> Result<Lv, String> {
        match self.prim()? {
            E::Lv(l) => Ok(l),
            _ => Err(String::from("expected a variable")),
        }
    }
    fn prim(&mut self) -> Result<E, String> {
        match self.next() {
            Tok::Num(n) => Ok(E::Num(n)),
            Tok::Op("(") => {
                let e = self.expr()?;
                self.expect(")")?;
                Ok(e)
            }
            Tok::Kw(k @ ("sqrt" | "length" | "scale")) if self.is("(") => {
                self.next();
                let e = self.expr()?;
                self.expect(")")?;
                Ok(match k {
                    "sqrt" => E::Sqrt(Box::new(e)),
                    "length" => E::Length(Box::new(e)),
                    _ => E::ScaleOf(Box::new(e)),
                })
            }
            Tok::Kw(k @ ("scale" | "ibase" | "obase" | "last")) => {
                Ok(E::Lv(Lv::Var(String::from(k))))
            }
            Tok::Name(n) => {
                if self.eat("(") {
                    let mut args = Vec::new();
                    if !self.eat(")") {
                        loop {
                            // Arrays are passed as name[].
                            if let (Tok::Name(a), Tok::Op("["), Tok::Op("]")) = (
                                self.t[self.i].clone(),
                                self.t.get(self.i + 1).cloned().unwrap_or(Tok::Eof),
                                self.t.get(self.i + 2).cloned().unwrap_or(Tok::Eof),
                            ) {
                                self.i += 3;
                                args.push(E::Lv(Lv::Elem(a, Box::new(E::Num(String::from("-1"))))));
                            } else {
                                args.push(self.expr()?);
                            }
                            if !self.eat(",") {
                                break;
                            }
                        }
                        self.expect(")")?;
                    }
                    return Ok(E::Call(n, args));
                }
                if self.eat("[") {
                    let i = self.expr()?;
                    self.expect("]")?;
                    return Ok(E::Lv(Lv::Elem(n, Box::new(i))));
                }
                Ok(E::Lv(Lv::Var(n)))
            }
            Tok::Op(".") => Ok(E::Lv(Lv::Var(String::from("last")))),
            t => Err(format!("syntax error near {t:?}")),
        }
    }
}

// ---------------------------------------------------------------------------
// Interpreter

enum Flow {
    Normal,
    Break,
    Continue,
    Return(Num),
    Quit,
}

#[derive(Default)]
struct Frame {
    vars: BTreeMap<String, Num>,
    arrays: BTreeMap<String, BTreeMap<i64, Num>>,
}

struct Bc {
    vars: BTreeMap<String, Num>,
    arrays: BTreeMap<String, BTreeMap<i64, Num>>,
    funcs: BTreeMap<String, Rc<Func>>,
    frames: Vec<Frame>,
    scale: usize,
    ibase: u32,
    obase: u32,
    last: Num,
}

impl Bc {
    fn get(&self, n: &str) -> Num {
        match n {
            "scale" => return Num::from_i64(self.scale as i64),
            "ibase" => return Num::from_i64(self.ibase as i64),
            "obase" => return Num::from_i64(self.obase as i64),
            "last" => return self.last.clone(),
            _ => {}
        }
        if let Some(f) = self.frames.last() {
            if let Some(v) = f.vars.get(n) {
                return v.clone();
            }
        }
        self.vars.get(n).cloned().unwrap_or(Num::zero())
    }

    fn set(&mut self, n: &str, v: Num) {
        match n {
            "scale" => self.scale = v.to_i64().clamp(0, 1000) as usize,
            "ibase" => self.ibase = v.to_i64().clamp(2, 16) as u32,
            "obase" => self.obase = v.to_i64().clamp(2, 16) as u32,
            "last" => self.last = v,
            _ => {
                if let Some(f) = self.frames.last_mut() {
                    if let Some(slot) = f.vars.get_mut(n) {
                        *slot = v;
                        return;
                    }
                }
                self.vars.insert(String::from(n), v);
            }
        }
    }

    fn array(&mut self, n: &str) -> &mut BTreeMap<i64, Num> {
        if self.frames.last().is_some_and(|f| f.arrays.contains_key(n)) {
            return self.frames.last_mut().unwrap().arrays.get_mut(n).unwrap();
        }
        self.arrays.entry(String::from(n)).or_default()
    }

    fn get_lv(&mut self, lv: &Lv) -> Result<Num, String> {
        match lv {
            Lv::Var(n) => Ok(self.get(n)),
            Lv::Elem(n, i) => {
                let k = self.eval(i)?.to_i64();
                Ok(self.array(n).get(&k).cloned().unwrap_or(Num::zero()))
            }
        }
    }

    fn set_lv(&mut self, lv: &Lv, v: Num) -> Result<(), String> {
        match lv {
            Lv::Var(n) => self.set(n, v),
            Lv::Elem(n, i) => {
                let k = self.eval(i)?.to_i64();
                self.array(n).insert(k, v);
            }
        }
        Ok(())
    }

    fn arith(&self, op: &str, a: &Num, b: &Num) -> Result<Num, String> {
        Ok(match op {
            "+" => a.add(b),
            "-" => a.sub(b),
            "*" => a.mul_scaled(b, self.scale),
            "/" => a.div(b, self.scale).ok_or("divide by zero")?,
            "%" => a.rem(b, self.scale).ok_or("divide by zero")?,
            _ => a.pow(b, self.scale),
        })
    }

    fn eval(&mut self, e: &E) -> Result<Num, String> {
        Ok(match e {
            E::Num(s) => Num::parse(s, self.ibase),
            E::Lv(lv) => self.get_lv(lv)?,
            E::Assign(op, lv, r) => {
                let rv = self.eval(r)?;
                let v = if *op == "=" {
                    rv
                } else {
                    let cur = self.get_lv(lv)?;
                    self.arith(&op[..1], &cur, &rv)?
                };
                self.set_lv(lv, v.clone())?;
                v
            }
            E::Bin(op, a, b) => {
                let x = self.eval(a)?;
                match *op {
                    "&&" => {
                        if x.is_zero() {
                            return Ok(Num::zero());
                        }
                        Num::from_i64(!self.eval(b)?.is_zero() as i64)
                    }
                    "||" => {
                        if !x.is_zero() {
                            return Ok(Num::from_i64(1));
                        }
                        Num::from_i64(!self.eval(b)?.is_zero() as i64)
                    }
                    "==" | "<=" | ">=" | "!=" | "<" | ">" => {
                        let y = self.eval(b)?;
                        let o = x.cmp(&y);
                        let t = match *op {
                            "==" => o == Ordering::Equal,
                            "!=" => o != Ordering::Equal,
                            "<" => o == Ordering::Less,
                            ">" => o == Ordering::Greater,
                            "<=" => o != Ordering::Greater,
                            _ => o != Ordering::Less,
                        };
                        Num::from_i64(t as i64)
                    }
                    _ => {
                        let y = self.eval(b)?;
                        self.arith(op, &x, &y)?
                    }
                }
            }
            E::Neg(a) => self.eval(a)?.neg(),
            E::Not(a) => Num::from_i64(self.eval(a)?.is_zero() as i64),
            E::Inc(inc, prefix, lv) => {
                let old = self.get_lv(lv)?;
                let new = if *inc {
                    old.add(&Num::from_i64(1))
                } else {
                    old.sub(&Num::from_i64(1))
                };
                self.set_lv(lv, new.clone())?;
                if *prefix {
                    new
                } else {
                    old
                }
            }
            E::Sqrt(a) => {
                let v = self.eval(a)?;
                v.sqrt(self.scale)
                    .ok_or("square root of a negative number")?
            }
            E::Length(a) => Num::from_i64(self.eval(a)?.length() as i64),
            E::ScaleOf(a) => Num::from_i64(self.eval(a)?.scale as i64),
            E::Call(n, args) => self.call(n, args)?,
        })
    }

    fn call(&mut self, name: &str, args: &[E]) -> Result<Num, String> {
        // Math library (-l) on f64.
        if let Some(f) = match name {
            "s" => Some(textkit::fmath::sin as fn(f64) -> f64),
            "c" => Some(textkit::fmath::cos as fn(f64) -> f64),
            "a" => Some(textkit::fmath::atan as fn(f64) -> f64),
            "l" => Some(textkit::fmath::ln as fn(f64) -> f64),
            "e" => Some(textkit::fmath::exp as fn(f64) -> f64),
            _ => None,
        } {
            if !self.funcs.contains_key(name) && self.vars.contains_key("\x01mathlib") {
                let x = self.eval(args.first().ok_or("missing argument")?)?.to_f64();
                return Ok(Num::from_f64(f(x), self.scale));
            }
        }
        let func = self
            .funcs
            .get(name)
            .cloned()
            .ok_or_else(|| format!("function {name} not defined"))?;
        if args.len() != func.params.len() {
            return Err(format!("function {name}: wrong number of arguments"));
        }
        if self.frames.len() > 1000 {
            return Err(String::from("recursion too deep"));
        }
        let mut frame = Frame::default();
        for ((p, is_arr), a) in func.params.iter().zip(args) {
            if *is_arr {
                if let E::Lv(Lv::Elem(src, _)) = a {
                    let copy = self.array(src).clone();
                    frame.arrays.insert(p.clone(), copy);
                }
            } else {
                frame.vars.insert(p.clone(), self.eval(a)?);
            }
        }
        for (a, is_arr) in &func.autos {
            if *is_arr {
                frame.arrays.insert(a.clone(), BTreeMap::new());
            } else {
                frame.vars.insert(a.clone(), Num::zero());
            }
        }
        self.frames.push(frame);
        let mut result = Num::zero();
        for s in &func.body {
            match self.exec(s)? {
                Flow::Return(v) => {
                    result = v;
                    break;
                }
                Flow::Quit => {
                    self.frames.pop();
                    return Err(String::from("\x01quit"));
                }
                _ => {}
            }
        }
        self.frames.pop();
        Ok(result)
    }

    fn print(&mut self, v: &Num) {
        let s = v.fmt(self.obase);
        // Long numbers are split with backslash-newline every 70 chars.
        let chars: Vec<char> = s.chars().collect();
        let mut out = String::new();
        for (i, c) in chars.iter().enumerate() {
            if i > 0 && i % 69 == 0 {
                out.push_str("\\\n");
            }
            out.push(*c);
        }
        println!("{out}");
    }

    fn exec(&mut self, s: &S) -> Result<Flow, String> {
        match s {
            S::Empty => {}
            S::Expr(e) => {
                let v = self.eval(e)?;
                if !matches!(e, E::Assign(..)) && !matches!(e, E::Inc(..)) {
                    self.print(&v);
                    self.last = v;
                }
            }
            S::Str(t) => print!("{}", apps::shutil::unescape(t, false).0),
            S::Print(items) => {
                for it in items {
                    match it {
                        Ok(e) => {
                            let v = self.eval(e)?;
                            print!("{}", v.fmt(self.obase));
                            self.last = v;
                        }
                        Err(t) => print!("{}", apps::shutil::unescape(t, false).0),
                    }
                }
            }
            S::If(c, t, e) => {
                if !self.eval(c)?.is_zero() {
                    return self.exec(t);
                } else if let Some(e) = e {
                    return self.exec(e);
                }
            }
            S::While(c, b) => {
                while !self.eval(c)?.is_zero() {
                    match self.exec(b)? {
                        Flow::Break => break,
                        Flow::Normal | Flow::Continue => {}
                        f => return Ok(f),
                    }
                }
            }
            S::For(a, c, step, b) => {
                if let Some(a) = a {
                    self.eval(a)?;
                }
                loop {
                    if let Some(c) = c {
                        if self.eval(c)?.is_zero() {
                            break;
                        }
                    }
                    match self.exec(b)? {
                        Flow::Break => break,
                        Flow::Normal | Flow::Continue => {}
                        f => return Ok(f),
                    }
                    if let Some(s) = step {
                        self.eval(s)?;
                    }
                }
            }
            S::Block(v) => {
                for st in v {
                    match self.exec(st)? {
                        Flow::Normal => {}
                        f => return Ok(f),
                    }
                }
            }
            S::Break => return Ok(Flow::Break),
            S::Continue => return Ok(Flow::Continue),
            S::Return(e) => {
                let v = match e {
                    Some(e) => self.eval(e)?,
                    None => Num::zero(),
                };
                return Ok(Flow::Return(v));
            }
            S::Quit => return Ok(Flow::Quit),
            S::Define(n, f) => {
                self.funcs.insert(n.clone(), f.clone());
            }
        }
        Ok(Flow::Normal)
    }

    /// Runs program text; returns false on `quit`.
    fn run(&mut self, src: &str) -> bool {
        let toks = match lex(src) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("bc: {e}");
                return true;
            }
        };
        let mut p = P { t: toks, i: 0 };
        loop {
            p.nls();
            if matches!(p.peek(), Tok::Eof) {
                return true;
            }
            let st = match p.stmt() {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("bc: {e}");
                    // Skip to the next line.
                    while !matches!(p.peek(), Tok::Nl | Tok::Eof) {
                        p.next();
                    }
                    continue;
                }
            };
            match self.exec(&st) {
                Ok(Flow::Quit) => return false,
                Ok(_) => {}
                Err(e) if e == "\x01quit" => return false,
                Err(e) => eprintln!("bc: {e}"),
            }
        }
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut bc = Bc {
        vars: BTreeMap::new(),
        arrays: BTreeMap::new(),
        funcs: BTreeMap::new(),
        frames: Vec::new(),
        scale: 0,
        ibase: 10,
        obase: 10,
        last: Num::zero(),
    };
    let mut files = Vec::new();
    for a in &args[1..] {
        match a.as_str() {
            "-l" | "--mathlib" => {
                bc.scale = 20;
                bc.vars.insert(String::from("\x01mathlib"), Num::zero());
            }
            "-q" | "--quiet" | "-s" => {}
            _ => files.push(a.clone()),
        }
    }
    for f in &files {
        match fs::read_to_string(f) {
            Ok(s) => {
                if !bc.run(&s) {
                    return 0;
                }
            }
            Err(e) => {
                eprintln!("bc: {f}: {e}");
                return 1;
            }
        }
    }
    // Interactive or piped input, a line (or complete block) at a time.
    let mut reader = io::LineReader::new(0);
    let mut pending = String::new();
    let mut depth = 0i32;
    while let Ok(Some(line)) = reader.read_line() {
        let l = String::from_utf8_lossy(&line).into_owned();
        depth += l.matches('{').count() as i32 - l.matches('}').count() as i32;
        pending.push_str(&l);
        pending.push('\n');
        if depth > 0 || l.ends_with('\\') {
            continue;
        }
        let src = core::mem::take(&mut pending);
        if !bc.run(&src) {
            break;
        }
    }
    if !pending.is_empty() {
        bc.run(&pending);
    }
    0
}
