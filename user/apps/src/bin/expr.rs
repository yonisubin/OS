//! expr: evaluate expressions (| & = > >= < <= != + - * / % : match
//! substr index length, parentheses).
#![no_std]
#![no_main]

use textkit::regex::Regex;
use ulib::prelude::*;

struct E<'a> {
    a: &'a [String],
    i: usize,
}

#[derive(Clone)]
enum V {
    I(i64),
    S(String),
}

impl V {
    fn s(&self) -> String {
        match self {
            V::I(n) => format!("{n}"),
            V::S(s) => s.clone(),
        }
    }
    fn int(&self) -> Option<i64> {
        match self {
            V::I(n) => Some(*n),
            V::S(s) => s.parse().ok(),
        }
    }
    fn null(&self) -> bool {
        match self {
            V::I(n) => *n == 0,
            V::S(s) => s.is_empty() || s == "0",
        }
    }
}

impl E<'_> {
    fn peek(&self) -> Option<&str> {
        self.a.get(self.i).map(|s| s.as_str())
    }
    fn eat(&mut self, t: &str) -> bool {
        if self.peek() == Some(t) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn or(&mut self) -> Result<V, String> {
        let mut l = self.and()?;
        while self.eat("|") {
            let r = self.and()?;
            l = if l.null() {
                if r.null() {
                    V::I(0)
                } else {
                    r
                }
            } else {
                l
            };
        }
        Ok(l)
    }
    fn and(&mut self) -> Result<V, String> {
        let mut l = self.cmp()?;
        while self.eat("&") {
            let r = self.cmp()?;
            l = if l.null() || r.null() { V::I(0) } else { l };
        }
        Ok(l)
    }
    fn cmp(&mut self) -> Result<V, String> {
        let mut l = self.add()?;
        loop {
            let op = match self.peek() {
                Some(o @ ("=" | "==" | "!=" | "<" | "<=" | ">" | ">=")) => String::from(o),
                _ => return Ok(l),
            };
            self.i += 1;
            let r = self.add()?;
            let ord = match (l.int(), r.int()) {
                (Some(a), Some(b)) => a.cmp(&b),
                _ => l.s().cmp(&r.s()),
            };
            use core::cmp::Ordering::*;
            let t = match op.as_str() {
                "=" | "==" => ord == Equal,
                "!=" => ord != Equal,
                "<" => ord == Less,
                "<=" => ord != Greater,
                ">" => ord == Greater,
                _ => ord != Less,
            };
            l = V::I(t as i64);
        }
    }
    fn add(&mut self) -> Result<V, String> {
        let mut l = self.mul()?;
        loop {
            let op = match self.peek() {
                Some(o @ ("+" | "-")) => String::from(o),
                _ => return Ok(l),
            };
            self.i += 1;
            let r = self.mul()?;
            let (a, b) = (
                l.int().ok_or("non-integer argument")?,
                r.int().ok_or("non-integer argument")?,
            );
            l = V::I(if op == "+" {
                a.wrapping_add(b)
            } else {
                a.wrapping_sub(b)
            });
        }
    }
    fn mul(&mut self) -> Result<V, String> {
        let mut l = self.colon()?;
        loop {
            let op = match self.peek() {
                Some(o @ ("*" | "/" | "%")) => String::from(o),
                _ => return Ok(l),
            };
            self.i += 1;
            let r = self.colon()?;
            let (a, b) = (
                l.int().ok_or("non-integer argument")?,
                r.int().ok_or("non-integer argument")?,
            );
            if op != "*" && b == 0 {
                return Err(String::from("division by zero"));
            }
            l = V::I(match op.as_str() {
                "*" => a.wrapping_mul(b),
                "/" => a / b,
                _ => a % b,
            });
        }
    }
    fn colon(&mut self) -> Result<V, String> {
        let mut l = self.prim()?;
        while self.eat(":") {
            let r = self.prim()?;
            l = do_match(&l.s(), &r.s())?;
        }
        Ok(l)
    }
    fn prim(&mut self) -> Result<V, String> {
        let t = self.peek().ok_or("syntax error")?.to_string();
        self.i += 1;
        Ok(match t.as_str() {
            "(" => {
                let v = self.or()?;
                if !self.eat(")") {
                    return Err(String::from("syntax error: expecting ')'"));
                }
                v
            }
            "match" => {
                let s = self.prim()?.s();
                let p = self.prim()?.s();
                do_match(&s, &p)?
            }
            "substr" => {
                let s: Vec<char> = self.prim()?.s().chars().collect();
                let p = self.prim()?.int().unwrap_or(0);
                let n = self.prim()?.int().unwrap_or(0);
                if p < 1 || n < 1 || p as usize > s.len() {
                    V::S(String::new())
                } else {
                    V::S(
                        s[p as usize - 1..(p as usize - 1 + n as usize).min(s.len())]
                            .iter()
                            .collect(),
                    )
                }
            }
            "index" => {
                let s = self.prim()?.s();
                let c = self.prim()?.s();
                V::I(
                    s.chars()
                        .position(|x| c.contains(x))
                        .map_or(0, |i| i as i64 + 1),
                )
            }
            "length" => V::I(self.prim()?.s().chars().count() as i64),
            "+" => V::S(
                self.peek()
                    .map(String::from)
                    .inspect(|_| self.i += 1)
                    .unwrap_or_default(),
            ),
            _ => match t.parse::<i64>() {
                Ok(n) => V::I(n),
                Err(_) => V::S(t),
            },
        })
    }
}

fn do_match(s: &str, p: &str) -> Result<V, String> {
    let re = Regex::new(&format!("^{p}"), false, false).map_err(|e| e.to_string())?;
    let chars: Vec<char> = s.chars().collect();
    Ok(match re.captures_at(&chars, 0) {
        Some(c) => {
            if re.groups() > 0 {
                V::S(
                    c[1].map(|(a, b)| chars[a..b].iter().collect())
                        .unwrap_or_default(),
                )
            } else {
                V::I(c[0].map_or(0, |(a, b)| (b - a) as i64))
            }
        }
        None => {
            if re.groups() > 0 {
                V::S(String::new())
            } else {
                V::I(0)
            }
        }
    })
}

#[no_mangle]
pub fn main() -> i32 {
    let args = &env::args()[1..];
    let mut e = E { a: args, i: 0 };
    match e.or() {
        Ok(v) if e.i == args.len() => {
            println!("{}", v.s());
            v.null() as i32
        }
        Ok(_) => {
            eprintln!("expr: syntax error");
            2
        }
        Err(err) => {
            eprintln!("expr: {err}");
            2
        }
    }
}
