//! sshd: the SSH server.
//!
//! Usage: sshd [-p PORT] [-h HOSTKEY] [-d]
//!
//! Listens on port 22 (or PORT) and starts a session for each login:
//! the user's shell, in a pseudo-terminal when the client asks for one,
//! or `sh -c COMMAND` for a remote command. Users log in with a key from
//! ~/.ssh/authorized_keys or with their password (/etc/shadow); root may
//! use a key only. The host key /etc/ssh/ssh_host_ed25519_key is created
//! on first start. -d serves a single connection in the foreground and
//! logs to standard error. Runs as the `sshd` service; connections are
//! logged to the system log.
//!
//! Protocol: curve25519-sha256, ssh-ed25519 host keys,
//! chacha20-poly1305@openssh.com and AES-GCM; user keys may be ed25519,
//! RSA (rsa-sha2-256/512) or ECDSA (P-256/P-384). Port forwarding, agent
//! forwarding and subsystems (sftp) are not supported.
#![no_std]
#![no_main]

use abi::poll::{PollFd, POLLIN};
#[allow(unused_imports)]
use apps::*;
use apps::{sshutil, syslog, users};
use ssh::keys::{self, PublicKey};
use ssh::{Event, Request, Server};
use ulib::prelude::*;
use ulib::{net, time};

static mut DEBUG: bool = false;

fn log(msg: &str) {
    // SAFETY: written once at start-up, single-threaded.
    if unsafe { DEBUG } {
        eprintln!("sshd: {msg}");
    }
    syslog::log(syslog::AUTH | syslog::INFO, "sshd", msg);
}

struct Users;

impl ssh::Auth for Users {
    fn password(&mut self, user: &str, password: &str) -> bool {
        // No password logins for root or for accounts without one.
        user != "root"
            && users::by_name(user).is_some()
            && users::shadow_hash(user).is_some_and(|h| !h.is_empty())
            && users::check_password(user, password)
    }
    fn key_allowed(&mut self, user: &str, key: &PublicKey) -> bool {
        let Some(u) = users::by_name(user) else {
            return false;
        };
        sshutil::read_lines(&format!("{}/.ssh/authorized_keys", u.home))
            .iter()
            .filter_map(|l| keys::parse_public_line(l))
            .any(|(k, _)| k == *key)
    }
}

/// The program started for a session channel.
struct Child {
    pid: u32,
    /// Writes to its input (pty master or pipe).
    input: i32,
    /// Its output: pty master, or stdout and stderr pipes.
    out: i32,
    err: Option<i32>,
    pty: bool,
}

struct Session {
    ch: u32,
    pty: Option<(String, u32, u32)>,
    env: Vec<(String, String)>,
    child: Option<Child>,
    /// The child exited; waiting for the client to close.
    done: bool,
    /// Input (and EOF) that arrived before the program started.
    early: Vec<u8>,
    early_eof: bool,
}

fn open_pty() -> Result<(i32, String), Errno> {
    let m = fs::File::open_with(
        "/dev/ptmx",
        abi::fcntl::O_RDWR | abi::fcntl::O_NONBLOCK | abi::fcntl::O_NOCTTY,
        0,
    )?;
    let mut n: u32 = 0;
    sys::ioctl(m.fd(), abi::ioctl::TIOCGPTN, &mut n as *mut u32 as usize)?;
    let mut unlock: i32 = 0;
    let _ = sys::ioctl(
        m.fd(),
        abi::ioctl::TIOCSPTLCK,
        &mut unlock as *mut i32 as usize,
    );
    Ok((m.into_raw(), format!("/dev/pts/{n}")))
}

fn set_winsize(fd: i32, cols: u32, rows: u32) {
    let w = abi::termios::WinSize {
        rows: rows as u16,
        cols: cols as u16,
        xpixel: 0,
        ypixel: 0,
    };
    let _ = sys::ioctl(fd, abi::ioctl::TIOCSWINSZ, &w as *const _ as usize);
}

