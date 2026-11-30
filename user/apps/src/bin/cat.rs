//! cat: concatenate files to standard output.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let (_, mut files) = parse_flags(env::args());
    if files.is_empty() {
        files.push(String::from("-"));
    }
    let mut st = 0;
    for f in &files {
        let fd = if f == "-" {
            0
        } else {
            match fs::File::open(f) {
                Ok(file) => file.into_raw(),
                Err(e) => {
                    eprintln!("cat: {f}: {e}");
                    st = 1;
                    continue;
                }
            }
        };
        let mut buf = [0u8; 4096];
        loop {
            match sys::read(fd, &mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if io::write_all(1, &buf[..n]).is_err() {
                        return 1;
                    }
                }
                Err(Errno(abi::errno::EINTR)) => continue,
                Err(e) => {
                    eprintln!("cat: {f}: {e}");
                    st = 1;
                    break;
                }
            }
        }
        if fd != 0 {
            let _ = sys::close(fd);
        }
    }
    st
}
