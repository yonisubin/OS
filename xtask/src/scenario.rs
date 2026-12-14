//! Scripted shell scenarios driven over the serial console.
//!
//! File format (`tests/scenarios/*.txt`):
//!   `# ...`        comment
//!   `> command`    wait for the prompt, then type a command line
//!   `< text`       wait until `text` appears in the output since the last command
//!   `!< text`      fail if `text` appeared since the last command (checked at
//!                  the next prompt)
//!   `^C` / `^Z` / `^D`  send a control character
//!   `~ secs`       pause (e.g. to let a job start before sending ^C)
//!   `= prompt`     wait for the shell prompt
//!   `@qemu ...`    a line that only applies on QEMU (needs its network)
//!   `@tls ...`     a line that needs the host's HTTPS test servers
//!                  (skipped when the host has no `openssl`)
//!   `@net ...`     a line that reaches the public internet, run only
//!                  with RUX32_NET_EXTERNAL=1
//!   `?hostfile PATH TEXT`  the file PATH in the shared folder (on the
//!                  host) must contain TEXT
//!   `?get PATH TEXT`  the host fetches PATH from the guest's port 8080
//!                  (forwarded) and expects TEXT in the reply
//!   `@ssh ...`     a line that needs the host's OpenSSH client
//!   `?ssh CMD => TEXT`  the host's ssh runs CMD in the guest (as `user`,
//!                  with the key served at /testkey.pub, through the
//!                  port forwarded to 22); the output must contain TEXT
//!
//! `{{HTTP}}` in a line becomes the host test server's address as seen
//! from the guest, `{{BIG_SHA256}}` the checksum of its /big.bin.

use crate::{fail, qemu, root, using_emu, Machine};
use std::io::{Read, Write};
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const PROMPT: &str = "$ ";
/// Per-step timeout; RUX32_STEP_TIMEOUT (seconds) overrides it.
fn step_timeout() -> Duration {
    let secs = std::env::var("RUX32_STEP_TIMEOUT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(30);
    Duration::from_secs(secs)
}

struct Console {
    child: std::process::Child,
    out: Arc<Mutex<Vec<u8>>>,
    stdin: std::process::ChildStdin,
    /// Output offset where the current command's output starts.
    mark: usize,
}

impl Console {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.out.lock().unwrap()).replace('\r', "")
    }

    fn since_mark(&self) -> String {
        let all = self.out.lock().unwrap();
        String::from_utf8_lossy(&all[self.mark.min(all.len())..]).replace('\r', "")
    }

    fn wait_for(&mut self, what: &str, ctx: &str) {
        let start = Instant::now();
        while start.elapsed() < step_timeout() {
            if self.since_mark().contains(what) {
                return;
            }
            if self.text().contains("KERNEL PANIC") {
                self.dump_and_fail(&format!("{ctx}: kernel panic"));
            }
            thread::sleep(Duration::from_millis(20));
        }
        self.dump_and_fail(&format!("{ctx}: timed out waiting for {what:?}"));
    }

    fn wait_prompt(&mut self, ctx: &str) {
        // The prompt must appear after the mark and be the last output.
        let start = Instant::now();
        while start.elapsed() < step_timeout() {
            let s = self.since_mark();
            if s.ends_with(PROMPT) {
                return;
            }
            if self.text().contains("KERNEL PANIC") {
                self.dump_and_fail(&format!("{ctx}: kernel panic"));
            }
            thread::sleep(Duration::from_millis(20));
        }
        self.dump_and_fail(&format!("{ctx}: timed out waiting for the prompt"));
    }

    fn send(&mut self, bytes: &[u8]) {
        self.mark = self.out.lock().unwrap().len();
        self.stdin.write_all(bytes).unwrap();
        self.stdin.flush().unwrap();
    }

    /// Moves the mark past the terminal's echo of the line just typed, so
    /// expectations only match the command's own output.
    fn skip_echo(&mut self, ctx: &str) {
        let start = Instant::now();
        while start.elapsed() < step_timeout() {
            let all = self.out.lock().unwrap();
            if let Some(i) = all[self.mark.min(all.len())..]
                .iter()
                .position(|&b| b == b'\n')
            {
                self.mark += i + 1;
                return;
            }
            drop(all);
            thread::sleep(Duration::from_millis(10));
        }
        self.dump_and_fail(&format!("{ctx}: command was not echoed"));
    }

    fn dump_and_fail(&mut self, msg: &str) -> ! {
        // Show what the guest is doing: interrupt the stuck command and
        // list the processes (best effort; the guest may be wedged).
        if !self.text().contains("KERNEL PANIC") {
            // Ctrl-] makes the kernel print its task table.
            let _ = self.stdin.write_all(&[0x1d]);
            let _ = self.stdin.flush();
            thread::sleep(Duration::from_millis(500));
            let _ = self.stdin.write_all(&[3]);
            let _ = self.stdin.flush();
            thread::sleep(Duration::from_secs(1));
            let _ = self
                .stdin
                .write_all(b"\necho '--- diagnostics'; ps -ef; cat /proc/loadavg\n");
            let _ = self.stdin.flush();
            thread::sleep(Duration::from_secs(4));
        }
        // Never leave QEMU running (it would keep the disk image locked).
        let _ = std::process::Command::new("kill")
            .arg(self.child.id().to_string())
            .status();
        let log = root().join("target").join("serial.log");
        let _ = std::fs::write(&log, self.text());
        let tail: Vec<String> = self
            .text()
            .lines()
            .rev()
            .take(60)
            .map(String::from)
            .collect();
        eprintln!("---- last console lines ----");
        for l in tail.iter().rev() {
            eprintln!("{l}");
        }
        fail(&format!("{msg} (full log: {})", log.display()));
    }
}

