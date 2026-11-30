//! touch: create files or update their timestamps.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let (_, files) = parse_flags(env::args());
    let mut st = 0;
    for f in &files {
        let r = fs::File::open_with(f, abi::fcntl::O_WRONLY | abi::fcntl::O_CREAT, 0o644);
        match r {
            Ok(file) => {
                // Writing nothing at the end refreshes the modification time
                // on file systems that track it.
                let _ = file.seek(0, abi::fcntl::SEEK_END);
                let _ = file.write_all(&[]);
            }
            Err(e) => {
                eprintln!("touch: {f}: {e}");
                st = 1;
            }
        }
    }
    st
}
