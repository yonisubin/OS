//! Tokenizer.

use crate::{err, Result, Span};
use alloc::string::String;
use alloc::vec::Vec;

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Ident(String),
    /// Integer literal with optional type suffix.
    Int(u64, Option<String>),
    Str(String),
    Char(u32),
    Byte(u8),
    Lifetime(String),
    Punct(&'static str),
    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub tok: Tok,
    pub span: Span,
}

const PUNCTS: &[&str] = &[
    "<<=", ">>=", "...", "..=", "::", "->", "=>", "==", "!=", "<=", ">=", "&&", "||", "+=", "-=",
    "*=", "/=", "%=", "^=", "&=", "|=", "<<", ">>", "..", "+", "-", "*", "/", "%", "^", "!", "&",
    "|", "=", "<", ">", "@", ".", ",", ";", ":", "#", "$", "?", "{", "}", "[", "]", "(", ")",
];

pub fn lex(src: &str, file: u32) -> Result<Vec<Token>> {
    let b = src.as_bytes();
    let mut i = 0;
    let mut line = 1u32;
    let mut col = 1u32;
    let mut out = Vec::new();
    macro_rules! adv {
        ($n:expr) => {{
            for _ in 0..$n {
                if b[i] == b'\n' {
                    line += 1;
                    col = 1;
                } else {
                    col += 1;
                }
                i += 1;
            }
        }};
    }
    while i < b.len() {
        let c = b[i];
        let span = Span { file, line, col };
        if c.is_ascii_whitespace() {
            adv!(1);
            continue;
        }
        if c == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                adv!(1);
            }
            continue;
        }
        if c == b'/' && b.get(i + 1) == Some(&b'*') {
            let mut depth = 0;
            loop {
                if i + 1 >= b.len() {
                    return Err(err(span, "unterminated comment"));
                }
                if b[i] == b'/' && b[i + 1] == b'*' {
                    depth += 1;
                    adv!(2);
                } else if b[i] == b'*' && b[i + 1] == b'/' {
                    depth -= 1;
                    adv!(2);
                    if depth == 0 {
                        break;
                    }
                } else {
                    adv!(1);
                }
            }
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            // byte / byte string literals
            if c == b'b' && b.get(i + 1) == Some(&b'\'') {
                adv!(1);
                let (v, n) = char_lit(&b[i..], span)?;
                adv!(n);
                if v > 255 {
                    return Err(err(span, "byte literal out of range"));
                }
                out.push(Token {
                    tok: Tok::Byte(v as u8),
                    span,
                });
                continue;
            }
            if c == b'b' && b.get(i + 1) == Some(&b'"') {
                adv!(1);
                let (s, n) = str_lit(&b[i..], span)?;
                adv!(n);
                out.push(Token {
                    tok: Tok::Str(s),
                    span,
                });
                continue;
            }
            let start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                adv!(1);
            }
            let s = String::from(&src[start..i]);
            out.push(Token {
                tok: Tok::Ident(s),
                span,
            });
            continue;
        }
        if c.is_ascii_digit() {
            let (radix, skip) = match (c, b.get(i + 1)) {
                (b'0', Some(b'x')) => (16, 2),
                (b'0', Some(b'b')) => (2, 2),
                (b'0', Some(b'o')) => (8, 2),
                _ => (10, 0),
            };
            adv!(skip);
            let mut v: u64 = 0;
            while i < b.len() {
                let d = b[i];
                let digit = match d {
                    b'_' => {
                        adv!(1);
                        continue;
                    }
                    b'0'..=b'9' => (d - b'0') as u64,
                    b'a'..=b'f' if radix == 16 => (d - b'a' + 10) as u64,
                    b'A'..=b'F' if radix == 16 => (d - b'A' + 10) as u64,
                    _ => break,
                };
                if digit >= radix {
                    break;
                }
                v = v.wrapping_mul(radix).wrapping_add(digit);
                adv!(1);
            }
            // `1..2` must not lex as a float; floats are unsupported anyway.
            let mut suffix = None;
            if i < b.len() && (b[i] == b'i' || b[i] == b'u') {
                let start = i;
                while i < b.len() && b[i].is_ascii_alphanumeric() {
                    adv!(1);
                }
                suffix = Some(String::from(&src[start..i]));
            }
            out.push(Token {
                tok: Tok::Int(v, suffix),
                span,
            });
            continue;
        }
        if c == b'\'' {
            // lifetime or char
            if i + 2 < b.len()
                && (b[i + 1].is_ascii_alphabetic() || b[i + 1] == b'_')
                && b[i + 2] != b'\''
            {
                let start = i + 1;
                adv!(1);
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    adv!(1);
                }
                out.push(Token {
                    tok: Tok::Lifetime(String::from(&src[start..i])),
                    span,
                });
                continue;
            }
            let (v, n) = char_lit(&b[i..], span)?;
            adv!(n);
            out.push(Token {
                tok: Tok::Char(v),
                span,
            });
            continue;
        }
        if c == b'"' {
            let (s, n) = str_lit(&b[i..], span)?;
            adv!(n);
            out.push(Token {
                tok: Tok::Str(s),
                span,
            });
            continue;
        }
        if c == b'r' && b.get(i + 1) == Some(&b'"') {
            // raw string r"..."
            adv!(2);
            let start = i;
            while i < b.len() && b[i] != b'"' {
                adv!(1);
            }
            let s = String::from(&src[start..i]);
            adv!(1);
            out.push(Token {
                tok: Tok::Str(s),
                span,
            });
            continue;
        }
        let rest = &src[i..];
        match PUNCTS.iter().find(|p| rest.starts_with(**p)) {
            Some(p) => {
                adv!(p.len());
                out.push(Token {
                    tok: Tok::Punct(p),
                    span,
                });
            }
            None => return Err(err(span, "unexpected character")),
        }
    }
    out.push(Token {
        tok: Tok::Eof,
        span: Span { file, line, col },
    });
    Ok(out)
}

