//! selftest: in-guest system test suite (run by `init test`, by the web
//! page's "Run self-test" button, or by hand). Prints one line per test and
//! exits non-zero if any failed.

#![no_std]
#![no_main]

extern crate alloc;

use abi::signal::*;
use core::sync::atomic::{AtomicU32, Ordering};
use ulib::prelude::*;
use ulib::signal::{self as sig, Handler};

type Test = (&'static str, fn() -> Result<(), String>);

fn check(cond: bool, what: &str) -> Result<(), String> {
    if cond {
        Ok(())
    } else {
        Err(String::from(what))
    }
}

fn err<T>(r: SysResult<T>, what: &str) -> Result<T, String> {
    r.map_err(|e| format!("{what}: {e}"))
}

const DIR: &str = "/tmp/selftest";

fn files() -> Result<(), String> {
    let p = format!("{DIR}/f");
    err(fs::write(&p, b"hello world"), "write")?;
    check(err(fs::read(&p), "read")? == b"hello world", "content")?;
    let f = err(fs::File::open_with(&p, abi::fcntl::O_RDWR, 0), "open")?;
    err(f.seek(6, abi::fcntl::SEEK_SET), "seek")?;
    err(f.write_all(b"rux32"), "overwrite")?;
    drop(f);
    check(err(fs::read(&p), "reread")? == b"hello rux32", "seek+write")?;
    err(fs::rename(&p, &format!("{DIR}/g")), "rename")?;
    check(!fs::exists(&p), "old name gone")?;
    err(fs::symlink("g", &format!("{DIR}/l")), "symlink")?;
    check(
        err(fs::read(&format!("{DIR}/l")), "read via symlink")? == b"hello rux32",
        "symlink",
    )?;
    err(fs::remove_file(&format!("{DIR}/l")), "unlink")?;
    err(fs::remove_file(&format!("{DIR}/g")), "unlink")?;
    check(
        fs::remove_file(&format!("{DIR}/g")) == Err(Errno(abi::errno::ENOENT)),
        "ENOENT",
    )
}

fn directories() -> Result<(), String> {
    let d = format!("{DIR}/d");
    err(fs::mkdir(&d, 0o755), "mkdir")?;
    for i in 0..50 {
        err(fs::write(&format!("{d}/{i}"), b"x"), "create")?;
    }
    let n = err(fs::read_dir(&d), "readdir")?.len();
    check(n == 52, "readdir count")?;
    check(
        fs::remove_dir(&d) == Err(Errno(abi::errno::ENOTEMPTY)),
        "ENOTEMPTY",
    )?;
    for i in 0..50 {
        err(fs::remove_file(&format!("{d}/{i}")), "remove")?;
    }
    err(fs::remove_dir(&d), "rmdir")
}

fn pipes() -> Result<(), String> {
    let [r, w] = err(sys::pipe(), "pipe")?;
    match err(sys::fork(), "fork")? {
        0 => {
            let _ = sys::close(r);
            let data = vec![7u8; 200_000];
            let ok = io::write_all(w, &data).is_ok();
            process::exit(if ok { 0 } else { 1 });
        }
        pid => {
            let _ = sys::close(w);
            let got = err(io::read_to_end(r), "read")?;
            let _ = sys::close(r);
            let st = err(process::wait(pid), "wait")?;
            check(
                got.len() == 200_000 && got.iter().all(|&b| b == 7),
                "pipe data",
            )?;
            check(st == 0, "writer status")
        }
    }
}

fn poll_pipe() -> Result<(), String> {
    use abi::poll::*;
    let [r, w] = err(sys::pipe(), "pipe")?;
    let mut p = [PollFd {
        fd: r,
        events: POLLIN,
        revents: 0,
    }];
    // Nothing to read yet: a 30 ms timeout must expire.
    let t0 = rux_ms();
    check(err(sys::poll(&mut p, 30), "poll")? == 0, "poll timeout")?;
    check(rux_ms() - t0 >= 25, "poll waited")?;
    match err(sys::fork(), "fork")? {
        0 => {
            let ts = abi::Timespec {
                sec: 0,
                nsec: 50_000_000,
            };
            let _ = sys::nanosleep(&ts);
            let _ = sys::write(w, b"x");
            process::exit(0);
        }
        pid => {
            // Blocks until the child writes.
            check(err(sys::poll(&mut p, -1), "poll")? == 1, "poll ready")?;
            check(p[0].revents & POLLIN != 0, "POLLIN")?;
            let _ = sys::close(w);
            err(process::wait(pid), "wait")?;
            let mut b = [0u8; 4];
            check(err(sys::read(r, &mut b), "read")? == 1, "read")?;
            // Writer gone: hang-up is reported.
            err(sys::poll(&mut p, 0), "poll")?;
            check(p[0].revents & POLLHUP != 0, "POLLHUP")?;
            let _ = sys::close(r);
            Ok(())
        }
    }
}

fn rux_ms() -> i64 {
    let t = sys::clock_gettime(abi::clock::MONOTONIC).unwrap_or_default();
    t.sec * 1000 + t.nsec / 1_000_000
}

fn system_info() -> Result<(), String> {
    let mut a = [0u8; 32];
    let mut b = [0u8; 32];
    err(sys::getrandom(&mut a), "getrandom")?;
    err(sys::getrandom(&mut b), "getrandom")?;
    check(a != b && a != [0; 32], "random bytes differ")?;
    let p = format!("{DIR}/t");
    err(fs::write(&p, b"t"), "create")?;
    err(
        sys::utimensat(abi::fcntl::AT_FDCWD, &fs::cstr(&p), Some(1_000_000)),
        "utimensat",
    )?;
    check(err(fs::stat(&p), "stat")?.mtime == 1_000_000, "mtime set")?;
    err(fs::remove_file(&p), "unlink")?;
    for f in [
        "/proc/stat",
        "/proc/loadavg",
        "/proc/meminfo",
        "/proc/self/cmdline",
    ] {
        check(!err(fs::read(f), f)?.is_empty(), f)?;
    }
    check(
        err(fs::read_dir("/proc/self/fd"), "fd dir")?.len() >= 3,
        "fd entries",
    )?;
    check(
        err(sys::syslog_read(false), "syslog")?.len() > 10,
        "kernel log",
    )?;
    let lim = err(sys::getrlimit(abi::rlimit::NOFILE), "getrlimit")?;
    check(lim.cur == 256, "NOFILE limit")?;
    Ok(())
}

/// Runs every /usr/share/tests/sh/NAME.sh and compares its output with
/// NAME.out.
fn shell_scripts() -> Result<(), String> {
    const D: &str = "/usr/share/tests/sh";
    let mut names: Vec<String> = err(fs::read_dir(D), D)?
        .into_iter()
        .filter_map(|e| e.name.strip_suffix(".sh").map(String::from))
        .collect();
    names.sort();
    check(!names.is_empty(), "no shell tests found")?;
    for n in names {
        let script = format!("{D}/{n}.sh");
        let want = err(
            fs::read_to_string(&format!("{D}/{n}.out")),
            "expected output",
        )?;
        let [r, w] = err(sys::pipe(), "pipe")?;
        let pid = match err(sys::fork(), "fork")? {
            0 => {
                let _ = sys::close(r);
                let _ = sys::dup2(w, 1);
                let _ = sys::dup2(w, 2);
                let _ = sys::close(w);
                let e = process::exec("/bin/sh", &["sh", &script]);
                eprintln!("exec sh: {e}");
                process::exit(127);
            }
            pid => pid,
        };
        let _ = sys::close(w);
        let got = String::from_utf8_lossy(&err(io::read_to_end(r), "read")?).into_owned();
        let _ = sys::close(r);
        err(process::wait(pid), "wait")?;
        if got != want {
            let gl: Vec<&str> = got.lines().collect();
            let wl: Vec<&str> = want.lines().collect();
            let i = (0..gl.len().max(wl.len()))
                .find(|&i| gl.get(i) != wl.get(i))
                .unwrap_or(0);
            return Err(format!(
                "{n}.sh line {}: got {:?}, want {:?}",
                i + 1,
                gl.get(i).unwrap_or(&"<end>"),
                wl.get(i).unwrap_or(&"<end>")
            ));
        }
    }
    Ok(())
}

fn inet_loopback() -> Result<(), String> {
    use abi::net::*;
    use ulib::net::{self as net, Addr};
    let lo = [127, 0, 0, 1];
    // UDP: two sockets on loopback, addresses reported both ways.
    let a = err(net::socket(AF_INET, SOCK_DGRAM, 0), "udp socket")?;
    let b = err(net::socket(AF_INET, SOCK_DGRAM, 0), "udp socket")?;
    err(net::bind(a, &Addr::Inet(lo, 0)), "udp bind")?;
    let Ok(Addr::Inet(_, pa)) = net::local_addr(a) else {
        return Err(String::from("udp getsockname"));
    };
    check(pa != 0, "ephemeral port")?;
    err(
        net::send_to(b, b"datagram", Some(&Addr::Inet(lo, pa)), 0),
        "udp send",
    )?;
    let mut buf = [0u8; 64];
    err(net::set_recv_timeout(a, 2000), "SO_RCVTIMEO")?;
    let (n, from) = err(net::recv_from(a, &mut buf, 0), "udp recv")?;
    check(&buf[..n] == b"datagram", "udp payload")?;
    check(
        matches!(from, Some(Addr::Inet(ip, p)) if ip == lo && p != 0),
        "udp source",
    )?;
    // A datagram to a closed port gets ECONNREFUSED on a connected socket.
    let c = err(net::socket(AF_INET, SOCK_DGRAM, 0), "udp socket")?;
    err(net::connect(c, &Addr::Inet(lo, 9)), "udp connect")?;
    let _ = net::send_to(c, b"x", None, 0);
    err(net::set_recv_timeout(c, 2000), "SO_RCVTIMEO")?;
    check(
        net::recv_from(c, &mut buf, 0).err() == Some(Errno(abi::errno::ECONNREFUSED)),
        "udp ECONNREFUSED",
    )?;
    for fd in [a, b, c] {
        let _ = sys::close(fd);
    }
    // TCP: connection refused, then a server and a client in two processes
    // moving 256 KiB each way.
    check(
        net::Stream::connect(&Addr::Inet(lo, 1)).err() == Some(Errno(abi::errno::ECONNREFUSED)),
        "tcp ECONNREFUSED",
    )?;
    let lst = err(net::Listener::bind(&Addr::Inet(lo, 0)), "tcp listen")?;
    let Ok(Addr::Inet(_, port)) = net::local_addr(lst.0) else {
        return Err(String::from("tcp getsockname"));
    };
    const LEN: usize = 256 * 1024;
    let pattern = |i: usize| (i * 7 + i / 251) as u8;
    let pid = match err(sys::fork(), "fork")? {
        0 => {
            let ok = (|| -> SysResult<bool> {
                let s = net::Stream::connect(&Addr::Inet(lo, port))?;
                let data: Vec<u8> = (0..LEN).map(pattern).collect();
                s.write_all(&data)?;
                net::shutdown(s.0, SHUT_WR)?;
                let back = s.read_to_end()?;
                Ok(back.len() == LEN && back.iter().enumerate().all(|(i, &b)| b == !pattern(i)))
            })();
            process::exit(if ok == Ok(true) { 0 } else { 1 });
        }
        pid => pid,
    };
    let (conn, peer) = err(lst.accept(), "accept")?;
    check(
        matches!(peer, Some(Addr::Inet(ip, _)) if ip == lo),
        "peer address",
    )?;
    let data = err(conn.read_to_end(), "tcp read")?;
    check(data.len() == LEN, "tcp length")?;
    check(
        data.iter().enumerate().all(|(i, &b)| b == pattern(i)),
        "tcp data",
    )?;
    let inv: Vec<u8> = data.iter().map(|b| !b).collect();
    err(conn.write_all(&inv), "tcp write")?;
    drop(conn);
    let st = err(process::wait(pid), "wait")?;
    check(st == 0, "tcp client")?;
    Ok(())
}

/// A DNS reply to query `q` with one A record (or the truncated bit).
fn dns_reply(q: &[u8], ip: [u8; 4], truncated: bool) -> Vec<u8> {
    let mut r = q.to_vec();
    r[2] = 0x81 | if truncated { 0x02 } else { 0 };
    r[3] = 0x80;
    if !truncated {
        r[7] = 1;
        r.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
        r.extend_from_slice(&ip);
    }
    r
}

fn dns_resolver() -> Result<(), String> {
    use abi::net::*;
    use ulib::dns;
    use ulib::net::{self as net, Addr};
    let lo = [127, 0, 0, 1];
    let udp = err(net::socket(AF_INET, SOCK_DGRAM, 0), "socket")?;
    err(net::bind(udp, &Addr::Inet(lo, 5353)), "bind udp")?;
    let tcp = err(net::Listener::bind(&Addr::Inet(lo, 5353)), "bind tcp")?;
    // The server: "big.test" is truncated over UDP and answered over TCP.
    let pid = match err(sys::fork(), "fork")? {
        0 => {
            let mut buf = [0u8; 512];
            for _ in 0..2 {
                let Ok((n, Some(from))) = net::recv_from(udp, &mut buf, 0) else {
                    process::exit(1);
                };
                let big = buf[..n].windows(3).any(|w| w == b"big");
                let r = dns_reply(&buf[..n], [10, 1, 2, 3], big);
                let _ = net::send_to(udp, &r, Some(&from), 0);
            }
            let Ok((c, _)) = tcp.accept() else {
                process::exit(1);
            };
            let mut got = Vec::new();
            while got.len() < 2 || got.len() < 2 + u16::from_be_bytes([got[0], got[1]]) as usize {
                match c.read(&mut buf) {
                    Ok(0) | Err(_) => process::exit(1),
                    Ok(n) => got.extend_from_slice(&buf[..n]),
                }
            }
            let r = dns_reply(&got[2..], [10, 4, 5, 6], false);
            let mut m = (r.len() as u16).to_be_bytes().to_vec();
            m.extend_from_slice(&r);
            let _ = c.write_all(&m);
            process::exit(0);
        }
        pid => pid,
    };
    let _ = sys::close(udp);
    drop(tcp);
    let server = Addr::Inet(lo, 5353);
    let a = err(
        dns::query(server.clone(), "small.test", dns::TYPE_A),
        "udp query",
    )?;
    check(
        a.answers.first().map(|r| &r.data) == Some(&dns::Data::A([10, 1, 2, 3])),
        "udp answer",
    )?;
    let a = err(dns::query(server, "big.test", dns::TYPE_A), "tcp fallback")?;
    check(
        a.answers.first().map(|r| &r.data) == Some(&dns::Data::A([10, 4, 5, 6])),
        "tcp answer",
    )?;
    check(err(process::wait(pid), "wait")? == 0, "dns server")?;
    Ok(())
}

fn unix_sockets() -> Result<(), String> {
    use abi::net::*;
    use ulib::net::{self as net, Addr};
    // socketpair: echo through a child.
    let [a, b] = err(net::socketpair(AF_UNIX, SOCK_STREAM), "socketpair")?;
    match err(sys::fork(), "fork")? {
        0 => {
            let _ = sys::close(a);
            let mut buf = [0u8; 64];
            let n = sys::read(b, &mut buf).unwrap_or(0);
            let _ = io::write_all(b, &buf[..n]);
            process::exit(0);
        }
        pid => {
            let _ = sys::close(b);
            err(io::write_all(a, b"ping"), "write")?;
            let mut buf = [0u8; 8];
            let n = err(sys::read(a, &mut buf), "read")?;
            check(&buf[..n] == b"ping", "socketpair echo")?;
            let _ = sys::close(a);
            err(process::wait(pid), "wait")?;
        }
    }
    // A server on a path, a client connecting to it, poll on accept.
    let path = format!("{DIR}/sock");
    let addr = Addr::Unix(path.clone());
    let lst = err(net::Listener::bind(&addr), "bind")?;
    check(
        fs::stat(&path).is_ok_and(|s| s.mode & abi::mode::S_IFMT == abi::mode::S_IFSOCK),
        "socket node",
    )?;
    check(
        net::Listener::bind(&addr).err() == Some(Errno(abi::errno::EADDRINUSE)),
        "EADDRINUSE",
    )?;
    let pid = match err(sys::fork(), "fork")? {
        0 => {
            let ok = (|| -> SysResult<()> {
                let s = net::Stream::connect(&addr)?;
                s.write_all(b"hello from client")?;
                let _ = net::shutdown(s.0, SHUT_WR);
                let reply = s.read_to_end()?;
                if reply == b"HELLO FROM CLIENT" {
                    Ok(())
                } else {
                    Err(Errno(abi::errno::EIO))
                }
            })()
            .is_ok();
            process::exit(if ok { 0 } else { 1 });
        }
        pid => pid,
    };
    let mut p = [abi::poll::PollFd {
        fd: lst.0,
        events: abi::poll::POLLIN,
        revents: 0,
    }];
    check(
        err(sys::poll(&mut p, 5000), "poll")? == 1,
        "poll on listener",
    )?;
    let (conn, _) = err(lst.accept(), "accept")?;
    let msg = err(conn.read_to_end(), "read")?;
    check(msg == b"hello from client", "server read")?;
    err(conn.write_all(&msg.to_ascii_uppercase()), "write")?;
    drop(conn);
    let st = err(process::wait(pid), "wait")?;
    check(st == 0, "client status")?;
    drop(lst);
    err(fs::remove_file(&path), "unlink socket")?;
    // Datagrams with addresses, and passing a file descriptor.
    let d1 = err(net::socket(AF_UNIX, SOCK_DGRAM, 0), "socket")?;
    let d2 = err(net::socket(AF_UNIX, SOCK_DGRAM, 0), "socket")?;
    err(
        net::bind(d1, &Addr::Unix(String::from("@selftest-d1"))),
        "bind abstract",
    )?;
    err(
        net::bind(d2, &Addr::Unix(String::from("@selftest-d2"))),
        "bind abstract",
    )?;
    err(
        net::send_to(
            d2,
            b"dgram",
            Some(&Addr::Unix(String::from("@selftest-d1"))),
            0,
        ),
        "sendto",
    )?;
    let mut buf = [0u8; 16];
    let (n, from) = err(net::recv_from(d1, &mut buf, 0), "recvfrom")?;
    check(
        &buf[..n] == b"dgram" && from == Some(Addr::Unix(String::from("@selftest-d2"))),
        "datagram and sender",
    )?;
    let [x, y] = err(net::socketpair(AF_UNIX, SOCK_STREAM), "socketpair")?;
    let fp = format!("{DIR}/passed");
    err(fs::write(&fp, b"via SCM_RIGHTS"), "create")?;
    let f = err(fs::File::open(&fp), "open")?;
    err(net::send_fds(x, b"f", &[f.fd()]), "sendmsg")?;
    drop(f);
    let (n, fds) = err(net::recv_fds(y, &mut buf, 4), "recvmsg")?;
    check(n == 1 && fds.len() == 1, "received a descriptor")?;
    let got = err(io::read_to_end(fds[0]), "read passed fd")?;
    check(got == b"via SCM_RIGHTS", "passed file contents")?;
    for fd in [d1, d2, x, y, fds[0]] {
        let _ = sys::close(fd);
    }
    err(fs::remove_file(&fp), "unlink")?;
    Ok(())
}

fn broken_pipe() -> Result<(), String> {
    let [r, w] = err(sys::pipe(), "pipe")?;
    let _ = sys::close(r);
    let _ = sig::signal(SIGPIPE, Handler::Ignore);
    let res = sys::write(w, b"x");
    let _ = sig::signal(SIGPIPE, Handler::Default);
    let _ = sys::close(w);
    check(res == Err(Errno(abi::errno::EPIPE)), "EPIPE")
}

static GOT: AtomicU32 = AtomicU32::new(0);

extern "C" fn on_usr1(s: u32) {
    GOT.store(s, Ordering::SeqCst);
}

fn signal_handlers() -> Result<(), String> {
    err(sig::signal(SIGUSR1, Handler::Func(on_usr1)), "sigaction")?;
    err(sys::kill(sys::getpid() as i32, SIGUSR1), "kill")?;
    check(GOT.load(Ordering::SeqCst) == SIGUSR1, "handler ran")?;
    // A blocked signal stays pending until unblocked.
    GOT.store(0, Ordering::SeqCst);
    err(sig::block(sig::bit(SIGUSR1)), "block")?;
    err(sys::kill(sys::getpid() as i32, SIGUSR1), "kill")?;
    check(GOT.load(Ordering::SeqCst) == 0, "blocked")?;
    err(sig::unblock(sig::bit(SIGUSR1)), "unblock")?;
    check(
        GOT.load(Ordering::SeqCst) == SIGUSR1,
        "delivered after unblock",
    )?;
    err(sig::signal(SIGUSR1, Handler::Default), "reset")
}

fn segfault_kills_child() -> Result<(), String> {
    match err(sys::fork(), "fork")? {
        0 => {
            // SAFETY: deliberately faulting write.
            unsafe { core::ptr::write_volatile(8 as *mut u32, 1) };
            process::exit(0);
        }
        pid => {
            let st = err(process::wait(pid), "wait")?;
            check(
                abi::wait::if_signaled(st) && abi::wait::term_sig(st) == SIGSEGV,
                "SIGSEGV",
            )
        }
    }
}

fn memory_mapping() -> Result<(), String> {
    use abi::mman::*;
    let len = 64 * 1024;
    let a = err(
        sys::mmap(
            0,
            len,
            PROT_READ | PROT_WRITE,
            MAP_PRIVATE | MAP_ANONYMOUS,
            -1,
            0,
        ),
        "mmap",
    )?;
    // SAFETY: freshly mapped, zero-filled region of `len` bytes.
    let s = unsafe { core::slice::from_raw_parts_mut(a as *mut u8, len) };
    check(s.iter().all(|&b| b == 0), "zero fill")?;
    s.fill(0x42);
    check(s[len - 1] == 0x42, "write")?;
    // Read-only after mprotect: a child writing to it must die.
    err(sys::mprotect(a, len, PROT_READ), "mprotect")?;
    match err(sys::fork(), "fork")? {
        0 => {
            // SAFETY: deliberately faulting write.
            unsafe { core::ptr::write_volatile(a as *mut u8, 1) };
            process::exit(0);
        }
        pid => {
            let st = err(process::wait(pid), "wait")?;
            check(
                abi::wait::if_signaled(st),
                "write to read-only mapping faults",
            )?;
        }
    }
    err(sys::munmap(a, len), "munmap")?;
    // File mapping.
    let p = format!("{DIR}/m");
    err(fs::write(&p, b"mapped file"), "write")?;
    let f = err(fs::File::open(&p), "open")?;
    let m = err(
        sys::mmap(0, 4096, PROT_READ, MAP_PRIVATE, f.fd(), 0),
        "mmap file",
    )?;
    // SAFETY: mapping of at least 11 bytes.
    let v = unsafe { core::slice::from_raw_parts(m as *const u8, 11) };
    check(v == b"mapped file", "file mapping content")?;
    err(sys::munmap(m, 4096), "munmap")?;
    err(fs::remove_file(&p), "unlink")
}

static MAPPED: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

fn shared_file_mapping() -> Result<(), String> {
    use abi::fcntl::*;
    use abi::mman::*;
    let p = format!("{DIR}/shared");
    let mut content = vec![b'.'; 3 * 4096];
    content[..5].copy_from_slice(b"start");
    err(fs::write(&p, &content), "write")?;
    let f = err(fs::File::open_with(&p, O_RDWR, 0), "open")?;
    let len = 3 * 4096;
    let rw = PROT_READ | PROT_WRITE;
    let m = err(sys::mmap(0, len, rw, MAP_SHARED, f.fd(), 0), "mmap shared")?;
    // SAFETY: a mapping of `len` bytes.
    let v = unsafe { core::slice::from_raw_parts_mut(m as *mut u8, len) };
    check(&v[..5] == b"start", "shared mapping content")?;
    // Another process maps the file and writes through its mapping.
    let st = in_child(|| {
        let Ok(f) = fs::File::open_with("/tmp/selftest/shared", O_RDWR, 0) else {
            return 1;
        };
        let rw = PROT_READ | PROT_WRITE;
        let Ok(m) = sys::mmap(0, 4096, rw, MAP_SHARED, f.fd(), 0) else {
            return 2;
        };
        // SAFETY: a mapping of one page.
        unsafe { core::ptr::copy_nonoverlapping(b"child".as_ptr(), m as *mut u8, 5) };
        if sys::msync(m, 4096, MS_SYNC).is_err() {
            return 3;
        }
        0
    })?;
    check(process::status_code(st) == 0, "child writes its mapping")?;
    check(&v[..5] == b"child", "write seen in the other mapping")?;
    check(
        err(fs::read(&p), "read")?.starts_with(b"child"),
        "write seen by read",
    )?;
    // Writes through the mapping are seen by read at once, and write()
    // is seen by the mapping.
    v[4096..4102].copy_from_slice(b"parent");
    let g = err(fs::File::open(&p), "open")?;
    err(g.seek(4096, abi::fcntl::SEEK_SET), "seek")?;
    let mut b6 = [0u8; 6];
    err(g.read(&mut b6), "read")?;
    check(&b6 == b"parent", "mapping seen by read")?;
    err(f.seek(8192, abi::fcntl::SEEK_SET), "seek")?;
    err(f.write_all(b"WRITE"), "write")?;
    check(&v[8192..8197] == b"WRITE", "write seen by the mapping")?;
    // A private mapping keeps its changes to itself.
    let pm = err(
        sys::mmap(0, 4096, rw, MAP_PRIVATE, f.fd(), 0),
        "mmap private",
    )?;
    // SAFETY: a mapping of one page.
    let pv = unsafe { core::slice::from_raw_parts_mut(pm as *mut u8, 4096) };
    check(&pv[..5] == b"child", "private mapping content")?;
    pv[..7].copy_from_slice(b"private");
    check(&v[..5] == b"child", "private write not shared")?;
    err(sys::munmap(pm, 4096), "munmap")?;
    // Unmapping writes the file; reading it afresh shows the changes.
    err(sys::msync(m, len, MS_SYNC), "msync")?;
    let data = err(fs::read(&p), "read")?;
    check(
        data.starts_with(b"child") && &data[4096..4102] == b"parent",
        "file after msync",
    )?;
    // Past the end of a truncated file: SIGBUS. (Pages already mapped
    // stay mapped, so this uses a new mapping.)
    err(sys::munmap(m, len), "munmap")?;
    err(sys::ftruncate(f.fd(), 4096), "ftruncate")?;
    let m = err(sys::mmap(0, len, rw, MAP_SHARED, f.fd(), 0), "mmap shared")?;
    MAPPED.store(m, Ordering::SeqCst);
    let st = in_child(|| {
        let a = MAPPED.load(Ordering::SeqCst) + 4096;
        // SAFETY: deliberately touching a page past the end of the file.
        unsafe { core::ptr::read_volatile(a as *const u8) as i32 }
    })?;
    check(
        abi::wait::if_signaled(st) && abi::wait::term_sig(st) == SIGBUS,
        "SIGBUS past the end",
    )?;
    err(sys::munmap(m, len), "munmap")?;
    // MADV_DONTNEED gives anonymous memory back as zeros.
    let a = err(
        sys::mmap(0, 8192, rw, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0),
        "mmap",
    )?;
    // SAFETY: a mapping of two pages.
    let av = unsafe { core::slice::from_raw_parts_mut(a as *mut u8, 8192) };
    av.fill(0x55);
    err(sys::madvise(a, 8192, MADV_DONTNEED), "madvise")?;
    check(av.iter().all(|&b| b == 0), "DONTNEED zeroes")?;
    err(sys::munmap(a, 8192), "munmap")?;
    drop((f, g));
    err(fs::remove_file(&p), "unlink")
}

fn permissions() -> Result<(), String> {
    let p = format!("{DIR}/secret");
    err(fs::write(&p, b"root only"), "write")?;
    err(fs::chmod(&p, 0o600), "chmod")?;
    match err(sys::fork(), "fork")? {
        0 => {
            let _ = sys::setgid(1000);
            let _ = sys::setuid(1000);
            let denied = fs::read(&p) == Err(Errno(abi::errno::EACCES));
            let passwd = matches!(
                fs::File::open_with("/etc/passwd", abi::fcntl::O_WRONLY, 0),
                Err(Errno(abi::errno::EACCES))
            );
            let no_root = sys::setuid(0) == Err(Errno(abi::errno::EPERM));
            process::exit(if denied && passwd && no_root { 0 } else { 1 });
        }
        pid => {
            let st = err(process::wait(pid), "wait")?;
            err(fs::remove_file(&p), "unlink")?;
            check(st == 0, "unprivileged access denied")
        }
    }
}

fn time_and_sleep() -> Result<(), String> {
    let t0 = ulib::time::uptime_ms();
    err(ulib::time::sleep_ms(100), "sleep")?;
    let dt = ulib::time::uptime_ms() - t0;
    check(
        (100..3000).contains(&dt),
        &format!("sleep duration {dt} ms"),
    )?;
    check(ulib::time::now() > 1_600_000_000, "wall clock is set")
}

fn stress_processes() -> Result<(), String> {
    // The first run brings the program into the page cache.
    let p = err(process::spawn("/bin/true", &["true"]), "spawn")?;
    err(process::wait(p), "wait")?;
    let before = err(sys::sysinfo(), "sysinfo")?.freeram;
    for _ in 0..5 {
        let mut pids = Vec::new();
        for _ in 0..20 {
            pids.push(err(process::spawn("/bin/true", &["true"]), "spawn")?);
        }
        for p in pids {
            check(err(process::wait(p), "wait")? == 0, "child status")?;
        }
    }
    let after = err(sys::sysinfo(), "sysinfo")?.freeram;
    check(after + 64 * 1024 >= before, "memory returned")
}

fn stress_files() -> Result<(), String> {
    let d = format!("{DIR}/churn");
    err(fs::mkdir(&d, 0o755), "mkdir")?;
    let block = vec![0x33u8; 3000];
    for round in 0..3 {
        for i in 0..40 {
            err(
                fs::write(&format!("{d}/{i}"), &block[..(i * 70 + round) % 3000]),
                "write",
            )?;
        }
        for i in 0..40 {
            let n = err(fs::read(&format!("{d}/{i}")), "read")?.len();
            check(n == (i * 70 + round) % 3000, "size")?;
            err(fs::remove_file(&format!("{d}/{i}")), "remove")?;
        }
    }
    err(fs::remove_dir(&d), "rmdir")
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap_or(0))
        .collect()
}