/// Starts the user's shell (or `shell -c cmd`) for a session.
fn spawn(user: &users::User, s: &Session, cmd: Option<&str>, peer: &str) -> Result<Child, Errno> {
    let mut envs: Vec<String> = Vec::new();
    let home = if fs::is_dir(&user.home) {
        user.home.as_str()
    } else {
        "/"
    };
    envs.push(format!("HOME={home}"));
    envs.push(format!("USER={}", user.name));
    envs.push(format!("LOGNAME={}", user.name));
    envs.push(format!("SHELL={}", user.shell));
    envs.push(String::from("PATH=/bin:/usr/bin"));
    envs.push(format!("SSH_CONNECTION={peer}"));
    for (k, v) in &s.env {
        envs.push(format!("{k}={v}"));
    }
    let (child_in, child_out, child_err, parent);
    let pty_path;
    if let Some((term, cols, rows)) = &s.pty {
        envs.push(format!("TERM={term}"));
        let (m, path) = open_pty()?;
        set_winsize(m, *cols, *rows);
        pty_path = Some(path);
        parent = Child {
            pid: 0,
            input: m,
            out: m,
            err: None,
            pty: true,
        };
        child_in = -1;
        child_out = -1;
        child_err = -1;
    } else {
        pty_path = None;
        let i = sys::pipe()?;
        let o = sys::pipe()?;
        let e = sys::pipe()?;
        parent = Child {
            pid: 0,
            input: i[1],
            out: o[0],
            err: Some(e[0]),
            pty: false,
        };
        sshutil::set_nonblocking(o[0]);
        sshutil::set_nonblocking(e[0]);
        child_in = i[0];
        child_out = o[1];
        child_err = e[1];
    }
    let pid = sys::fork()?;
    if pid == 0 {
        let _ = sys::setsid();
        if let Some(path) = &pty_path {
            let _ = sys::close(parent.input);
            // Opening the slave as session leader makes it our terminal.
            let fd = match fs::File::open_with(path, abi::fcntl::O_RDWR, 0) {
                Ok(f) => f.into_raw(),
                Err(_) => sys::exit(126),
            };
            let _ = sys::ioctl(fd, abi::ioctl::TIOCSCTTY, 0);
            for i in 0..3 {
                let _ = sys::dup2(fd, i);
            }
            if fd > 2 {
                let _ = sys::close(fd);
            }
            let _ = fs::chown(path, user.uid, user.gid);
        } else {
            let _ = sys::dup2(child_in, 0);
            let _ = sys::dup2(child_out, 1);
            let _ = sys::dup2(child_err, 2);
            for fd in [child_in, child_out, child_err, parent.input, parent.out] {
                let _ = sys::close(fd);
            }
            if let Some(e) = parent.err {
                let _ = sys::close(e);
            }
        }
        if let Err(e) = users::become_user(user) {
            eprintln!("sshd: cannot switch to {}: {e}", user.name);
            sys::exit(1);
        }
        let _ = fs::chdir(home);
        let env_refs: Vec<&str> = envs.iter().map(|s| s.as_str()).collect();
        let e = match cmd {
            Some(c) => process::exec_env(&user.shell, &["sh", "-c", c], &env_refs),
            None => {
                let argv0 = format!("-{}", fs::basename(&user.shell));
                process::exec_env(&user.shell, &[&argv0], &env_refs)
            }
        };
        eprintln!("sshd: {}: {e}", user.shell);
        sys::exit(127);
    }
    if !parent.pty {
        for fd in [child_in, child_out, child_err] {
            let _ = sys::close(fd);
        }
    }
    Ok(Child { pid, ..parent })
}

fn send_all(sock: i32, s: &mut Server) -> bool {
    let out = s.take_output();
    out.is_empty() || sshutil::write_fd(sock, &out).is_ok()
}

/// Reads what is available from `fd`; None at end of file.
fn read_some(fd: i32, buf: &mut [u8]) -> Option<usize> {
    match sys::read(fd, buf) {
        Ok(0) => None,
        Ok(n) => Some(n),
        Err(e) if e.0 == abi::errno::EAGAIN => Some(0),
        Err(_) => None,
    }
}

