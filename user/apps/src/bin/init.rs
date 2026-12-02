//! init: PID 1. Runs boot self-tests, or boots the system: runs /etc/rc,
//! starts and supervises the services in /etc/services.d, starts (and
//! restarts) the login shell, and reaps orphaned processes.
//!
//! A service is a file /etc/services.d/NAME.conf with `key=value` lines:
//! `exec=` (the command line, required), `description=`, `user=` (run as
//! this user), `enabled=yes|no` (start at boot), `restart=always|on-failure|no`
//! and `log=` (file for its output, default /var/log/NAME.log).
//!
//! `service` talks to init through the Unix socket /run/initctl. Anyone may
//! ask for status; only root may start or stop services or power off.
#![no_std]
#![no_main]

use abi::poll::{PollFd, POLLIN};
use apps::users;
use ulib::net::{self, Addr, Listener};
use ulib::prelude::*;
use ulib::time;

const TEST_PASS_MARKER: &str = "[init] all tests passed";
const SERVICES_DIR: &str = "/etc/services.d";
const CONTROL: &str = "/run/initctl";
/// Grace period between SIGTERM and SIGKILL when stopping.
const STOP_GRACE_MS: u64 = 3000;

fn efault_check() -> bool {
    // A bad pointer must be rejected without harming the kernel.
    // SAFETY: deliberately passes an invalid buffer to the kernel.
    let r = unsafe { sys::syscall6(abi::nr::WRITE, [1, 0x10, 16, 0, 0, 0]) };
    r == -(abi::errno::EFAULT as isize)
}

fn run_tests() -> bool {
    let mut ok = true;
    if efault_check() {
        println!("init: EFAULT check ok");
    } else {
        println!("init: EFAULT check FAILED");
        ok = false;
    }
    for t in ["/bin/forktest", "/bin/selftest"] {
        if !fs::exists(t) {
            continue;
        }
        match process::run(t, &[t]) {
            Ok(0) => {}
            Ok(code) => {
                println!("init: {t} failed with status {code}");
                ok = false;
            }
            Err(e) => {
                println!("init: cannot run {t}: {e}");
                ok = false;
            }
        }
    }
    ok
}

/// Starts `login` (or a pre-authenticated login for `autologin`) in its
/// own session with the console as its controlling terminal.
fn spawn_shell(autologin: Option<&str>) -> Option<u32> {
    match process::fork() {
        Ok(0) => {
            let _ = sys::setsid();
            if let Ok(f) = fs::File::open_with("/dev/console", abi::fcntl::O_RDWR, 0) {
                let fd = f.into_raw();
                for i in 0..3 {
                    let _ = sys::dup2(fd, i);
                }
                if fd > 2 {
                    let _ = sys::close(fd);
                }
            }
            let _ = fs::chdir("/");
            let e = match autologin {
                Some(u) => process::exec("/bin/login", &["login", "-f", u]),
                None => process::exec("/bin/login", &["login"]),
            };
            eprintln!("init: cannot run /bin/login ({e}); starting a root shell");
            let _ = fs::chdir("/root");
            let e = process::exec("/bin/sh", &["-sh"]);
            eprintln!("init: cannot run /bin/sh: {e}");
            process::exit(127);
        }
        Ok(pid) => Some(pid),
        Err(e) => {
            eprintln!("init: fork: {e}");
            None
        }
    }
}

/// Starts the window server (`/bin/wsd`) in its own session when there is
/// a display. Boot argument `init.gui=0` turns this off. Terminals it opens
/// log in as the autologin user (`GUI_USER`), or show a login prompt.
fn spawn_gui(autologin: Option<&str>) -> Option<u32> {
    if !fs::exists("/dev/fb0") || !fs::exists("/bin/wsd") {
        return None;
    }
    match process::fork() {
        Ok(0) => {
            let _ = sys::setsid();
            let _ = fs::chdir("/");
            if let Some(u) = autologin {
                env::set_var("GUI_USER", u);
            }
            let e = process::exec("/bin/wsd", &["wsd"]);
            eprintln!("init: cannot run /bin/wsd: {e}");
            process::exit(127);
        }
        Ok(pid) => Some(pid),
        Err(_) => None,
    }
}

