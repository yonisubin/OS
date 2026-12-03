//! rux-emu: boot Rux32 in the built-in RV32 emulator.
//!
//!   rux-emu [--disk disk.img] [--append "args"] [--mem MiB]
//!           [--no-net] [--hostfwd tcp:[ADDR]:HOSTPORT-:GUESTPORT]
//!           [--display WxH] [--input-script FILE] [--screenshot FILE] kernel.elf
//!
//! The console is the terminal (raw mode when interactive). Quit with
//! Ctrl-A then X. Disk writes are saved back to the image file. The guest
//! has a network card connected to a built-in gateway that reaches the
//! internet through the host's sockets (see `hostnet.rs`).
//!
//! `--display` adds a virtio GPU, keyboard and tablet. There is no window
//! yet: `--input-script` plays timed input events (see
//! `rux_emu_core::script`) and `--screenshot` saves the screen as a PPM
//! image when the machine stops.

mod hostfs;
mod hostnet;

use rux_emu_core::script::{self, Step};
use rux_emu_core::{Config, Machine, RunState};
use std::io::{IsTerminal, Read, Write};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn usage() -> ! {
    eprintln!(
        "usage: rux-emu --user prog [args]\n       \
         rux-emu [--disk disk.img] [--append \"args\"] [--mem MiB] [--timeout secs]\n               \
         [--no-net] [--hostfwd tcp:[addr]:hostport-:guestport]\n               \
         [--display WxH] [--input-script file] [--screenshot file.ppm] kernel.elf"
    );
    std::process::exit(2);
}

struct RawTerminal(bool);

impl RawTerminal {
    fn enable() -> RawTerminal {
        let tty = std::io::stdin().is_terminal();
        if tty {
            let _ = std::process::Command::new("stty")
                .args(["raw", "-echo"])
                .stdin(std::process::Stdio::inherit())
                .status();
        }
        RawTerminal(tty)
    }
}

impl Drop for RawTerminal {
    fn drop(&mut self) {
        if self.0 {
            let _ = std::process::Command::new("stty")
                .arg("sane")
                .stdin(std::process::Stdio::inherit())
                .status();
        }
    }
}

/// `rux-emu --user prog [args...]`: run one Rux32 program in user mode.
fn user_mode(args: &[String]) -> ! {
    let Some(prog) = args.first() else { usage() };
    let elf = std::fs::read(prog).unwrap_or_else(|e| {
        eprintln!("rux-emu: {prog}: {e}");
        std::process::exit(1)
    });
    let mut stdin = Vec::new();
    if !std::io::stdin().is_terminal() {
        let _ = std::io::stdin().read_to_end(&mut stdin);
    }
    let argv: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let r = rux_emu_core::user::run_user_program(&elf, &argv, &stdin, 2_000_000_000);
    let _ = std::io::stdout().write_all(&r.stdout);
    let _ = std::io::stderr().write_all(&r.stderr);
    if let Some(e) = r.error {
        eprintln!("rux-emu: {e}");
        std::process::exit(125);
    }
    std::process::exit(r.exit_code)
}