/// Known answers for the crypto crate, computed on RV32 (RFC vectors).
fn cryptography() -> Result<(), String> {
    use crypto::*;
    check(
        sha2::sha512(b"abc")[..8] == unhex("ddaf35a193617aba")[..],
        "sha512",
    )?;
    let k: [u8; 32] = unhex("a546e36bf0527c9d3b16154b82465edd62144c0ac1fc5a18506a2244ba449ac4")
        .try_into()
        .unwrap();
    let u: [u8; 32] = unhex("e6db6867583030db3594c1a424b15f7c726624ec26b3353b10a903a6d0ab1c4c")
        .try_into()
        .unwrap();
    check(
        x25519::x25519(&k, &u).to_vec()
            == unhex("c3da55379de9c6908e94ea4df28d084f32eccf03491c71f754b4075577a28552"),
        "x25519",
    )?;
    let seed: [u8; 32] = unhex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60")
        .try_into()
        .unwrap();
    let pk = ed25519::public_key(&seed);
    let sig = ed25519::sign(&seed, b"");
    check(
        sig[..8] == unhex("e5564300c360ac72")[..] && ed25519::verify(&pk, b"", &sig),
        "ed25519",
    )?;
    check(!ed25519::verify(&pk, b"x", &sig), "ed25519 rejects")?;
    let key = [7u8; 32];
    let a = aead::ChaCha20Poly1305::new(&key);
    let sealed = a.seal(&[1; 12], b"aad", b"secret message");
    check(
        a.open(&[1; 12], b"aad", &sealed).as_deref() == Some(&b"secret message"[..]),
        "chacha20-poly1305",
    )?;
    let g = gcm::AesGcm::new(&key);
    let sealed = g.seal(&[1; 12], b"aad", b"secret message");
    check(
        g.open(&[1; 12], b"aad", &sealed).as_deref() == Some(&b"secret message"[..]),
        "aes-gcm",
    )?;
    let (mut r1, mut r2) = ([0u8; 32], [0u8; 32]);
    ulib::rand::fill(&mut r1);
    ulib::rand::fill(&mut r2);
    check(r1 != r2 && r1 != [0; 32], "getrandom")
}

