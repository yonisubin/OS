# Rux-Rust: the language accepted by `rxc`

`rxc` is Rux32's own compiler. It translates a subset of Rust ("Rux-Rust") directly into RV32IM machine code and writes a static ELF executable that runs on Rux32. This document freezes the subset for milestones M11 and M12.

**Design rule.** Every valid Rux-Rust program that only uses the documented prelude is also a valid Rust program with the same output. The test suite relies on this: each golden program is compiled with both `rustc` (on the host) and `rxc` (run on Rux32), and the outputs must match.

## Lexical structure

Rust's tokens: identifiers, keywords, integer literals (decimal, `0x`, `0b`, `0o`, `_` separators, type suffixes), char and byte literals (`'a'`, `b'a'`, escapes `\n \t \r \0 \\ \' \" \x41`), string literals (with the same escapes), comments (`//`, `/* */`, doc comments are comments), lifetimes (parsed and ignored), and attributes `#[...]` and `#![...]` (parsed and ignored).

## Items

| Item | Notes |
|---|---|
| `fn` | Parameters with simple patterns (`x`, `mut x`, `_`), return type, generic type parameters (bounds and `where` clauses parsed and ignored). |
| `struct` | Named fields, tuple structs and unit structs. Generic parameters allowed. |
| `enum` | Unit, tuple and struct variants. Generic parameters allowed. |
| `impl Type { ... }`, `impl Trait for Type { ... }` | Methods with `self`, `&self`, `&mut self` or no receiver (associated functions). Generic impls such as `impl<T> Stack<T>`. |
| `trait` | Method signatures only. Traits are used for static dispatch; default methods are not supported. |
| `const`, `static` | Any type that `rxc` can lay out. `static mut` is allowed in `unsafe` code. |
| `mod name { ... }`, `mod name;` | `mod name;` loads `name.rs` next to the current file. |
| `use` | Paths, `self::`, `super::`, `crate::`, groups `{a, b}`, aliases `as`. `use std::...` is accepted for the prelude names below. |

Visibility (`pub`, `pub(crate)`) is accepted and ignored.

## Types

| Type | Size (bytes) | Notes |
|---|---|---|
| `i8 u8 i16 u16 i32 u32 isize usize` | 1, 1, 2, 2, 4, 4, 4, 4 | Arithmetic wraps on overflow, as in a Rust release build. |
| `bool` | 1 | |
| `char` | 4 | |
| `()` | 0 | |
| `&T`, `&mut T`, `*const T`, `*mut T` | 4 | |
| `&str`, `&[T]` | 8 | Pointer and length. |
| `[T; N]` | N × size | |
| `(A, B, ...)` | C-like layout | |
| `struct`, `enum` | C-like layout | An enum is a 32-bit tag followed by the largest payload. |
| `Box<T>`, `Vec<T>`, `String`, `Option<T>`, `Result<T, E>` | | From the prelude, which is itself written in Rux-Rust. |

64-bit integers, floating point, `dyn Trait`, function pointers and closures are **not** supported.

Generics are monomorphized: each use with concrete types is type-checked and compiled separately (template style). Trait bounds are not checked, but calls through them resolve on the concrete type.

## Expressions and statements

**Supported:**
- `let` with patterns and optional type annotations. Shadowing.
- Arithmetic, comparison, bitwise and shift operators, `&&`/`||`, unary `- ! * & &mut`, and compound assignment.
- `as` casts between integers, `bool`, `char`, `u8`, pointers and `usize`.
- Blocks are expressions. `if`/`else`, `if let`, `while`, `while let`, `loop` (with `break value`), `for x in a..b` and `for x in a..=b`, labeled `break`/`continue`, `return`.
- `match` with:
  - literal and range patterns (`1..=5`),
  - wildcards, bindings (`x`, `mut x`, `ref x`, `x @ pat`),
  - tuple, struct and enum patterns, and or-patterns (`A | B`),
  - guards (`if cond`),
  - match ergonomics (matching through `&` binds references).
- Struct literals, including `..base` update syntax. Tuple and array literals (`[a, b]`, `[x; n]`).
- Field access, tuple fields `.0`, indexing of arrays, slices and `Vec`, and slicing with ranges (`&v[a..b]`).
- Method calls with automatic referencing and dereferencing (through `&` and `Box`). Associated function calls such as `Vec::new()`, `Point::new(1, 2)` and `Stack::<i32>::new()`.
- The `?` operator on `Option` and `Result`.
- `unsafe` blocks, raw-pointer dereference, `static mut`.

**Macros:**
- `println!`, `print!`, `eprintln!`, `eprint!`: `{}` placeholders for integers, `bool`, `char`, `&str`, `String` and references to them. `{{` and `}}` are literal braces.
- `format!`: the same placeholders, producing a `String`.
- `panic!`, `assert!`, `assert_eq!`, `assert_ne!`, `unreachable!`.
- `vec![a, b, c]` and `vec![x; n]`.

**Not supported:** closures, iterators and `for` over anything but ranges, `impl Trait`, `dyn`, `async`, user-defined macros, operator overloading through traits, and `Drop`. Memory is never freed: programs are short-lived and the prelude uses a bump allocator.

## Prelude (`rxc/src/prelude.rs`)

| Name | Members |
|---|---|
| `Option<T>` | `Some`/`None`, `is_some`, `is_none`, `unwrap`, `unwrap_or`, `expect` |
| `Result<T, E>` | `Ok`/`Err`, `is_ok`, `is_err`, `unwrap`, `expect` |
| `Box<T>` | `Box::new`, `*b`; field and method access through the box |
| `Vec<T>` | `new`, `with_capacity`, `push`, `pop`, `len`, `is_empty`, `clear`, `insert`, `remove`, `swap`, `last`, `contains`* (*integer element types only*), indexing, slicing |
| `String` | `new`, `from`, `push`, `push_str`, `len`, `is_empty`, `as_str`, `as_bytes`, `clone` |
| `&str` | `len`, `is_empty`, `as_bytes`, `to_string`, `starts_with`, `eq` with `==` |
| integers | `abs`, `pow`, `min`, `max`, `wrapping_add`, `wrapping_sub`, `wrapping_mul`, `is_power_of_two` (where they exist in Rust) |
| `char` | `is_ascii_digit`, `is_ascii_alphabetic`, `is_ascii_whitespace`, `to_ascii_uppercase`, `to_ascii_lowercase` |
| `std::process::exit` | |

## Run-time model

- **Entry.** `_start` calls `main()` and then `exit(0)`. A panic prints `thread 'main' panicked at '<message>'` to standard error and exits with status 101.
- **Bounds checks.** Indexing out of bounds panics.
- **Calling convention.** Arguments are passed on the stack. Scalars are returned in `a0`; aggregates are returned through a hidden pointer. This is internal to `rxc` and not the ilp32 psABI.
- **Executables.** Text is linked at `0x10000`, followed by read-only data, data and bss (see [ABI.md](ABI.md)).
