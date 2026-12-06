//! script: record a terminal session.
//!
//! Usage: script [-q] [-a] [-c COMMAND] [FILE]
//!
//! Runs a shell (or COMMAND) in a new pseudo-terminal and copies
//! everything it prints to FILE (default `typescript`) as well as to the
//! screen. -a appends to FILE, -q leaves out the start and end lines.
#![no_std]
#![no_main]

use abi::poll::{PollFd, POLLIN};
use apps::sshutil;
#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;
use ulib::term;

#[no_mangle]
pub fn main() -> i32 {
    let (opts, rest) = match getopt(env::args(), "qac:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("script: {e}");
            return 1;
        }
    };
    let (mut quiet, mut append, mut cmd) = (false, false, None);
    for (o, v) in opts {
        match o {
            'q' => quiet = true,
            'a' => append = true,
            'c' => cmd = Some(v),
            _ => {}
        }
    }
    let path = rest
        .first()
        .cloned()
        .unwrap_or_else(|| String::from("typescript"));
    let file = if append {
        fs::File::append(&path)
    } else {
        fs::File::create(&path)
    };
    let file = match file {
        Ok(f) => f,
        Err(e) => {
            eprintln!("script: {path}: {e}");
            return 1;
        }
    };
    let m = match fs::File::open_with(
        "/dev/ptmx",
        abi::fcntl::O_RDWR | abi::fcntl::O_NONBLOCK | abi::fcntl::O_NOCTTY,
        0,
    ) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("script: /dev/ptmx: {e}");
            return 1;
        }
    };
    let mut n: u32 = 0;
    let _ = sys::ioctl(m.fd(), abi::ioctl::TIOCGPTN, &mut n as *mut u32 as usize);
    let (cols, rows) = term::size(0);
    let w = abi::termios::WinSize {
        rows: rows as u16,
        cols: cols as u16,
        xpixel: 0,
        ypixel: 0,
    };
    let _ = sys::ioctl(m.fd(), abi::ioctl::TIOCSWINSZ, &w as *const _ as usize);
    let slave = format!("/dev/pts/{n}");
    let start = format!("Script started, output log file is '{path}'.\n");
    if !quiet {
        print!("{start}");
        io::flush();
        let _ = file.write_all(start.as_bytes());
    }
    let pid = match sys::fork() {
        Ok(0) => {
            let _ = sys::setsid();
            let fd = match fs::File::open_with(&slave, abi::fcntl::O_RDWR, 0) {
                Ok(f) => f.into_raw(),
                Err(_) => sys::exit(126),
            };
            let _ = sys::ioctl(fd, abi::ioctl::TIOCSCTTY, 0);
            for i in 0..3 {
                let _ = sys::dup2(fd, i);
            }
            let shell = env::var("SHELL").unwrap_or("/bin/sh");
            let e = match &cmd {
                Some(c) => process::exec(shell, &["sh", "-c", c]),
                None => process::exec(shell, &["sh"]),
            };
            eprintln!("script: {shell}: {e}");
            sys::exit(127);
        }
        Ok(p) => p,
        Err(e) => {
            eprintln!("script: fork: {e}");
            return 1;
        }
    };
    let raw = if term::is_tty(0) {
        term::RawMode::enable(0, false).ok()
    } else {
        None
    };
    let mut buf = vec![0u8; 4096];
    let mut stdin_open = true;
    let status = loop {
        let mut fds = vec![PollFd {
            fd: m.fd(),
            events: POLLIN,
            revents: 0,
        }];
        if stdin_open {
            fds.push(PollFd {
                fd: 0,
                events: POLLIN,
                revents: 0,
            });
        }
        let _ = sys::poll(&mut fds, 50);
        while let Ok(k) = sys::read(m.fd(), &mut buf) {
            if k == 0 {
                break;
            }
            let _ = sshutil::write_fd(1, &buf[..k]);
            let _ = file.write_all(&buf[..k]);
        }
        if fds.len() > 1 && fds[1].revents != 0 {
            match sys::read(0, &mut buf) {
                Ok(0) | Err(_) => {
                    stdin_open = false;
                    let _ = sshutil::write_fd(m.fd(), &[4]);
                }
                Ok(k) => {
                    let _ = sshutil::write_fd(m.fd(), &buf[..k]);
                }
            }
        }
        if let Ok((p, st)) = sys::wait4(pid as i32, abi::wait::WNOHANG) {
            if p == pid {
                while let Ok(k) = sys::read(m.fd(), &mut buf) {
                    if k == 0 {
                        break;
                    }
                    let _ = sshutil::write_fd(1, &buf[..k]);
                    let _ = file.write_all(&buf[..k]);
                }
                break st;
            }
        }
    };
    drop(raw);
    if !quiet {
        let done = format!("Script done, output log file is '{path}'.\n");
        print!("{done}");
        let _ = file.write_all(done.as_bytes());
    }
    process::status_code(status)
}