/// The bundled roots parse, and two of them verify their own signatures
/// on RV32: ISRG Root X1 (RSA-4096) and ISRG Root X2 (ECDSA P-384).
fn tls_roots() -> Result<(), String> {
    let pem = err(fs::read("/etc/ssl/certs/ca-bundle.pem"), "ca-bundle.pem")?;
    let store = tls::TrustStore::from_pem(&pem);
    check(store.len() > 100, &format!("only {} roots", store.len()))?;
    for (name, key) in [
        ("ISRG Root X1", "RSA 4096 bits"),
        ("ISRG Root X2", "ECDSA P-384"),
    ] {
        let r = store
            .roots
            .iter()
            .find(|r| r.common_name().as_deref() == Some(name))
            .ok_or_else(|| format!("{name} missing"))?;
        check(r.key.describe() == key, name)?;
        check(
            tls::x509::verify_signature(&r.key, r.sig_alg, r.tbs(), &r.signature),
            &format!("{name} self-signature"),
        )?;
    }
    Ok(())
}

fn ssh_keys() -> Result<(), String> {
    use ssh::keys::{parse_public_line, Ed25519Key};
    let mut seed = [0u8; 32];
    ulib::rand::fill(&mut seed);
    let key = Ed25519Key::from_seed(seed, "selftest");
    let pem = key.to_pem(0x1234_5678);
    let back = Ed25519Key::from_pem(&pem).map_err(|e| format!("pem: {e}"))?;
    check(back.public_blob() == key.public_blob(), "PEM round trip")?;
    let (public, comment) =
        parse_public_line(&key.public_line()).ok_or("public line does not parse")?;
    check(comment == "selftest", "comment")?;
    let sig = back.sign(b"rux32");
    check(public.verify(b"rux32", &sig), "signature")?;
    check(!public.verify(b"rux33", &sig), "signature over other data")?;
    let fp = public.fingerprint();
    check(fp.starts_with("SHA256:") && fp.len() == 50, &fp)?;
    Ok(())
}