fn handle(sock: i32, host: ssh::Ed25519Key, peer: String) {
    let mut s = Server::new(host, sshutil::seed());
    let mut auth = Users;
    let mut sess: Option<Session> = None;
    let mut user: Option<users::User> = None;
    let mut buf = vec![0u8; 32 * 1024];
    let start = time::uptime_ms();
    loop {
        if !send_all(sock, &mut s) {
            break;
        }
        if user.is_none() && time::uptime_ms() - start > 120_000 {
            log(&format!("timeout before authentication for {peer}"));
            break;
        }
        // What to wait for.
        let mut fds = vec![PollFd {
            fd: sock,
            events: POLLIN,
            revents: 0,
        }];
        let busy = sess.as_ref().is_some_and(|x| s.pending(x.ch) > 256 * 1024);
        if let Some(Session { child: Some(c), .. }) = &sess {
            if !busy {
                fds.push(PollFd {
                    fd: c.out,
                    events: POLLIN,
                    revents: 0,
                });
                if let Some(e) = c.err {
                    fds.push(PollFd {
                        fd: e,
                        events: POLLIN,
                        revents: 0,
                    });
                }
            }
        }
        let running = sess.as_ref().is_some_and(|x| x.child.is_some());
        let _ = sys::poll(&mut fds, if running { 50 } else { 1000 });
        if fds[0].revents != 0 {
            match sys::read(sock, &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if let Err(e) = s.feed(&buf[..n], &mut auth) {
                        let _ = send_all(sock, &mut s);
                        log(&format!("connection from {peer} closed: {e}"));
                        break;
                    }
                }
            }
        }
        while let Some(ev) = s.next_event() {
            match ev {
                Event::LoggedIn(name) => {
                    log(&format!("accepted login for {name} from {peer}"));
                    user = users::by_name(&name);
                }
                Event::SessionOpened(ch) => {
                    sess = Some(Session {
                        ch,
                        pty: None,
                        env: Vec::new(),
                        child: None,
                        done: false,
                        early: Vec::new(),
                        early_eof: false,
                    })
                }
                Event::Request(ch, req) => {
                    let (Some(x), Some(u)) = (sess.as_mut(), user.as_ref()) else {
                        continue;
                    };
                    match req {
                        Request::Pty {
                            term, cols, rows, ..
                        } => x.pty = Some((term, cols, rows)),
                        Request::Env(k, v) if k == "LANG" || k.starts_with("LC_") => {
                            x.env.push((k, v))
                        }
                        Request::Env(..) => {}
                        Request::Shell | Request::Exec(_) if x.child.is_none() => {
                            let cmd = match &req {
                                Request::Exec(c) => Some(c.as_str()),
                                _ => None,
                            };
                            match spawn(u, x, cmd, &peer) {
                                Ok(c) => {
                                    if c.pty {
                                        let tty = format!("pts/{}", ch);
                                        users::record_login_on(&u.name, &tty);
                                    }
                                    if !x.early.is_empty() {
                                        let _ = sshutil::write_fd(c.input, &x.early);
                                    }
                                    let mut c = c;
                                    if x.early_eof && !c.pty {
                                        let _ = sys::close(c.input);
                                        c.input = -1;
                                    }
                                    x.child = Some(c);
                                }
                                Err(e) => {
                                    s.ext_data(
                                        ch,
                                        format!("sshd: cannot start session: {e}\n").as_bytes(),
                                    );
                                    s.exit_status(ch, 1);
                                    s.eof(ch);
                                    s.close(ch);
                                }
                            }
                        }
                        Request::WindowChange { cols, rows } => {
                            if let Some(c) = x.child.as_ref().filter(|c| c.pty) {
                                set_winsize(c.out, cols, rows);
                                let _ = sys::kill(-(c.pid as i32), abi::signal::SIGWINCH);
                            }
                        }
                        Request::Signal(name) => {
                            if let (Some(c), Some(sig)) = (&x.child, abi::signal::from_name(&name))
                            {
                                let _ = sys::kill(c.pid as i32, sig);
                            }
                        }
                        _ => {}
                    }
                }
                Event::Data(_, d) => match sess.as_mut() {
                    Some(Session { child: Some(c), .. }) => {
                        let _ = sshutil::write_fd(c.input, &d);
                    }
                    Some(x) => x.early.extend_from_slice(&d),
                    None => {}
                },
                Event::Eof(_) => {
                    if let Some(x) = sess.as_mut().filter(|x| x.child.is_none()) {
                        x.early_eof = true;
                    }
                    if let Some(c) = sess.as_mut().and_then(|x| x.child.as_mut()) {
                        if c.pty {
                            let _ = sshutil::write_fd(c.input, &[4]);
                        } else if c.input >= 0 {
                            let _ = sys::close(c.input);
                            c.input = -1;
                        }
                    }
                }
                Event::Closed(_) => {
                    if let Some(c) = sess.as_ref().and_then(|x| x.child.as_ref()) {
                        let _ = sys::kill(-(c.pid as i32), abi::signal::SIGHUP);
                    }
                    let _ = send_all(sock, &mut s);
                    finish(&user, sess.take());
                    return;
                }
                _ => {}
            }
        }
        // Copy the program's output to the client.
        let Some(x) = sess.as_mut() else { continue };
        if x.done {
            continue;
        }
        let Some(c) = x.child.as_mut() else { continue };
        let ch = x.ch;
        let mut out_open = true;
        for (fd, ext) in [(Some(c.out), false), (c.err, true)] {
            let Some(fd) = fd else { continue };
            loop {
                if s.pending(ch) > 256 * 1024 {
                    break;
                }
                match read_some(fd, &mut buf) {
                    Some(0) => break,
                    Some(n) if ext => s.ext_data(ch, &buf[..n]),
                    Some(n) => s.data(ch, &buf[..n]),
                    None => {
                        if !ext {
                            out_open = false;
                        }
                        break;
                    }
                }
            }
        }
        let exited = match sys::wait4(c.pid as i32, abi::wait::WNOHANG) {
            Ok((p, st)) if p == c.pid => Some(st),
            _ => None,
        };
        if let Some(st) = exited.or(if !out_open && !c.pty {
            wait_child(c.pid)
        } else {
            None
        }) {
            // Drain what is left, then report how it ended.
            for fd in [Some(c.out), c.err].into_iter().flatten() {
                while let Some(n) = read_some(fd, &mut buf) {
                    if n == 0 {
                        break;
                    }
                    if Some(fd) == c.err {
                        s.ext_data(ch, &buf[..n]);
                    } else {
                        s.data(ch, &buf[..n]);
                    }
                }
            }
            if abi::wait::if_signaled(st) {
                s.exit_signal(ch, abi::signal::name(abi::wait::term_sig(st)));
            } else {
                s.exit_status(ch, abi::wait::exit_status(st) as u32);
            }
            s.eof(ch);
            s.close(ch);
            x.done = true;
        }
    }
    if let Some(c) = sess.as_ref().and_then(|x| x.child.as_ref()) {
        let _ = sys::kill(-(c.pid as i32), abi::signal::SIGHUP);
        let _ = sys::kill(c.pid as i32, abi::signal::SIGHUP);
    }
    finish(&user, sess.take());
}

