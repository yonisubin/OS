//! rxc: Rux32's own compiler for "Rux-Rust", a subset of Rust (see
//! docs/RXC_LANGUAGE.md). It produces static RV32IM ELF executables for
//! Rux32 directly: lexer -> parser -> name resolution and type checking
//! (per monomorphized instance) -> code generation -> ELF.
//!
//! The crate is `no_std` + `alloc` so the same compiler runs on the host
//! and inside Rux32.

#![no_std]

extern crate alloc;

pub mod asm;
pub mod ast;
pub mod check;
pub mod gen;
pub mod lexer;
pub mod parser;
pub mod prelude;
pub mod sema;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::UnsafeCell;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Span {
    pub file: u32,
    pub line: u32,
    pub col: u32,
}

#[derive(Debug, Clone)]
pub struct Error {
    pub span: Span,
    pub msg: String,
}

pub type Result<T> = core::result::Result<T, Error>;

pub fn err(span: Span, msg: &str) -> Error {
    Error {
        span,
        msg: String::from(msg),
    }
}

/// Source file names, indexed by `Span::file`.
struct Files(UnsafeCell<Vec<String>>);
// SAFETY: the compiler is single-threaded.
unsafe impl Sync for Files {}
static FILES: Files = Files(UnsafeCell::new(Vec::new()));

fn files() -> &'static mut Vec<String> {
    // SAFETY: single-threaded use (see `Files`).
    unsafe { &mut *FILES.0.get() }
}

pub(crate) fn add_file(name: &str) -> u32 {
    let f = files();
    f.push(String::from(name));
    (f.len() - 1) as u32
}

/// Formats an error as `file:line:col: error: message`.
pub fn render(e: &Error) -> String {
    let name = files()
        .get(e.span.file as usize)
        .cloned()
        .unwrap_or_else(|| String::from("?"));
    if e.span.line == 0 {
        format!("{name}: error: {}", e.msg)
    } else {
        format!("{name}:{}:{}: error: {}", e.span.line, e.span.col, e.msg)
    }
}

/// Compiles a program. `main_name` is the main file's display name and
/// `loader("a/b")` returns the source of module file `a/b.rs` (relative to
/// the main file's directory).
pub fn compile(
    main_name: &str,
    main_src: &str,
    loader: &mut dyn FnMut(&str) -> Option<String>,
) -> core::result::Result<Vec<u8>, String> {
    files().clear();
    let mut next_id = 0;
    let run = |next_id: &mut ast::NodeId,
               loader: &mut dyn FnMut(&str) -> Option<String>|
     -> Result<Vec<u8>> {
        let pf = add_file("<prelude>");
        let psrc = prelude::source();
        let ptoks = lexer::lex(&psrc, pf)?;
        let pitems = parser::Parser::new(&ptoks, next_id).file()?;
        let mf = add_file(main_name);
        let toks = lexer::lex(main_src, mf)?;
        let items = parser::Parser::new(&toks, next_id).file()?;
        let prog = sema::Program::build(pitems, items, loader, next_id)?;
        let main = match prog.mods[prog.root as usize].names.get("main") {
            Some(sema::Def::Fn(f)) => *f,
            _ => {
                return Err(err(
                    Span {
                        file: mf,
                        line: 0,
                        col: 0,
                    },
                    "no `main` function",
                ))
            }
        };
        gen::Codegen::new(&prog, *next_id).compile(main)
    };
    run(&mut next_id, loader).map_err(|e| render(&e))
}
