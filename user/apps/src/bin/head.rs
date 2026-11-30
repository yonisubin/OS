//! head: output the first lines of files.
#![no_std]
#![no_main]

use ulib::prelude::*;

/// Copies the first `n` lines of `fd` to standard output, reading only as
/// much input as needed.
fn head(fd: i32, n: usize) -> SysResult<()> {
    let mut left = n;
    let mut buf = [0u8; 4096];
    while left > 0 {
        let got = match sys::read(fd, &mut buf) {
            Ok(0) => break,
            Ok(g) => g,
            Err(Errno(abi::errno::EINTR)) => continue,
            Err(e) => return Err(e),
        };
        let mut end = got;
        for (i, &b) in buf[..got].iter().enumerate() {
            if b == b'\n' {
                left -= 1;
                if left == 0 {
                    end = i + 1;
                    break;
                }
            }
        }
        io::write_all(1, &buf[..end])?;
    }
    Ok(())
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut n = 10usize;
    let mut files = Vec::new();
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        if a == "-n" && i + 1 < args.len() {
            n = args[i + 1].parse().unwrap_or(10);
            i += 1;
        } else if let Some(v) = a
            .strip_prefix('-')
            .filter(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()))
        {
            n = v.parse().unwrap_or(10);
        } else {
            files.push(a.clone());
        }
        i += 1;
    }
    if files.is_empty() {
        files.push(String::from("-"));
    }
    let mut st = 0;
    for f in &files {
        let r = if f == "-" {
            head(0, n)
        } else {
            match fs::File::open(f) {
                Ok(file) => head(file.fd(), n),
                Err(e) => Err(e),
            }
        };
        if let Err(e) = r {
            eprintln!("head: {f}: {e}");
            st = 1;
        }
    }
    st
}