fn wait_child(pid: u32) -> Option<i32> {
    sys::wait4(pid as i32, 0).ok().map(|(_, st)| st)
}

fn finish(user: &Option<users::User>, sess: Option<Session>) {
    if let Some(c) = sess.and_then(|x| x.child) {
        let _ = sys::wait4(c.pid as i32, abi::wait::WNOHANG);
        if c.pty {
            users::record_logout(sys::getpid());
        }
    }
    if let Some(u) = user {
        log(&format!("session closed for {}", u.name));
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let (opts, _) = match getopt(env::args(), "p:h:d") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("sshd: {e}");
            return 2;
        }
    };
    let mut port = 22u16;
    let mut key_path = String::from(sshutil::HOST_KEY);
    let mut debug = false;
    for (o, v) in opts {
        match o {
            'p' => port = v.parse().unwrap_or(22),
            'h' => key_path = v,
            'd' => debug = true,
            _ => {}
        }
    }
    // SAFETY: single-threaded start-up.
    unsafe { DEBUG = debug };
    let host = match sshutil::host_key(&key_path) {
        Ok(k) => k,
        Err(e) => {
            eprintln!("sshd: host key: {e}");
            return 1;
        }
    };
    let lst = match net::Listener::bind(&net::inet([0; 4], port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("sshd: port {port}: {e}");
            return 1;
        }
    };
    log(&format!(
        "listening on port {port} (host key {})",
        host.public_key().fingerprint()
    ));
    loop {
        // Collect connection handlers that have finished.
        while let Ok((p, _)) = sys::wait4(-1, abi::wait::WNOHANG) {
            if p == 0 {
                break;
            }
        }
        let (stream, addr) = match lst.accept() {
            Ok(v) => v,
            Err(_) => continue,
        };
        let peer = match addr {
            Some(net::Addr::Inet(ip, p)) => format!("{} {p}", net::ip_str(ip)),
            _ => String::from("unknown"),
        };
        if debug {
            handle(stream.0, host.clone(), peer);
            return 0;
        }
        match sys::fork() {
            Ok(0) => {
                let _ = sys::close(lst.0);
                handle(stream.0, host.clone(), peer);
                sys::exit(0);
            }
            _ => {
                let _ = sys::close(stream.0);
            }
        }
    }
}
