//! Rux32 user-space runtime library.
//!
//! Programs are `#![no_std]`/`#![no_main]` binaries that define
//! `#[no_mangle] pub fn main() -> i32` and use this crate for everything
//! else: start-up, heap, I/O, files, processes, signals.

#![no_std]

extern crate alloc;

pub mod dns;
pub mod env;
pub mod fb;
pub mod fs;
pub mod heap;
pub mod input;
pub mod io;
pub mod net;
pub mod process;
pub mod rand;
pub mod shm;
pub mod signal;
pub mod sync;
pub mod sys;
pub mod term;
pub mod thread;
pub mod time;

pub use sys::{Errno, SysResult};

/// Commonly used items.
pub mod prelude {
    pub use crate::sys::{Errno, SysResult};
    pub use crate::{env, fs, io, process, sys};
    pub use crate::{eprint, eprintln, print, println};
    pub use alloc::borrow::ToOwned;
    pub use alloc::boxed::Box;
    pub use alloc::format;
    pub use alloc::string::{String, ToString};
    pub use alloc::vec;
    pub use alloc::vec::Vec;
}

core::arch::global_asm!(
    r#"
    .section .text.entry
    .globl _start
_start:
    .option push
    .option norelax
    la      gp, __global_pointer$
    .option pop
    mv      a0, sp
    mv      fp, zero
    call    __ulib_start
1:
    j       1b
    "#
);

extern "Rust" {
    fn main() -> i32;
}

#[no_mangle]
extern "C" fn __ulib_start(sp: *const usize) -> ! {
    // SAFETY: the kernel sets up argc/argv/envp at `sp` per the SysV ABI.
    unsafe { env::init(sp) };
    // SAFETY: every program defines `main` (see crate docs).
    let code = unsafe { main() };
    io::flush();
    sys::exit(code)
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    eprintln!("{}: panic: {}", env::program_name(), info);
    sys::exit(101)
}
