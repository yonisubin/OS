//! ssh: log in to another machine, or run a command there.
//!
//! Usage: ssh [-p PORT] [-i KEY] [-l USER] [-t|-T] [-q] [-o OPTION=VALUE]
//!            [USER@]HOST [COMMAND...]
//!
//! Without COMMAND, starts the remote login shell in a pseudo-terminal.
//! Keys are tried first (-i KEY, else ~/.ssh/id_ed25519), then the
//! password is asked for. The server's host key is checked against
//! ~/.ssh/known_hosts: a new host is confirmed with a question (or per
//! `-o StrictHostKeyChecking=yes|no|accept-new`), a changed key is
//! refused. Options: `-o UserKnownHostsFile=FILE`, `-o BatchMode=yes`
//! (no questions or password prompts), `-o Port=N`, `-o User=NAME`.
//! In a terminal session, `~.` at the start of a line disconnects.
//! Exits with the remote command's status, or 255 on errors.
#![no_std]
#![no_main]

use abi::poll::{PollFd, POLLIN};
#[allow(unused_imports)]
use apps::*;
use apps::{sshutil, users};
use ssh::keys::{self, Ed25519Key, HostCheck};
use ssh::{Client, Event, Request};
use ulib::prelude::*;
use ulib::{net, signal, term};

static mut WINCH: bool = false;

extern "C" fn on_winch(_: u32) {
    // SAFETY: a flag set by the signal handler and read in the main loop.
    unsafe { WINCH = true };
}

struct Opts {
    host: String,
    port: u16,
    user: String,
    keys: Vec<String>,
    tty: Option<bool>,
    quiet: bool,
    strict: String,
    known_hosts: String,
    batch: bool,
    command: Option<String>,
}

fn usage() -> i32 {
    eprintln!("usage: ssh [-p port] [-i key] [-l user] [-t|-T] [-o option] [user@]host [command]");
    255
}

fn parse(args: &[String]) -> Result<Opts, i32> {
    let home = env::var("HOME").unwrap_or("/");
    let mut o = Opts {
        host: String::new(),
        port: 22,
        user: String::from(env::var("USER").unwrap_or("root")),
        keys: Vec::new(),
        tty: None,
        quiet: false,
        strict: String::from("ask"),
        known_hosts: format!("{home}/.ssh/known_hosts"),
        batch: false,
        command: None,
    };
    let mut user_set = false;
    let mut i = 1;
    while i < args.len() {
        let a = args[i].as_str();
        if !a.starts_with('-') || a.len() < 2 {
            break;
        }
        let flag = a.as_bytes()[1];
        let mut value = || -> Result<String, i32> {
            if a.len() > 2 {
                Ok(String::from(&a[2..]))
            } else {
                i += 1;
                args.get(i).cloned().ok_or_else(usage)
            }
        };
        match flag {
            b'p' => o.port = value()?.parse().map_err(|_| usage())?,
            b'i' => o.keys.push(value()?),
            b'l' => {
                o.user = value()?;
                user_set = true;
            }
            b'o' => {
                let v = value()?;
                let (k, val) = v.split_once('=').unwrap_or((v.as_str(), ""));
                match k.to_ascii_lowercase().as_str() {
                    "stricthostkeychecking" => o.strict = val.to_ascii_lowercase(),
                    "userknownhostsfile" => o.known_hosts = String::from(val),
                    "batchmode" => o.batch = val.eq_ignore_ascii_case("yes"),
                    "port" => o.port = val.parse().map_err(|_| usage())?,
                    "user" => {
                        o.user = String::from(val);
                        user_set = true;
                    }
                    "identityfile" => o.keys.push(String::from(val)),
                    _ => {
                        if !o.quiet {
                            eprintln!("ssh: ignoring option {k}");
                        }
                    }
                }
            }
            b't' => o.tty = Some(true),
            b'T' => o.tty = Some(false),
            b'q' => o.quiet = true,
            _ => return Err(usage()),
        }
        i += 1;
    }
    let target = args.get(i).ok_or_else(usage)?;
    match target.split_once('@') {
        Some((u, h)) => {
            if !user_set {
                o.user = String::from(u);
            }
            o.host = String::from(h);
        }
        None => o.host = target.clone(),
    }
    if i + 1 < args.len() {
        o.command = Some(args[i + 1..].join(" "));
    }
    if o.keys.is_empty() {
        let def = format!("{home}/.ssh/id_ed25519");
        if fs::exists(&def) {
            o.keys.push(def);
        }
    }
    Ok(o)
}

/// Asks a question on the terminal; returns the answer line.
fn ask(question: &str) -> String {
    let fd = fs::File::open_with("/dev/tty", abi::fcntl::O_RDWR, 0)
        .map(|f| f.into_raw())
        .unwrap_or(0);
    let _ = sshutil::write_fd(if fd == 0 { 2 } else { fd }, question.as_bytes());
    let mut line = Vec::new();
    let mut b = [0u8; 1];
    while let Ok(1) = sys::read(fd, &mut b) {
        if b[0] == b'\n' {
            break;
        }
        line.push(b[0]);
    }
    String::from(String::from_utf8_lossy(&line).trim())
}