/// Runs the boot script /etc/rc (network set-up and the like).
fn run_rc() {
    if fs::exists("/etc/rc") {
        if let Err(e) = process::run("/bin/sh", &["sh", "/etc/rc"]) {
            eprintln!("init: /etc/rc: {e}");
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Restart {
    Always,
    OnFailure,
    No,
}

struct Service {
    name: String,
    description: String,
    exec: Vec<String>,
    user: Option<String>,
    enabled: bool,
    restart: Restart,
    log: String,
    // State.
    pid: Option<u32>,
    /// Should be running (started and not stopped by request).
    wanted: bool,
    started_at: u64,
    restarts: u32,
    /// Quick failures in a row (exits within two seconds of starting).
    quick_fails: u32,
    retry_at: Option<u64>,
    /// When a stop was requested (SIGKILL follows after the grace period).
    stopping_since: Option<u64>,
    last_exit: Option<i32>,
    failed: bool,
}

/// Splits a command line on white space, keeping 'single' and "double"
/// quoted words together.
fn split_words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote = None;
    let mut have = false;
    for c in s.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                have = true;
            }
            (None, c) if c.is_whitespace() => {
                if have || !cur.is_empty() {
                    out.push(core::mem::take(&mut cur));
                    have = false;
                }
            }
            (None, c) => cur.push(c),
        }
    }
    if have || !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn load_service(name: &str, text: &str) -> Result<Service, String> {
    let mut s = Service {
        name: String::from(name),
        description: String::new(),
        exec: Vec::new(),
        user: None,
        enabled: false,
        restart: Restart::OnFailure,
        log: format!("/var/log/{name}.log"),
        pid: None,
        wanted: false,
        started_at: 0,
        restarts: 0,
        quick_fails: 0,
        retry_at: None,
        stopping_since: None,
        last_exit: None,
        failed: false,
    };
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            return Err(format!("line {}: expected key=value", n + 1));
        };
        let v = v.trim();
        match k.trim() {
            "exec" => s.exec = split_words(v),
            "description" => s.description = String::from(v),
            "user" => s.user = Some(String::from(v)),
            "enabled" => s.enabled = matches!(v, "yes" | "true" | "1"),
            "restart" => {
                s.restart = match v {
                    "always" => Restart::Always,
                    "on-failure" => Restart::OnFailure,
                    "no" => Restart::No,
                    _ => {
                        return Err(format!(
                            "line {}: restart must be always, on-failure or no",
                            n + 1
                        ))
                    }
                }
            }
            "log" => s.log = String::from(v),
            other => return Err(format!("line {}: unknown key '{other}'", n + 1)),
        }
    }
    if s.exec.is_empty() {
        return Err(String::from("no exec= line"));
    }
    Ok(s)
}

struct Supervisor {
    services: Vec<Service>,
}

