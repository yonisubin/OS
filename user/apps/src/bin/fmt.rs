//! fmt: reflow paragraphs to a width (-w N, default 75).
#![no_std]
#![no_main]

use apps::Out;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut width = 75usize;
    let mut files = Vec::new();
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        if a == "-w" {
            width = args.get(i + 1).and_then(|v| v.parse().ok()).unwrap_or(75);
            i += 1;
        } else if let Some(v) = a.strip_prefix("-w").or_else(|| a.strip_prefix('-')) {
            width = v.parse().unwrap_or(75);
        } else {
            files.push(a.clone());
        }
        i += 1;
    }
    if files.is_empty() {
        files.push(String::from("-"));
    }
    let mut out = Out::new();
    for f in &files {
        let Ok(d) = apps::read_input(f) else { continue };
        let text = String::from_utf8_lossy(&d);
        let mut para: Vec<String> = Vec::new();
        let mut indent = String::new();
        let flush = |para: &mut Vec<String>, indent: &str, out: &mut Out| {
            if para.is_empty() {
                return;
            }
            let mut line = String::from(indent);
            for w in para.drain(..) {
                if line.len() > indent.len() && line.chars().count() + 1 + w.chars().count() > width
                {
                    out.line(&line);
                    line = String::from(indent);
                }
                if line.len() > indent.len() {
                    line.push(' ');
                }
                line.push_str(&w);
            }
            out.line(&line);
        };
        for l in text.lines() {
            if l.trim().is_empty() {
                flush(&mut para, &indent, &mut out);
                out.line("");
                continue;
            }
            if para.is_empty() {
                indent = l.chars().take_while(|c| c.is_whitespace()).collect();
            }
            para.extend(l.split_whitespace().map(String::from));
        }
        flush(&mut para, &indent, &mut out);
    }
    0
}