/// Runs `f` in a forked child and returns its raw wait status.
fn in_child(f: fn() -> i32) -> Result<i32, String> {
    match err(sys::fork(), "fork")? {
        0 => process::exit(f()),
        pid => err(process::wait(pid), "wait"),
    }
}

static USR1_TID: AtomicU32 = AtomicU32::new(0);

extern "C" fn note_usr1_thread(_: u32) {
    USR1_TID.store(sys::gettid(), Ordering::SeqCst);
}

fn threads() -> Result<(), String> {
    use alloc::sync::Arc;
    use ulib::sync::{channel, Condvar, Mutex};
    use ulib::thread;
    // Shared counter under a mutex; results come back through join.
    let counter = Arc::new(Mutex::new(0u32));
    let mut handles = Vec::new();
    for i in 0..8u32 {
        let c = counter.clone();
        handles.push(err(
            thread::spawn(move || {
                for n in 0..500 {
                    *c.lock() += 1;
                    if n % 100 == 0 {
                        thread::yield_now();
                    }
                }
                (i, sys::getpid(), sys::gettid(), thread::thread_pointer())
            }),
            "spawn",
        )?);
    }
    let mut tids = Vec::new();
    for (i, h) in handles.into_iter().enumerate() {
        let (n, pid, tid, tp) = h.join().ok_or("no result")?;
        check(n == i as u32, "join returns the thread's value")?;
        check(pid == sys::getpid(), "threads share the process id")?;
        check(
            tid != pid && !tids.contains(&tid),
            "threads have their own ids",
        )?;
        check(tp != 0, "thread pointer set (CLONE_SETTLS)")?;
        tids.push(tid);
    }
    check(*counter.lock() == 4000, "mutex-protected counter")?;
    check(thread::thread_pointer() == 0, "main thread pointer")?;

    // Condition variable ping-pong.
    let pair = Arc::new((Mutex::new(0u32), Condvar::new()));
    let p2 = pair.clone();
    let pong = err(
        thread::spawn(move || {
            let (m, cv) = &*p2;
            for k in 0..50 {
                let mut g = cv.wait_while(m.lock(), |v| *v != 2 * k + 1);
                *g += 1;
                cv.notify_all();
            }
        }),
        "spawn",
    )?;
    {
        let (m, cv) = &*pair;
        for k in 0..50 {
            let mut g = cv.wait_while(m.lock(), |v| *v != 2 * k);
            *g += 1;
            cv.notify_all();
        }
        let g = cv.wait_while(m.lock(), |v| *v != 100);
        check(*g == 100, "condvar ping-pong")?;
    }
    pong.join();

    // Channel fan-in from four producers; /proc counts the threads.
    let (tx, rx) = channel::<u32>();
    let gate = Arc::new(Mutex::new(()));
    let held = gate.lock();
    let mut producers = Vec::new();
    for p in 0..4u32 {
        let tx = tx.clone();
        let g = gate.clone();
        producers.push(err(
            thread::spawn(move || {
                drop(g.lock());
                for v in 0..100 {
                    let _ = tx.send(p * 1000 + v);
                }
            }),
            "spawn",
        )?);
    }
    drop(tx);
    let status = err(fs::read_to_string("/proc/self/status"), "status")?;
    check(
        status.contains("Threads:\t5"),
        "/proc/self/status counts 5 threads",
    )?;
    let tasks = err(fs::read_dir("/proc/self/task"), "task dir")?;
    let n = tasks
        .iter()
        .filter(|e| e.name.parse::<u32>().is_ok())
        .count();
    check(n == 5, "/proc/self/task lists 5 threads")?;
    drop(held);
    let sum: u32 = rx.sum();
    check(
        sum == 4 * 4950 + 100 * (1000 + 2000 + 3000),
        "channel fan-in",
    )?;
    for h in producers {
        h.join();
    }

    // A futex wait times out.
    let word = AtomicU32::new(1);
    let ts = abi::Timespec {
        sec: 0,
        nsec: 30_000_000,
    };
    check(
        sys::futex_wait(&word, 1, Some(&ts)) == Err(Errno(abi::errno::ETIMEDOUT)),
        "futex timeout",
    )?;
    check(
        sys::futex_wait(&word, 2, None) == Err(Errno(abi::errno::EAGAIN)),
        "futex value mismatch",
    )?;

    // exit from any thread ends the whole process with its status.
    let st = in_child(|| {
        let _ = thread::spawn(|| process::exit(7));
        loop {
            thread::sleep_ms(1000);
        }
    })?;
    check(process::status_code(st) == 7, "exit from a thread")?;

    // A signal to the process goes to a thread that does not block it.
    let st = in_child(|| {
        let _ = sig::signal(SIGUSR1, Handler::Func(note_usr1_thread));
        let _ = sig::block(sig::bit(SIGUSR1));
        let h = thread::spawn(|| {
            let _ = sig::unblock(sig::bit(SIGUSR1));
            let me = sys::gettid();
            let _ = sys::kill(sys::getpid() as i32, SIGUSR1);
            for _ in 0..100 {
                if USR1_TID.load(Ordering::SeqCst) == me {
                    return 0;
                }
                thread::sleep_ms(10);
            }
            1
        });
        match h {
            Ok(h) => h.join().unwrap_or(2),
            Err(_) => 3,
        }
    })?;
    check(
        process::status_code(st) == 0,
        "process signal reaches the unblocked thread",
    )?;

    // execve from a thread replaces the whole process.
    let st = in_child(|| {
        let _ = thread::spawn(|| {
            process::exec("/bin/sh", &["sh", "-c", "exit 5"]);
            process::exit(9)
        });
        loop {
            thread::sleep_ms(1000);
        }
    })?;
    check(process::status_code(st) == 5, "execve from a thread")
}