impl Supervisor {
    fn load() -> Supervisor {
        let mut services = Vec::new();
        let mut names: Vec<String> = fs::read_dir(SERVICES_DIR)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|e| e.name.strip_suffix(".conf").map(String::from))
            .collect();
        names.sort();
        for n in names {
            let path = format!("{SERVICES_DIR}/{n}.conf");
            match fs::read_to_string(&path)
                .map_err(|e| format!("{e}"))
                .and_then(|t| load_service(&n, &t))
            {
                Ok(s) => services.push(s),
                Err(e) => eprintln!("init: {path}: {e}"),
            }
        }
        Supervisor { services }
    }

    fn find(&mut self, name: &str) -> Option<&mut Service> {
        self.services.iter_mut().find(|s| s.name == name)
    }

    fn spawn(s: &mut Service, now: u64) {
        let user = match &s.user {
            Some(u) => match users::by_name(u) {
                Some(u) => Some(u),
                None => {
                    eprintln!("init: {}: no user '{u}'", s.name);
                    s.failed = true;
                    s.wanted = false;
                    return;
                }
            },
            None => None,
        };
        match process::fork() {
            Ok(0) => {
                let _ = sys::setsid();
                if let Ok(f) = fs::File::open_with("/dev/null", abi::fcntl::O_RDWR, 0) {
                    let _ = sys::dup2(f.fd(), 0);
                }
                let _ = fs::mkdir(fs::dirname(&s.log), 0o755);
                if let Ok(f) = fs::File::append(&s.log) {
                    let _ = sys::dup2(f.fd(), 1);
                    let _ = sys::dup2(f.fd(), 2);
                }
                let _ = fs::chdir("/");
                let home = match &user {
                    Some(u) => {
                        if users::become_user(u).is_err() {
                            eprintln!("init: {}: cannot switch to user {}", s.name, u.name);
                            process::exit(126);
                        }
                        u.home.clone()
                    }
                    None => String::from("/root"),
                };
                let env = [String::from("PATH=/bin:/sbin"), format!("HOME={home}")];
                let env: Vec<&str> = env.iter().map(|e| e.as_str()).collect();
                let args: Vec<&str> = s.exec.iter().map(|a| a.as_str()).collect();
                let prog = process::find_in_path(args[0]).unwrap_or_else(|| String::from(args[0]));
                let e = process::exec_env(&prog, &args, &env);
                eprintln!("init: {}: cannot run {}: {e}", s.name, args[0]);
                process::exit(127);
            }
            Ok(pid) => {
                s.pid = Some(pid);
                s.started_at = now;
                s.retry_at = None;
                s.failed = false;
            }
            Err(e) => {
                eprintln!("init: {}: fork: {e}", s.name);
                s.retry_at = Some(now + 1000);
            }
        }
    }

    fn start_enabled(&mut self) {
        let now = time::uptime_ms();
        for s in self.services.iter_mut().filter(|s| s.enabled) {
            s.wanted = true;
            Self::spawn(s, now);
        }
    }

    /// A child exited: returns true if it was a service.
    fn exited(&mut self, pid: u32, status: i32) -> bool {
        let now = time::uptime_ms();
        let Some(s) = self.services.iter_mut().find(|s| s.pid == Some(pid)) else {
            return false;
        };
        s.pid = None;
        let code = process::status_code(status);
        s.last_exit = Some(code);
        if s.stopping_since.take().is_some() || !s.wanted {
            s.wanted = false;
            return true;
        }
        let again = match s.restart {
            Restart::Always => true,
            Restart::OnFailure => code != 0,
            Restart::No => false,
        };
        if !again {
            s.wanted = false;
            s.failed = code != 0;
            return true;
        }
        // Back off when a service keeps dying right after starting.
        if now < s.started_at + 2000 {
            s.quick_fails += 1;
        } else {
            s.quick_fails = 0;
        }
        if s.quick_fails > 5 {
            eprintln!(
                "init: {}: keeps failing (exit status {code}); giving up",
                s.name
            );
            s.wanted = false;
            s.failed = true;
            return true;
        }
        let delay = if s.quick_fails == 0 {
            100
        } else {
            (500u64 << s.quick_fails).min(30_000)
        };
        s.restarts += 1;
        s.retry_at = Some(now + delay);
        true
    }

    /// Restarts that are due and stop escalation.
    fn tick(&mut self) {
        let now = time::uptime_ms();
        for s in &mut self.services {
            if let (Some(t), None, true) = (s.retry_at, s.pid, s.wanted) {
                if now >= t {
                    Self::spawn(s, now);
                }
            }
            if let (Some(since), Some(pid)) = (s.stopping_since, s.pid) {
                if now >= since + STOP_GRACE_MS {
                    let _ = sys::kill(-(pid as i32), abi::signal::SIGKILL);
                    let _ = sys::kill(pid as i32, abi::signal::SIGKILL);
                }
            }
        }
    }

    fn start(&mut self, name: &str) -> Result<String, String> {
        let s = self
            .find(name)
            .ok_or_else(|| format!("{name}: no such service"))?;
        if s.pid.is_some() {
            return Ok(format!("{name}: already running"));
        }
        s.wanted = true;
        s.quick_fails = 0;
        s.stopping_since = None;
        Self::spawn(s, time::uptime_ms());
        match s.pid {
            Some(p) => Ok(format!("{name}: started (pid {p})")),
            None => Err(format!("{name}: could not start")),
        }
    }

    fn stop(&mut self, name: &str) -> Result<String, String> {
        let s = self
            .find(name)
            .ok_or_else(|| format!("{name}: no such service"))?;
        s.wanted = false;
        s.retry_at = None;
        let Some(pid) = s.pid else {
            return Ok(format!("{name}: not running"));
        };
        s.stopping_since = Some(time::uptime_ms());
        // The service runs in its own session: signal the whole group.
        let _ = sys::kill(-(pid as i32), abi::signal::SIGTERM);
        let _ = sys::kill(pid as i32, abi::signal::SIGTERM);
        // Wait (reaping) until it has gone, or the grace period ends.
        let deadline = time::uptime_ms() + STOP_GRACE_MS + 1000;
        while time::uptime_ms() < deadline {
            self.reap_services();
            self.tick();
            if self.find(name).is_none_or(|s| s.pid.is_none()) {
                return Ok(format!("{name}: stopped"));
            }
            let _ = time::sleep_ms(20);
        }
        Err(format!("{name}: did not stop"))
    }

    /// Reaps exited children that are services (others are left for the
    /// main loop).
    fn reap_services(&mut self) {
        let pids: Vec<u32> = self.services.iter().filter_map(|s| s.pid).collect();
        for p in pids {
            if let Ok((got, status)) = sys::wait4(p as i32, abi::wait::WNOHANG) {
                if got == p {
                    self.exited(p, status);
                }
            }
        }
    }

    fn status_line(s: &Service, now: u64) -> String {
        let state = match (s.pid, s.failed) {
            (Some(p), _) if s.stopping_since.is_some() => format!("stopping (pid {p})"),
            (Some(p), _) => {
                let up = (now.saturating_sub(s.started_at)) / 1000;
                format!("running (pid {p}, up {up}s, restarts {})", s.restarts)
            }
            (None, true) => format!("failed (exit status {})", s.last_exit.unwrap_or(-1)),
            (None, false) if s.retry_at.is_some() && s.wanted => String::from("restarting"),
            _ => String::from("stopped"),
        };
        let boot = if s.enabled { "enabled" } else { "disabled" };
        format!("{:<12} {:<9} {state}", s.name, boot)
    }

    fn stop_all(&mut self) {
        let names: Vec<String> = self
            .services
            .iter()
            .rev()
            .filter(|s| s.pid.is_some())
            .map(|s| s.name.clone())
            .collect();
        for n in names {
            let _ = self.stop(&n);
        }
    }
}