fn escape(b: &[u8], span: Span) -> Result<(u32, usize)> {
    // b[0] == '\\'
    let c = *b.get(1).ok_or_else(|| err(span, "bad escape"))?;
    Ok(match c {
        b'n' => (10, 2),
        b't' => (9, 2),
        b'r' => (13, 2),
        b'0' => (0, 2),
        b'\\' => (92, 2),
        b'\'' => (39, 2),
        b'"' => (34, 2),
        b'x' => {
            let h = core::str::from_utf8(b.get(2..4).ok_or_else(|| err(span, "bad \\x escape"))?)
                .ok()
                .and_then(|s| u32::from_str_radix(s, 16).ok())
                .ok_or_else(|| err(span, "bad \\x escape"))?;
            (h, 4)
        }
        b'u' => {
            let end = b
                .iter()
                .position(|&x| x == b'}')
                .ok_or_else(|| err(span, "bad \\u escape"))?;
            let h = core::str::from_utf8(&b[3..end])
                .ok()
                .and_then(|s| u32::from_str_radix(s, 16).ok())
                .ok_or_else(|| err(span, "bad \\u escape"))?;
            (h, end + 1)
        }
        _ => return Err(err(span, "unknown escape")),
    })
}

fn decode_utf8(b: &[u8]) -> (u32, usize) {
    let s = core::str::from_utf8(&b[..b.len().min(4)])
        .unwrap_or_else(|e| core::str::from_utf8(&b[..e.valid_up_to()]).unwrap_or(""));
    match s.chars().next() {
        Some(ch) => (ch as u32, ch.len_utf8()),
        None => (b[0] as u32, 1),
    }
}

fn char_lit(b: &[u8], span: Span) -> Result<(u32, usize)> {
    // b[0] == '\''
    let (v, n) = if b.get(1) == Some(&b'\\') {
        escape(&b[1..], span)?
    } else {
        decode_utf8(&b[1..])
    };
    if b.get(1 + n) != Some(&b'\'') {
        return Err(err(span, "unterminated character literal"));
    }
    Ok((v, n + 2))
}

fn str_lit(b: &[u8], span: Span) -> Result<(String, usize)> {
    let mut i = 1;
    let mut s = String::new();
    loop {
        match b.get(i) {
            None => return Err(err(span, "unterminated string")),
            Some(b'"') => return Ok((s, i + 1)),
            Some(b'\\') => {
                // line continuation
                if b.get(i + 1) == Some(&b'\n') {
                    i += 2;
                    while b.get(i).is_some_and(|c| c.is_ascii_whitespace()) {
                        i += 1;
                    }
                    continue;
                }
                let (v, n) = escape(&b[i..], span)?;
                s.push(char::from_u32(v).unwrap_or('?'));
                i += n;
            }
            Some(_) => {
                let (v, n) = decode_utf8(&b[i..]);
                s.push(char::from_u32(v).unwrap_or('?'));
                i += n;
            }
        }
    }
}