const TESTS: &[Test] = &[
    ("files", files),
    ("directories", directories),
    ("pipes", pipes),
    ("broken_pipe", broken_pipe),
    ("poll_pipe", poll_pipe),
    ("shell_scripts", shell_scripts),
    ("unix_sockets", unix_sockets),
    ("inet_loopback", inet_loopback),
    ("dns_resolver", dns_resolver),
    ("system_info", system_info),
    ("signal_handlers", signal_handlers),
    ("segfault_kills_child", segfault_kills_child),
    ("memory_mapping", memory_mapping),
    ("shared_file_mapping", shared_file_mapping),
    ("threads", threads),
    ("permissions", permissions),
    ("time_and_sleep", time_and_sleep),
    ("cryptography", cryptography),
    ("tls_roots", tls_roots),
    ("ssh_keys", ssh_keys),
    ("stress_processes", stress_processes),
    ("stress_files", stress_files),
];

#[no_mangle]
pub fn main() -> i32 {
    let _ = process::run("rm", &["rm", "-rf", DIR]);
    if let Err(e) = fs::mkdir(DIR, 0o755) {
        eprintln!("selftest: {DIR}: {e}");
        return 1;
    }
    let mut failed = 0;
    for (name, f) in TESTS {
        match f() {
            Ok(()) => println!("selftest: {name:<22} ok"),
            Err(e) => {
                println!("selftest: {name:<22} FAILED ({e})");
                failed += 1;
            }
        }
    }
    let _ = process::run("rm", &["rm", "-rf", DIR]);
    if failed == 0 {
        println!("selftest: all {} tests passed", TESTS.len());
        0
    } else {
        println!("selftest: {failed} of {} tests FAILED", TESTS.len());
        1
    }
}
