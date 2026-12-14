//! mapwrite: write text into a file through a shared memory mapping.
//!
//! `mapwrite [-s] FILE OFFSET TEXT` maps FILE shared and copies TEXT to
//! OFFSET (which must lie inside the file). The change reaches the disk
//! like any write through a mapping: on exit, `sync` or the kernel's
//! periodic flush; `-s` calls `msync` first.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    use abi::mman::*;
    let mut args: Vec<String> = env::args().iter().skip(1).cloned().collect();
    let sync = args.first().is_some_and(|a| a == "-s");
    if sync {
        args.remove(0);
    }
    let [file, off, text] = &args[..] else {
        eprintln!("usage: mapwrite [-s] FILE OFFSET TEXT");
        return 2;
    };
    let Ok(off) = off.parse::<usize>() else {
        eprintln!("mapwrite: bad offset {off}");
        return 2;
    };
    let f = match fs::File::open_with(file, abi::fcntl::O_RDWR, 0) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("mapwrite: {file}: {e}");
            return 1;
        }
    };
    let size = f.stat().map(|s| s.size as usize).unwrap_or(0);
    if off + text.len() > size {
        eprintln!("mapwrite: {file}: the text must fit in the file ({size} bytes)");
        return 1;
    }
    let len = size.div_ceil(4096) * 4096;
    let m = match sys::mmap(0, len, PROT_READ | PROT_WRITE, MAP_SHARED, f.fd(), 0) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("mapwrite: mmap: {e}");
            return 1;
        }
    };
    // SAFETY: the text fits inside the mapped file.
    unsafe { core::ptr::copy_nonoverlapping(text.as_ptr(), (m + off) as *mut u8, text.len()) };
    if sync {
        if let Err(e) = sys::msync(m, len, MS_SYNC) {
            eprintln!("mapwrite: msync: {e}");
            return 1;
        }
    }
    0
}
