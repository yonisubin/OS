//! rxc on Rux32: compile a Rux-Rust program into a Rux32 executable.
//!
//!   rxc hello.rs [-o hello]
//!
//! The same compiler as the host `rxc` (crates/rxc), built for Rux32.

#![no_std]
#![no_main]

use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut input = None;
    let mut output = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "-o" => {
                output = args.get(i + 1).cloned();
                i += 1;
            }
            "-h" | "--help" => {
                println!("usage: rxc main.rs [-o output]");
                return 0;
            }
            a => input = Some(String::from(a)),
        }
        i += 1;
    }
    let Some(input) = input else {
        eprintln!("usage: rxc main.rs [-o output]");
        return 2;
    };
    let src = match fs::read_to_string(&input) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("rxc: {input}: {e}");
            return 1;
        }
    };
    let dir = String::from(fs::dirname(&input));
    let mut loader = |rel: &str| -> Option<String> {
        fs::read_to_string(&fs::join(&dir, &format!("{rel}.rs"))).ok()
    };
    match rxc::compile(&input, &src, &mut loader) {
        Ok(elf) => {
            let out = output.unwrap_or_else(|| {
                let b = fs::basename(&input);
                String::from(b.strip_suffix(".rs").unwrap_or(b))
            });
            let f = match fs::File::open_with(
                &out,
                abi::fcntl::O_WRONLY | abi::fcntl::O_CREAT | abi::fcntl::O_TRUNC,
                0o755,
            ) {
                Ok(f) => f,
                Err(e) => {
                    eprintln!("rxc: {out}: {e}");
                    return 1;
                }
            };
            if let Err(e) = f.write_all(&elf) {
                eprintln!("rxc: {out}: {e}");
                return 1;
            }
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}