/// Handles one control connection: a request line in, a reply out. The
/// reply's first line is `OK`, `ERR` or `STOPPED` (status of a service
/// that is not running).
fn handle_control(sup: &mut Supervisor, conn: &net::Stream) -> Option<i32> {
    let _ = net::set_recv_timeout(conn.0, 2000);
    let mut req = Vec::new();
    let mut buf = [0u8; 256];
    while !req.contains(&b'\n') && req.len() < 1024 {
        match conn.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => req.extend_from_slice(&buf[..n]),
        }
    }
    let line = String::from_utf8_lossy(&req).into_owned();
    let words: Vec<&str> = line.split_whitespace().collect();
    let root = net::peer_cred(conn.0).is_ok_and(|c| c.1 == 0);
    let mut power = None;
    let reply = match words.as_slice() {
        ["list"] => {
            let now = time::uptime_ms();
            let mut o = String::from("OK\n");
            for s in &sup.services {
                o.push_str(&Supervisor::status_line(s, now));
                o.push('\n');
            }
            o
        }
        ["status", name] => match sup.services.iter().find(|s| s.name == *name) {
            Some(s) => {
                let head = if s.pid.is_some() { "OK" } else { "STOPPED" };
                let mut o = format!(
                    "{head}\n{}\n",
                    Supervisor::status_line(s, time::uptime_ms())
                );
                if !s.description.is_empty() {
                    o.push_str(&format!("  {}\n", s.description));
                }
                o.push_str(&format!(
                    "  exec: {}\n  log:  {}\n",
                    s.exec.join(" "),
                    s.log
                ));
                o
            }
            None => format!("ERR\n{name}: no such service\n"),
        },
        ["start" | "stop" | "restart" | "reload" | "poweroff" | "reboot", ..] if !root => {
            String::from("ERR\npermission denied (only root may do that)\n")
        }
        ["start", name] => match sup.start(name) {
            Ok(m) => format!("OK\n{m}\n"),
            Err(m) => format!("ERR\n{m}\n"),
        },
        ["stop", name] => match sup.stop(name) {
            Ok(m) => format!("OK\n{m}\n"),
            Err(m) => format!("ERR\n{m}\n"),
        },
        ["restart", name] => match sup.stop(name).and_then(|_| sup.start(name)) {
            Ok(m) => format!("OK\n{m}\n"),
            Err(m) => format!("ERR\n{m}\n"),
        },
        ["reload"] => {
            // Re-read the files; running services keep running.
            let mut fresh = Supervisor::load();
            for f in &mut fresh.services {
                if let Some(old) = sup.services.iter().find(|o| o.name == f.name) {
                    f.pid = old.pid;
                    f.wanted = old.wanted;
                    f.started_at = old.started_at;
                    f.restarts = old.restarts;
                }
            }
            for old in &sup.services {
                if old.pid.is_some() && !fresh.services.iter().any(|f| f.name == old.name) {
                    eprintln!(
                        "init: {}: removed but still running (pid {:?})",
                        old.name, old.pid
                    );
                }
            }
            *sup = fresh;
            format!("OK\n{} services\n", sup.services.len())
        }
        ["poweroff"] => {
            power = Some(abi::reboot::CMD_POWER_OFF);
            String::from("OK\npowering off\n")
        }
        ["reboot"] => {
            power = Some(abi::reboot::CMD_RESTART);
            String::from("OK\nrebooting\n")
        }
        _ => format!("ERR\nunknown request: {}\n", line.trim()),
    };
    let _ = conn.write_all(reply.as_bytes());
    power.map(|p| p as i32)
}

