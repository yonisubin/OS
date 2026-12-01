//! guitest: tests of the kernel features the GUI relies on: shared
//! mappings, memfds, Unix sockets with descriptor passing and the
//! graphics devices. Prints "guitest: all N passed" on success.
#![no_std]
#![no_main]

use abi::mman::*;
use gui::conn::{UnixListener, UnixStream};
use ulib::prelude::*;
use ulib::shm::SharedMem;

type R = Result<(), String>;
type Test = (&'static str, fn() -> R);

fn check(cond: bool, what: &str) -> R {
    if cond {
        Ok(())
    } else {
        Err(String::from(what))
    }
}

fn shared_anon_across_fork() -> R {
    let len = 8192;
    let p = sys::mmap(
        0,
        len,
        PROT_READ | PROT_WRITE,
        MAP_SHARED | MAP_ANONYMOUS,
        -1,
        0,
    )
    .map_err(|e| format!("mmap: {e}"))?;
    // SAFETY: fresh mapping of `len` bytes.
    let mem = unsafe { core::slice::from_raw_parts_mut(p as *mut u8, len) };
    mem[0] = 1;
    match sys::fork().map_err(|e| format!("fork: {e}"))? {
        0 => {
            mem[0] = 42;
            mem[5000] = 7;
            sys::exit(0)
        }
        pid => {
            sys::wait4(pid as i32, 0).map_err(|e| format!("wait: {e}"))?;
        }
    }
    check(
        mem[0] == 42 && mem[5000] == 7,
        "child writes visible to parent",
    )?;
    sys::munmap(p, len).map_err(|e| format!("munmap: {e}"))
}

fn memfd_basics() -> R {
    let mut m = SharedMem::create(10000).map_err(|e| format!("memfd: {e}"))?;
    check(m.file.stat().unwrap().size == 10000, "memfd size")?;
    m.bytes()[9999] = 0x5a;
    let mut b = [0u8; 1];
    m.file.seek(9999, 0).unwrap();
    m.file.read(&mut b).unwrap();
    check(b[0] == 0x5a, "mapping visible through read()")?;
    m.file.seek(100, 0).unwrap();
    m.file.write_all(b"xyz").unwrap();
    check(
        &m.bytes()[100..103] == b"xyz",
        "write() visible through mapping",
    )?;
    let m2 = SharedMem::map(
        ulib::fs::File::from_raw(sys::dup(m.file.fd()).unwrap()),
        10000,
    )
    .map_err(|e| format!("second map: {e}"))?;
    check(m2.pixels_ref()[0] == 0, "zero filled")?;
    m.pixels()[1] = 0x1234_5678;
    check(
        m2.pixels_ref()[1] == 0x1234_5678,
        "two mappings share pages",
    )
}

fn socketpair_and_fd_passing() -> R {
    let (a, b) = UnixStream::pair().map_err(|e| format!("socketpair: {e}"))?;
    let mut shm = SharedMem::create(4096).map_err(|e| format!("memfd: {e}"))?;
    shm.bytes()[0] = 9;
    a.send_all(b"hello", &[shm.file.fd()])
        .map_err(|e| format!("send: {e}"))?;
    a.send_all(b" world", &[]).unwrap();
    let mut buf = [0u8; 64];
    let (n, files) = b.recv(&mut buf[..5]).map_err(|e| format!("recv: {e}"))?;
    check(n == 5 && &buf[..5] == b"hello", "first message")?;
    check(files.len() == 1, "one descriptor received")?;
    let mut got = SharedMem::map(files.into_iter().next().unwrap(), 4096)
        .map_err(|e| format!("map received fd: {e}"))?;
    check(got.bytes()[0] == 9, "received memfd has the data")?;
    got.bytes()[1] = 10;
    check(shm.bytes()[1] == 10, "and shares it")?;
    let (n, files) = b.recv(&mut buf).unwrap();
    check(n == 6 && files.is_empty(), "second message, no descriptors")?;
    drop(a);
    let (n, _) = b.recv(&mut buf).unwrap();
    check(n == 0, "EOF after the peer closes")
}

fn listener_and_poll() -> R {
    let path = "/tmp/guitest.sock";
    let l = UnixListener::bind(path).map_err(|e| format!("bind: {e}"))?;
    let e = UnixStream::connect("/tmp/nobody.sock").err().map(|e| e.0);
    check(
        e == Some(abi::errno::ENOENT) || e == Some(abi::errno::ECONNREFUSED),
        "connect to nothing fails",
    )?;
    match l.accept(true) {
        Err(e) if e.0 == abi::errno::EAGAIN => {}
        Err(e) => return Err(format!("non-blocking accept with no client: {e}")),
        Ok(_) => {
            return Err(String::from(
                "non-blocking accept with no client returned a connection",
            ))
        }
    }
    check(
        UnixListener::bind(path).err().map(|e| e.0) == Some(abi::errno::EADDRINUSE),
        "second bind fails with EADDRINUSE",
    )?;
    // The bind check above probes the listener with a connection: drop it.
    drop(l.accept(true));
    let pid = sys::fork().map_err(|e| format!("fork: {e}"))?;
    if pid == 0 {
        let c = UnixStream::connect(path).unwrap_or_else(|_| sys::exit(3));
        let shm = SharedMem::create(4096).unwrap();
        let _ = c.send_all(b"ping", &[shm.file.fd()]);
        let mut b = [0u8; 4];
        let _ = c.recv(&mut b);
        sys::exit(if &b == b"pong" { 0 } else { 4 })
    }
    let mut fds = [abi::poll::PollFd {
        fd: l.fd(),
        events: abi::poll::POLLIN,
        revents: 0,
    }];
    let n = sys::poll(&mut fds, 5000).map_err(|e| format!("poll: {e}"))?;
    check(n == 1, "listener becomes readable")?;
    let s = l.accept(false).map_err(|e| format!("accept: {e}"))?;
    let mut fds = [abi::poll::PollFd {
        fd: s.fd(),
        events: abi::poll::POLLIN,
        revents: 0,
    }];
    sys::poll(&mut fds, 5000).unwrap();
    let mut b = [0u8; 16];
    let (n, files) = s.recv(&mut b).map_err(|e| format!("recv: {e}"))?;
    check(
        &b[..n] == b"ping" && files.len() == 1,
        "message and memfd from client",
    )?;
    s.send_all(b"pong", &[]).unwrap();
    let (_, status) = sys::wait4(pid as i32, 0).unwrap();
    check(status == 0, "client saw the reply")
}

fn devices() -> R {
    if !fs::exists("/dev/fb0") {
        println!("guitest: (no display: device tests skipped)");
        return Ok(());
    }
    let mut fb = ulib::fb::Framebuffer::open().map_err(|e| format!("fb0: {e}"))?;
    check(fb.width() >= 64 && fb.height() >= 64, "framebuffer size")?;
    let (w, h) = (fb.width(), fb.height());
    fb.pixels()[0] = 0x00ff_0000;
    fb.flush(0, 0, 1, 1).map_err(|e| format!("flush: {e}"))?;
    check(fb.pixels()[0] == 0x00ff_0000, "framebuffer readback")?;
    fb.pixels()[(w * h - 1) as usize] = 1;
    let devs = ulib::input::InputDevice::open_all();
    check(!devs.is_empty(), "input devices")?;
    check(devs.iter().any(|d| d.abs.is_some()), "an absolute pointer")?;
    Ok(())
}

#[no_mangle]
pub fn main() -> i32 {
    let tests: [Test; 5] = [
        (
            "shared anonymous memory across fork",
            shared_anon_across_fork,
        ),
        ("memfd read/write/map", memfd_basics),
        (
            "socketpair and descriptor passing",
            socketpair_and_fd_passing,
        ),
        ("listening socket, poll and fork", listener_and_poll),
        ("framebuffer and input devices", devices),
    ];
    let mut failed = 0;
    for (name, t) in tests {
        match t() {
            Ok(()) => println!("guitest: ok   {name}"),
            Err(e) => {
                println!("guitest: FAIL {name}: {e}");
                failed += 1;
            }
        }
    }
    if failed == 0 {
        println!("guitest: all {} passed", tests.len());
        0
    } else {
        println!("guitest: {failed} FAILED");
        1
    }
}