fn main() {
    let all: Vec<String> = std::env::args().skip(1).collect();
    if all.first().map(|s| s.as_str()) == Some("--user") {
        user_mode(&all[1..]);
    }
    let mut args = std::env::args().skip(1);
    let mut disk_path = None;
    let mut append = String::new();
    let mut mem = 128u32;
    let mut kernel_path = None;
    let mut timeout: Option<f64> = None;
    let mut display: Option<(u32, u32)> = None;
    let mut script_path = None;
    let mut screenshot_path: Option<String> = None;
    let mut net = true;
    let mut share: Option<String> = None;
    let mut forwards = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--display" => {
                let v = args.next().unwrap_or_else(|| usage());
                display = Some(
                    v.split_once('x')
                        .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
                        .unwrap_or_else(|| usage()),
                );
            }
            "--input-script" => script_path = Some(args.next().unwrap_or_else(|| usage())),
            "--screenshot" => screenshot_path = Some(args.next().unwrap_or_else(|| usage())),
            "--no-net" => net = false,
            "--share" => share = Some(args.next().unwrap_or_else(|| usage())),
            "--hostfwd" => {
                let spec = args.next().unwrap_or_else(|| usage());
                match hostnet::parse_hostfwd(&spec) {
                    Ok(f) => forwards.push(f),
                    Err(e) => {
                        eprintln!("rux-emu: {e}");
                        std::process::exit(2);
                    }
                }
            }
            "--disk" => disk_path = Some(args.next().unwrap_or_else(|| usage())),
            "--append" => append = args.next().unwrap_or_else(|| usage()),
            "--timeout" => timeout = args.next().and_then(|t| t.parse().ok()),
            "--mem" => {
                mem = args
                    .next()
                    .and_then(|m| m.parse().ok())
                    .unwrap_or_else(|| usage())
            }
            "-h" | "--help" => usage(),
            _ if kernel_path.is_none() => kernel_path = Some(a),
            _ => usage(),
        }
    }
    let kernel_path = kernel_path.unwrap_or_else(|| usage());
    let kernel = std::fs::read(&kernel_path).unwrap_or_else(|e| {
        eprintln!("rux-emu: {kernel_path}: {e}");
        std::process::exit(1)
    });
    let mut disk = disk_path.as_ref().map(|p| {
        std::fs::read(p).unwrap_or_else(|e| {
            eprintln!("rux-emu: {p}: {e}");
            std::process::exit(1)
        })
    });

    let steps: Vec<Step> = match &script_path {
        Some(p) => {
            let text = std::fs::read_to_string(p).unwrap_or_else(|e| {
                eprintln!("rux-emu: {p}: {e}");
                std::process::exit(1)
            });
            script::parse(&text).unwrap_or_else(|e| {
                eprintln!("rux-emu: {p}: {e}");
                std::process::exit(1)
            })
        }
        None => Vec::new(),
    };
    if (script_path.is_some() || screenshot_path.is_some()) && display.is_none() {
        display = Some((640, 480));
    }
    let shoot = |m: &Machine, path: &str| {
        if let Some(img) = m.screenshot_ppm() {
            if let Err(e) = std::fs::write(path, img) {
                eprintln!("\r\nrux-emu: {path}: {e}");
            }
        }
    };

    // Keyboard input thread.
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin();
        let mut buf = [0u8; 256];
        loop {
            match stdin.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });

    let mut backend: Option<Box<dyn rux_emu_core::netgw::Backend>> = if net {
        match hostnet::HostBackend::new(&forwards) {
            Ok(b) => Some(Box::new(b)),
            Err(e) => {
                eprintln!("rux-emu: {e}");
                std::process::exit(1);
            }
        }
    } else {
        None
    };

    let raw = RawTerminal::enable();
    let start = Instant::now();
    let mut out = std::io::stdout();
    let mut ctrl_a = false;
    let mut next_step = 0; // scripts keep their timeline across reboots
    let mut base_ms = 0u64; // start of the current stretch (after a `wait`)
    let mut console_tail: Vec<u8> = Vec::new();
    'boot: loop {
        let cfg = Config {
            kernel: kernel.clone(),
            disk: disk.clone(),
            bootargs: append.clone(),
            ram_mb: mem,
            display,
            net,
            share: share.is_some(),
        };
        let mut m = Machine::new(&cfg).unwrap_or_else(|e| {
            drop(RawTerminal(false));
            eprintln!("rux-emu: cannot load kernel: {e:?}");
            std::process::exit(1)
        });
        if let Some(b) = backend.take() {
            m.set_net_backend(b);
        }
        if let Some(dir) = &share {
            match hostfs::HostDir::new(dir) {
                Ok(h) => m.set_share(Box::new(h)),
                Err(e) => {
                    drop(RawTerminal(false));
                    eprintln!("rux-emu: {e}");
                    std::process::exit(1);
                }
            }
        }
        let save = |m: &mut Machine| {
            if let Some(p) = &disk_path {
                let dirty = m.take_dirty_sectors();
                if dirty.is_empty() {
                    return;
                }
                if let Ok(mut f) = std::fs::OpenOptions::new().write(true).open(p) {
                    use std::io::Seek;
                    for s in dirty {
                        let o = s as usize * 512;
                        let _ = f.seek(std::io::SeekFrom::Start(o as u64));
                        let _ = f.write_all(&m.disk()[o..o + 512]);
                    }
                }
            }
        };
        let finish = |m: &Machine| {
            if let Some(p) = &screenshot_path {
                shoot(m, p);
            }
        };
        loop {
            // Scripted input that is due.
            let now_ms = start.elapsed().as_millis() as u64;
            while let Some(s) = steps.get(next_step).filter(|s| base_ms + s.at_ms <= now_ms) {
                if let script::Action::WaitOutput(text) = &s.action {
                    let found = console_tail
                        .windows(text.len().max(1))
                        .any(|w| w == text.as_bytes());
                    if !found {
                        break;
                    }
                    console_tail.clear();
                    base_ms = now_ms;
                }
                if let Some(path) = script::apply(&mut m, &s.action) {
                    shoot(&m, &path);
                }
                next_step += 1;
            }
            // Input.
            let mut wait = Duration::ZERO;
            loop {
                let msg = if wait.is_zero() {
                    rx.try_recv().ok()
                } else {
                    rx.recv_timeout(wait).ok()
                };
                let Some(bytes) = msg else { break };
                wait = Duration::ZERO;
                let mut fwd = Vec::new();
                for &b in &bytes {
                    if ctrl_a {
                        ctrl_a = false;
                        if b == b'x' || b == b'X' {
                            save(&mut m);
                            finish(&m);
                            drop(raw);
                            println!("\r\nrux-emu: terminated");
                            return;
                        }
                        fwd.push(1);
                    }
                    if b == 1 && raw.0 {
                        ctrl_a = true;
                    } else {
                        fwd.push(b);
                    }
                }
                m.push_input(&fwd);
            }
            if timeout.is_some_and(|t| start.elapsed().as_secs_f64() > t) {
                save(&mut m);
                finish(&m);
                drop(raw);
                eprintln!("\r\nrux-emu: timed out");
                std::process::exit(124);
            }
            let mono = start.elapsed().as_nanos() as u64;
            let real = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0);
            let state = m.run(200_000, mono, real);
            let o = m.take_output();
            if !o.is_empty() {
                if steps
                    .iter()
                    .any(|s| matches!(s.action, script::Action::WaitOutput(_)))
                {
                    console_tail.extend_from_slice(&o);
                    let len = console_tail.len();
                    if len > 8192 {
                        console_tail.drain(..len - 8192);
                    }
                }
                let _ = out.write_all(&o);
                let _ = out.flush();
            }
            // Write disk changes back promptly so the image file is always
            // up to date (cheap: only dirty sectors).
            save(&mut m);
            match state {
                RunState::Running => {}
                RunState::Idle { wake_at_ns } => {
                    let now = start.elapsed().as_nanos() as u64;
                    let mut wake = wake_at_ns;
                    if let Some(s) = steps
                        .get(next_step)
                        .filter(|s| !matches!(s.action, script::Action::WaitOutput(_)))
                    {
                        wake = wake.min((base_ms + s.at_ms) * 1_000_000);
                    }
                    let d = Duration::from_nanos(wake.saturating_sub(now).min(50_000_000));
                    // Sleep until the next timer event or keyboard input.
                    if let Ok(bytes) = rx.recv_timeout(d) {
                        m.push_input(&bytes);
                    }
                }
                RunState::PowerOff => {
                    save(&mut m);
                    finish(&m);
                    break 'boot;
                }
                RunState::Reboot => {
                    save(&mut m);
                    backend = m.take_net_backend();
                    if disk.is_some() {
                        disk = Some(m.disk().to_vec());
                    }
                    continue 'boot;
                }
            }
        }
    }
}