/// Checks the host key; Err(()) when the connection must stop.
fn check_host(o: &Opts, key: &ssh::PublicKey) -> Result<(), ()> {
    let name = keys::known_host_name(&o.host, o.port);
    let text = fs::read_to_string(&o.known_hosts).unwrap_or_default();
    let fp = key.fingerprint();
    match keys::check_known_host(&text, &name, key) {
        HostCheck::Known => Ok(()),
        HostCheck::Changed => {
            eprintln!("@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@");
            eprintln!("@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @");
            eprintln!("@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@");
            eprintln!("IT IS POSSIBLE THAT SOMEONE IS DOING SOMETHING NASTY!");
            eprintln!("The fingerprint for the ED25519 key sent by the remote host is\n{fp}.");
            eprintln!("Offending key in {}", o.known_hosts);
            eprintln!("Host key verification failed.");
            Err(())
        }
        HostCheck::Unknown => {
            let add = match o.strict.as_str() {
                "no" | "off" => true,
                "accept-new" => true,
                "yes" => {
                    eprintln!("No ED25519 host key is known for {name}.");
                    eprintln!("Host key verification failed.");
                    return Err(());
                }
                _ if o.batch => {
                    eprintln!("Host key verification failed.");
                    return Err(());
                }
                _ => {
                    eprintln!("The authenticity of host '{name}' can't be established.");
                    eprintln!("ED25519 key fingerprint is {fp}.");
                    loop {
                        let a = ask("Are you sure you want to continue connecting (yes/no)? ");
                        match a.as_str() {
                            "yes" => break true,
                            "no" | "" => {
                                eprintln!("Host key verification failed.");
                                return Err(());
                            }
                            _ => {}
                        }
                    }
                }
            };
            if add && o.known_hosts != "/dev/null" {
                let _ = fs::mkdir(fs::dirname(&o.known_hosts), 0o700);
                let mut all = text;
                if !all.is_empty() && !all.ends_with('\n') {
                    all.push('\n');
                }
                all.push_str(&format!("{name} {}\n", key.to_line()));
                let _ = fs::write(&o.known_hosts, all.as_bytes());
                if !o.quiet {
                    eprintln!(
                        "Warning: Permanently added '{name}' (ED25519) to the list of known hosts."
                    );
                }
            }
            Ok(())
        }
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let o = match parse(env::args()) {
        Ok(o) => o,
        Err(code) => return code,
    };
    let Some(ip) = net::resolve(&o.host) else {
        eprintln!(
            "ssh: Could not resolve hostname {}: Name or service not known",
            o.host
        );
        return 255;
    };
    let sock = match net::Stream::connect(&net::inet(ip, o.port)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("ssh: connect to host {} port {}: {e}", o.host, o.port);
            return 255;
        }
    };
    let mut keys: Vec<Ed25519Key> = Vec::new();
    for k in &o.keys {
        match sshutil::load_key(k) {
            Ok(key) => keys.push(key),
            Err(e) => {
                if !o.quiet {
                    eprintln!("ssh: {e}");
                }
            }
        }
    }
    let want_tty = o.tty.unwrap_or(o.command.is_none() && term::is_tty(0));
    let mut c = Client::new(&o.user, sshutil::seed());
    let mut ch: Option<u32> = None;
    let mut status: Option<i32> = None;
    let mut raw: Option<term::RawMode> = None;
    let mut next_key = 0;
    let mut password_tries = 0;
    let mut stdin_open = true;
    let mut at_line_start = true;
    let mut tilde = false;
    let mut buf = vec![0u8; 32 * 1024];
    let mut checked = false;
    // stdin is read only once the shell or command was requested.
    let mut started = false;
    let code = 'outer: loop {
        let out = c.take_output();
        if !out.is_empty() && sshutil::write_fd(sock.0, &out).is_err() {
            eprintln!("ssh: connection lost");
            break 255;
        }
        // SAFETY: see on_winch.
        if unsafe { WINCH } {
            unsafe { WINCH = false };
            if let Some(id) = ch {
                let (cols, rows) = term::size(0);
                c.request(
                    id,
                    &Request::WindowChange {
                        cols: cols as u32,
                        rows: rows as u32,
                    },
                    false,
                );
                continue;
            }
        }
        let mut fds = vec![PollFd {
            fd: sock.0,
            events: POLLIN,
            revents: 0,
        }];
        let session_live = started && ch.is_some_and(|id| c.pending(id) < 256 * 1024);
        if session_live && stdin_open {
            fds.push(PollFd {
                fd: 0,
                events: POLLIN,
                revents: 0,
            });
        }
        if sys::poll(&mut fds, 1000).is_err() {
            continue; // interrupted (e.g. SIGWINCH)
        }
        if fds[0].revents != 0 {
            match sys::read(sock.0, &mut buf) {
                Ok(0) | Err(_) => {
                    if status.is_none() {
                        eprintln!("ssh: connection to {} closed by remote host", o.host);
                    }
                    break status.unwrap_or(255);
                }
                Ok(n) => {
                    if let Err(e) = c.feed(&buf[..n]) {
                        eprintln!("ssh: {e}");
                        break 255;
                    }
                }
            }
        }
        if fds.len() > 1 && fds[1].revents != 0 {
            let id = ch.unwrap();
            match sys::read(0, &mut buf) {
                Ok(0) | Err(_) => {
                    stdin_open = false;
                    c.eof(id);
                }
                Ok(n) => {
                    if raw.is_some() {
                        // The `~.` escape at the start of a line.
                        let mut out = Vec::new();
                        for &b in &buf[..n] {
                            if tilde {
                                tilde = false;
                                if b == b'.' {
                                    c.disconnect();
                                    let _ = sshutil::write_fd(sock.0, &c.take_output());
                                    break 'outer 255;
                                }
                                if b != b'~' {
                                    out.push(b'~');
                                }
                            } else if at_line_start && b == b'~' {
                                tilde = true;
                                continue;
                            }
                            at_line_start = b == b'\r' || b == b'\n';
                            out.push(b);
                        }
                        c.data(id, &out);
                    } else {
                        c.data(id, &buf[..n]);
                    }
                }
            }
        }
        while let Some(ev) = c.next_event() {
            match ev {
                Event::AuthReady => {
                    if !checked {
                        checked = true;
                        let Some(hk) = c.host_key() else {
                            break 'outer 255;
                        };
                        if check_host(&o, &hk).is_err() {
                            break 'outer 255;
                        }
                    }
                    c.auth_none();
                }
                Event::Banner(t) => eprint!("{t}"),
                Event::AuthFailed(methods) => {
                    if methods.iter().any(|m| m == "publickey") && next_key < keys.len() {
                        c.auth_publickey(&keys[next_key]);
                        next_key += 1;
                    } else if methods.iter().any(|m| m == "password")
                        && !o.batch
                        && password_tries < 3
                    {
                        if password_tries > 0 {
                            eprintln!("Permission denied, please try again.");
                        }
                        password_tries += 1;
                        let prompt = format!("{}@{}'s password: ", o.user, o.host);
                        match users::read_password(&prompt) {
                            Some(p) => c.auth_password(&p),
                            None => break 'outer 255,
                        }
                    } else {
                        eprintln!(
                            "{}@{}: Permission denied ({}).",
                            o.user,
                            o.host,
                            methods.join(",")
                        );
                        break 'outer 255;
                    }
                }
                Event::AuthOk => {
                    ch = Some(c.open_session());
                }
                Event::ChannelOpened(id) => {
                    if want_tty {
                        let (cols, rows) = term::size(0);
                        c.request(
                            id,
                            &Request::Pty {
                                term: String::from(env::var("TERM").unwrap_or("xterm")),
                                cols: cols as u32,
                                rows: rows as u32,
                                modes: vec![0],
                            },
                            false,
                        );
                        if term::is_tty(0) {
                            raw = term::RawMode::enable(0, false).ok();
                            let _ = signal::signal(
                                abi::signal::SIGWINCH,
                                signal::Handler::Func(on_winch),
                            );
                        }
                    }
                    if let Some(l) = env::var("LANG") {
                        c.request(
                            id,
                            &Request::Env(String::from("LANG"), String::from(l)),
                            false,
                        );
                    }
                    match &o.command {
                        Some(cmd) => c.request(id, &Request::Exec(cmd.clone()), false),
                        None => c.request(id, &Request::Shell, false),
                    }
                    started = true;
                }
                Event::ChannelOpenFailed(_, why) => {
                    eprintln!("ssh: channel open failed: {why}");
                    break 'outer 255;
                }
                Event::Data(_, d) => {
                    let _ = sshutil::write_fd(1, &d);
                }
                Event::ExtData(_, d) => {
                    let _ = sshutil::write_fd(2, &d);
                }
                Event::ExitStatus(_, code) => status = Some(code as i32),
                Event::ExitSignal(_, sig) => {
                    if !o.quiet {
                        eprintln!("ssh: remote command killed by signal {sig}");
                    }
                    status = Some(255);
                }
                Event::Eof(_) => {}
                Event::Closed(_) => {
                    c.disconnect();
                    let _ = sshutil::write_fd(sock.0, &c.take_output());
                    break 'outer status.unwrap_or(255);
                }
                _ => {}
            }
        }
    };
    drop(raw);
    if want_tty && term::is_tty(0) && !o.quiet && checked {
        eprintln!("Connection to {} closed.", o.host);
    }
    let _ = sys::close(sock.0);
    code
}