fn open_control() -> Option<Listener> {
    let _ = fs::mkdir("/run", 0o755);
    let _ = fs::remove_file(CONTROL);
    match Listener::bind(&Addr::Unix(String::from(CONTROL))) {
        Ok(l) => {
            // Everyone may connect; init checks who is asking.
            let _ = fs::chmod(CONTROL, 0o666);
            Some(l)
        }
        Err(e) => {
            eprintln!("init: {CONTROL}: {e}");
            None
        }
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let test_mode = env::args().iter().any(|a| a == "test=1" || a == "test");
    let autologin: Option<String> = env::args()
        .iter()
        .find_map(|a| a.strip_prefix("autologin=").map(String::from));
    println!("init: hello from user space (pid {})", sys::getpid());
    run_rc();
    if test_mode {
        if run_tests() {
            println!("{TEST_PASS_MARKER}");
        } else {
            println!("[init] tests FAILED");
        }
        let _ = sys::reboot(abi::reboot::CMD_POWER_OFF);
        return 0;
    }
    let ctl = open_control();
    let mut sup = Supervisor::load();
    sup.start_enabled();
    if let Ok(motd) = fs::read_to_string("/etc/motd") {
        print!("{motd}");
    }
    let mut shell = spawn_shell(autologin.as_deref());
    let gui_enabled = !env::args().iter().any(|a| a == "gui=0");
    let mut gui = if gui_enabled {
        spawn_gui(autologin.as_deref())
    } else {
        None
    };
    let mut gui_restarts = 0;
    loop {
        // Control requests (or a quarter second of nothing).
        if let Some(l) = &ctl {
            let mut p = [PollFd {
                fd: l.0,
                events: POLLIN,
                revents: 0,
            }];
            if matches!(sys::poll(&mut p, 250), Ok(n) if n > 0) {
                if let Ok((conn, _)) = l.accept() {
                    if let Some(cmd) = handle_control(&mut sup, &conn) {
                        drop(conn);
                        sup.stop_all();
                        sys::sync();
                        let _ = sys::reboot(cmd as u32);
                    }
                }
            }
        } else {
            let _ = time::sleep_ms(250);
        }
        // Reap: services, the login shell and orphans.
        while let Ok((pid, status)) = sys::wait4(-1, abi::wait::WNOHANG) {
            if pid == 0 {
                break;
            }
            if sup.exited(pid, status) {
                continue;
            }
            if Some(pid) == gui {
                // Restart the window server a few times if it dies.
                gui_restarts += 1;
                gui = if gui_restarts <= 3 {
                    spawn_gui(autologin.as_deref())
                } else {
                    None
                };
            }
            if Some(pid) == shell {
                if autologin.is_some() {
                    println!("init: shell exited; starting a new one");
                }
                shell = spawn_shell(autologin.as_deref());
            }
        }
        sup.tick();
    }
}