pub fn run_all_with(kernel: &Path, disk: Option<&Path>, dir: &Path) {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "txt"))
        .collect();
    files.sort();
    // RUX32_SCENARIO=name runs only matching files.
    if let Ok(only) = std::env::var("RUX32_SCENARIO") {
        files.retain(|f| f.to_string_lossy().contains(&only));
    }

    let testnet = crate::hostnet::TestNet::start();
    // The shared folder (9P tag `host`, mounted at /mnt/host by /etc/rc).
    let share_dir = crate::out_dir().join("share");
    let _ = std::fs::remove_dir_all(&share_dir);
    std::fs::create_dir_all(share_dir.join("docs")).unwrap();
    std::fs::write(share_dir.join("from-host.txt"), "written on the host\n").unwrap();
    std::fs::write(share_dir.join("docs/notes.md"), "# notes\n").unwrap();
    let net_opts = testnet.qemu_opts();
    let mut child = qemu(&Machine {
        kernel,
        disk,
        append: "init.autologin=root",
        net_opts: &net_opts,
        share: Some(&share_dir),
    })
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::inherit())
    .spawn()
    .unwrap_or_else(|e| fail(&format!("could not start qemu: {e}")));
    let mut stdout = child.stdout.take().unwrap();
    let out = Arc::new(Mutex::new(Vec::new()));
    let o2 = out.clone();
    thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = stdout.read(&mut buf) {
            if n == 0 {
                break;
            }
            o2.lock().unwrap().extend_from_slice(&buf[..n]);
        }
    });
    let stdin = child.stdin.take().unwrap();
    let mut con = Console {
        child,
        out,
        stdin,
        mark: 0,
    };
    con.wait_prompt("boot");

    let mut total = 0;
    for f in &files {
        let name = f.file_name().unwrap().to_string_lossy().to_string();
        let script = std::fs::read_to_string(f).unwrap();
        let mut steps = 0;
        let mut forbidden: Vec<String> = Vec::new();
        for (ln, line) in script.lines().enumerate() {
            let ctx = format!("{name}:{}", ln + 1);
            let line = line.trim_end();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            // `@qemu ` lines need QEMU's devices (e.g. its network).
            let line = match line.strip_prefix("@qemu ") {
                Some(_) if using_emu() => continue,
                Some(rest) => rest,
                None => line,
            };
            let line = match line.strip_prefix("@net ") {
                Some(_) if std::env::var("RUX32_NET_EXTERNAL").as_deref() != Ok("1") => continue,
                Some(rest) => rest,
                None => line,
            };
            let line = match line.strip_prefix("@tls ") {
                Some(_) if testnet.tls.is_none() => continue,
                Some(rest) => rest,
                None => line,
            };
            let line = match line.strip_prefix("@ssh ") {
                Some(_) if testnet.ssh_key.is_none() => continue,
                Some(rest) => rest,
                None => line,
            };
            let expanded = testnet.expand(line);
            let line = expanded.as_str();
            if let Some(keys) = line.strip_prefix(">>> ") {
                // Raw keys sent immediately (to a running program).
                con.send(&unescape_keys(keys));
            } else if let Some(keys) = line.strip_prefix(">> ") {
                // Raw key presses (with \\e \\r \\t \\xNN escapes), for
                // testing the line editor. The echo is not skipped.
                con.wait_prompt(&ctx);
                con.send(&unescape_keys(keys));
                steps += 1;
            } else if let Some(cmd) = line.strip_prefix("> ") {
                // No type-ahead: the previous command must have finished.
                con.wait_prompt(&ctx);
                for f in forbidden.drain(..) {
                    if con.since_mark().contains(&f) {
                        con.dump_and_fail(&format!("{ctx}: unexpected output {f:?}"));
                    }
                }
                con.send(format!("{cmd}\n").as_bytes());
                con.skip_echo(&ctx);
                steps += 1;
            } else if let Some(text) = line.strip_prefix("< ") {
                con.wait_for(text, &ctx);
            } else if let Some(text) = line.strip_prefix("!< ") {
                forbidden.push(text.to_string());
            } else if line == "= prompt" {
                con.wait_prompt(&ctx);
                for f in forbidden.drain(..) {
                    if con.since_mark().contains(&f) {
                        con.dump_and_fail(&format!("{ctx}: unexpected output {f:?}"));
                    }
                }
            } else if let Some(rest) = line.strip_prefix("?hostfile ") {
                // A file in the shared folder must contain TEXT.
                let (path, want) = rest.split_once(' ').unwrap_or((rest, ""));
                let start = Instant::now();
                loop {
                    let got = std::fs::read_to_string(share_dir.join(path));
                    match got {
                        Ok(t) if t.contains(want) => break,
                        r if start.elapsed() > step_timeout() => con.dump_and_fail(&format!(
                            "{ctx}: host file {path}: {r:?} does not contain {want:?}"
                        )),
                        _ => thread::sleep(Duration::from_millis(200)),
                    }
                }
            } else if let Some(rest) = line.strip_prefix("?ssh ") {
                // `?ssh COMMAND => TEXT`: the host's ssh runs COMMAND in
                // the guest; its output must contain TEXT.
                let (cmd, want) = rest.split_once(" => ").unwrap_or((rest, ""));
                let start = Instant::now();
                loop {
                    match testnet.ssh_to_guest(cmd) {
                        Ok(out) if out.contains(want) => break,
                        r if start.elapsed() > step_timeout() => {
                            con.dump_and_fail(&format!("{ctx}: ssh {cmd:?} from the host: {r:?}"))
                        }
                        _ => thread::sleep(Duration::from_millis(500)),
                    }
                }
            } else if let Some(rest) = line.strip_prefix("?get ") {
                let (path, want) = rest.split_once(' ').unwrap_or((rest, ""));
                let start = Instant::now();
                loop {
                    match testnet.get_from_guest(path) {
                        Ok(body) if body.contains(want) => break,
                        r if start.elapsed() > step_timeout() => {
                            con.dump_and_fail(&format!("{ctx}: GET {path} from the guest: {r:?}"))
                        }
                        _ => thread::sleep(Duration::from_millis(200)),
                    }
                }
            } else if let Some(secs) = line.strip_prefix("~ ") {
                let s: f64 = secs.trim().parse().unwrap_or(1.0);
                thread::sleep(Duration::from_secs_f64(s));
            } else if let Some(c) = line.strip_prefix('^') {
                let b = c.as_bytes()[0] & 0x1f;
                con.send(&[b]);
            } else {
                fail(&format!("{ctx}: bad scenario line {line:?}"));
            }
        }
        con.wait_prompt(&format!("{name}: end"));
        println!("scenario {name}: ok ({steps} commands)");
        total += 1;
    }
    let _ = con.child.kill();
    let _ = con.child.wait();
    println!("{total} scenario files passed");
}

/// Decodes `\e`, `\r`, `\n`, `\t`, `\\` and `\xNN` in a `>>` line.
fn unescape_keys(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() {
            i += 1;
            match b[i] {
                b'e' => out.push(0x1b),
                b'r' => out.push(b'\r'),
                b'n' => out.push(b'\n'),
                b't' => out.push(b'\t'),
                b'x' if i + 2 < b.len() + 1 => {
                    let h = std::str::from_utf8(&b[i + 1..(i + 3).min(b.len())]).unwrap_or("0");
                    out.push(u8::from_str_radix(h, 16).unwrap_or(0));
                    i += 2;
                }
                c => out.push(c),
            }
        } else {
            out.push(b[i]);
        }
        i += 1;
    }
    out
}
