//! Shared helpers for the Rux32 user programs.

#![no_std]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;

/// Splits arguments into option flags (`-abc` → a, b, c) and operands.
/// A lone `-` and everything after `--` are operands.
pub fn parse_flags(args: &[String]) -> (Vec<char>, Vec<String>) {
    let mut flags = Vec::new();
    let mut rest = Vec::new();
    let mut only_operands = false;
    for a in args.iter().skip(1) {
        if only_operands {
            rest.push(a.clone());
        } else if a == "--" {
            only_operands = true;
        } else if a.len() > 1
            && a.starts_with('-')
            && !a[1..].starts_with(|c: char| c.is_ascii_digit())
        {
            flags.extend(a[1..].chars());
        } else {
            rest.push(a.clone());
        }
    }
    (flags, rest)
}

/// Reads a file, or standard input for `-`.
pub fn read_input(path: &str) -> ulib::SysResult<Vec<u8>> {
    if path == "-" {
        ulib::io::read_to_end(ulib::io::STDIN)
    } else {
        ulib::fs::read(path)
    }
}
