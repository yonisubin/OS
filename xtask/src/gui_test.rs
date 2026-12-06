//! End-to-end test of the graphical desktop on rux-emu.
//!
//! Boots with a 640x480 display and the GUI started by init, then:
//! - runs `guitest` on the serial console (kernel features the GUI uses);
//! - types a command into the GUI terminal (keyboard -> wsd -> term ->
//!   pty -> shell) and checks its effect from the serial console;
//! - opens "About Rux32" from the panel's menu with the mouse and checks
//!   that it runs;
//! - starts the widget gallery: types into a text field, opens a modal
//!   dialog with a shortcut and answers it from the keyboard, then copies
//!   the field's text and reads the clipboard back with `clip -o`;
//! - snaps the gallery to the left half with Super+Left, switches to
//!   workspace 2 and back with Ctrl+Alt+arrows, restores it with
//!   Super+Down, checked with `wmctl`;
//! - asks `open -l` which application opens a text file, then in the file
//!   manager selects all (Ctrl+A), copies and pastes in the same folder
//!   (a numbered copy), and moves both files to the Trash (Delete);
//! - opens Settings, closes it with Alt+F4, and sets a green accent with
//!   `settings -s`, which every window must pick up at once;
//! - locks the screen with Super+L and unlocks it with the password,
//!   posts a notification with `notify-send` and saves a screenshot;
//! - checks the final screenshot for the panel, a terminal and the window.

use crate::{check, fail, out_dir, root};
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const W: usize = 640;
const H: usize = 480;

const SCRIPT: &str = "\
0 wait wsd:
15000 type echo typed-ok > /tmp/gui-typed\\n
25000 type echo typed-ok > /tmp/gui-typed\\n
35000 type echo typed-ok > /tmp/gui-typed\\n
45000 click 40 462
48000 click 60 415
60000 click 40 462
63000 click 60 415
64000 wait gallery: ready
3000 type Ada\\n
5000 key 29 1
5050 key 32 1
5100 key 32 0
5150 key 29 0
8000 key 28 1
8050 key 28 0
11000 key 29 1
11050 key 30 1
11100 key 30 0
11150 key 46 1
11200 key 46 0
11250 key 29 0
20000 key 125 1
20050 key 105 1
20100 key 105 0
20150 key 125 0
32000 key 29 1
32050 key 56 1
32100 key 106 1
32150 key 106 0
32200 key 56 0
32250 key 29 0
56000 key 29 1
56050 key 56 1
56100 key 105 1
56150 key 105 0
56200 key 56 0
56250 key 29 0
64000 key 125 1
64050 key 108 1
64100 key 108 0
64150 key 125 0
0 wait files: ready
4000 key 29 1
4050 key 30 1
4100 key 30 0
4150 key 46 1
4200 key 46 0
4250 key 29 0
6000 key 29 1
6050 key 47 1
6100 key 47 0
6150 key 29 0
14000 key 29 1
14050 key 30 1
14100 key 30 0
14150 key 29 0
15000 key 111 1
15050 key 111 0
22000 key 56 1
22050 key 62 1
22100 key 62 0
22150 key 56 0
0 wait settings: ready
6000 key 56 1
6050 key 62 1
6100 key 62 0
6150 key 56 0
20000 key 125 1
20050 key 38 1
20100 key 38 0
20150 key 125 0
24000 type rux32\\n
";

struct Guest {
    stdin: std::process::ChildStdin,
    out: Arc<Mutex<String>>,
}

impl Guest {
    fn send(&mut self, s: &str) {
        let _ = self.stdin.write_all(s.as_bytes());
        let _ = self.stdin.flush();
    }

    fn len(&self) -> usize {
        self.out.lock().unwrap().len()
    }

    /// Waits until `text` appears after byte offset `from`.
    fn wait(&self, from: usize, text: &str, secs: u64) -> bool {
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(secs) {
            if self
                .out
                .lock()
                .unwrap()
                .get(from..)
                .is_some_and(|s| s.contains(text))
            {
                return true;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        false
    }

    /// Sends `cmd` every few seconds until `text` appears in its output.
    fn poll(&mut self, cmd: &str, text: &str, secs: u64) -> bool {
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(secs) {
            let from = self.len();
            self.send(cmd);
            if self.wait(from + cmd.len(), text, 5) {
                return true;
            }
        }
        false
    }
}

fn pixel(img: &[u8], x: usize, y: usize) -> (u8, u8, u8) {
    let o = (y * W + x) * 3;
    (img[o], img[o + 1], img[o + 2])
}

fn count(img: &[u8], c: (u8, u8, u8)) -> usize {
    img.chunks_exact(3)
        .filter(|p| (p[0], p[1], p[2]) == c)
        .count()
}

pub fn run(kernel: &std::path::Path, files: &[(String, u16, Vec<u8>)]) {
    check(
        crate::cargo()
            .args(["build", "--package", "rux-emu", "--release"])
            .status(),
        "rux-emu build",
    );
    let dir = out_dir();
    let img = dir.join("gui-test-disk.img");
    crate::make_image(&img, files);
    let script = dir.join("gui-test.script");
    std::fs::write(&script, SCRIPT).unwrap();
    let shot = dir.join("gui-test.ppm");
    let _ = std::fs::remove_file(&shot);
    let exe = root().join("target/release").join(if cfg!(windows) {
        "rux-emu.exe"
    } else {
        "rux-emu"
    });
    let mut child = Command::new(exe)
        .arg("--disk")
        .arg(&img)
        .args(["--display", &format!("{W}x{H}")])
        .args(["--append", "quiet init.autologin=root"])
        .arg("--input-script")
        .arg(&script)
        .arg("--screenshot")
        .arg(&shot)
        .args(["--timeout", "400"])
        .arg(kernel)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap_or_else(|e| fail(&format!("cannot start rux-emu: {e}")));
    let out = Arc::new(Mutex::new(String::new()));
    let mut stdout = child.stdout.take().unwrap();
    let o2 = out.clone();
    let reader = std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = stdout.read(&mut buf) {
            if n == 0 {
                break;
            }
            o2.lock()
                .unwrap()
                .push_str(&String::from_utf8_lossy(&buf[..n]));
        }
    });
    let mut g = Guest {
        stdin: child.stdin.take().unwrap(),
        out,
    };
    let log = root().join("target/gui-test.log");
    let mut failures = Vec::new();
    let step = |ok: bool, what: &str, failures: &mut Vec<String>| {
        println!("gui test: {} {what}", if ok { "ok  " } else { "FAIL" });
        if !ok {
            failures.push(what.to_string());
        }
    };
    let up = g.wait(0, "wsd:", 180);
    let t_wsd = Instant::now();
    step(up, "window server started by init", &mut failures);
    if up {
        let from = g.len();
        g.send("guitest\n");
        let ok = g.wait(from, "guitest: all", 120);
        step(
            ok,
            "guitest (shared memory, memfd, sockets, devices)",
            &mut failures,
        );
        let ok = g.poll("cat /tmp/gui-typed\n", "typed-ok", 90);
        step(
            ok,
            "typing into the GUI terminal reaches its shell",
            &mut failures,
        );
        let ok = g.poll("ps -e\n", "about", 60);
        step(
            ok,
            "opening About from the panel menu with the mouse",
            &mut failures,
        );
        // Start the gallery after the script's last About click (63 s), so
        // that it has the focus when the script types into it.
        let at = t_wsd + Duration::from_secs(70);
        std::thread::sleep(at.saturating_duration_since(Instant::now()));
        let from = g.len();
        g.send("gallery &\n");
        let ok = g.wait(from, "gallery: hello, Ada", 90);
        step(
            ok,
            "typing into a toolkit text field (gallery)",
            &mut failures,
        );
        let ok = g.wait(from, "gallery: Dialog answer: Save", 60);
        step(
            ok,
            "modal dialog opened and answered from the keyboard",
            &mut failures,
        );
        std::thread::sleep(Duration::from_secs(8));
        let ok = g.poll("clip -o; echo :clip-end\n", "Ada:clip-end", 40);
        step(
            ok,
            "text copied with Ctrl+C reaches the clipboard (clip -o)",
            &mut failures,
        );
        // Super+Left (script, 20 s after the gallery started): the left
        // half of the 640x444 work area (as wide as the gallery's minimum).
        let ok = g.poll("wmctl\n", "1,29 360x414 focused Widget Gallery", 40);
        step(
            ok,
            "Super+Left snaps a window to the left half",
            &mut failures,
        );
        // Ctrl+Alt+Right at 32 s, Ctrl+Alt+Left at 56 s.
        let ok = g.poll("wmctl\n", "workspace 2/4", 40);
        step(ok, "Ctrl+Alt+Right switches workspace", &mut failures);
        let ok = g.poll("wmctl\n", "workspace 1/4", 50);
        step(ok, "Ctrl+Alt+Left switches back", &mut failures);
        // Super+Down at 64 s restores the snapped window.
        let ok = g.poll("wmctl\n", "119,63 520x380 focused Widget Gallery", 40);
        step(ok, "Super+Down restores it", &mut failures);
        let ok = g.poll(
            "echo hi > /tmp/note.txt; open -l /tmp/note.txt\n",
            "textpad\tText Editor (default)",
            30,
        );
        step(ok, "open -l finds the default application", &mut failures);
        let from = g.len();
        g.send("mkdir /tmp/g17; echo hi > /tmp/g17/a.txt; files /tmp/g17 &\n");
        let ok = g.wait(from, "files: ready", 60);
        step(ok, "file manager starts", &mut failures);
        // Script: Ctrl+A, Ctrl+C, Ctrl+V 4-6 s after it is ready.
        let ok = g.poll("ls /tmp/g17\n", "a (2).txt", 40);
        step(ok, "copy and paste makes a numbered copy", &mut failures);
        // Ctrl+A, Delete at 15 s; Alt+F4 at 22 s closes the window.
        let ok = g.poll(
            "cd ~/.local/share/Trash/files && [ -e 'a (2).txt' ] && [ -e a.txt ] && [ ! -e /tmp/g17/a.txt ] && echo tr''ash-ok; cd\n",
            "trash-ok",
            40,
        );
        step(ok, "Delete moves the files to the Trash", &mut failures);
        // Files closes at 22 s; then Settings opens and closes (Alt+F4).
        std::thread::sleep(Duration::from_secs(8));
        let from = g.len();
        g.send("settings &\n");
        let ok = g.wait(from, "settings: ready", 60);
        step(ok, "Settings starts", &mut failures);
        std::thread::sleep(Duration::from_secs(10));
        let ok = g.poll(
            "settings -s appearance accent '#16a34a'; settings -g appearance accent | tr a-f A-F\n",
            "#16A34A",
            30,
        );
        step(ok, "settings -s saves a setting", &mut failures);
        // Super+L 20 s after Settings started, the password at 24 s.
        let ok = g.wait(from, "wsd: locked", 40);
        step(ok, "Super+L locks the screen", &mut failures);
        let ok = g.wait(from, "wsd: unlocked", 30);
        step(ok, "the password unlocks it", &mut failures);
        let ok = g.poll(
            "notify-send -t 0 'Test notification' 'from the GUI test'; screenshot /tmp/shot.ppm >/dev/null; wc -c < /tmp/shot.ppm\n",
            "921615",
            30,
        );
        step(ok, "screenshot saves the screen", &mut failures);
        std::thread::sleep(Duration::from_secs(5));
    }
    g.send("poweroff\n");
    let t0 = Instant::now();
    loop {
        if let Ok(Some(_)) = child.try_wait() {
            break;
        }
        if t0.elapsed() > Duration::from_secs(60) {
            let _ = child.kill();
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let _ = reader.join();
    let _ = std::fs::write(&log, g.out.lock().unwrap().as_bytes());
    match std::fs::read(&shot) {
        Ok(ppm) if ppm.len() >= W * H * 3 => {
            let px = &ppm[ppm.len() - W * H * 3..];
            let (r, gg, b) = pixel(px, W / 2, H - 2);
            step(
                r > 0x12 && r < 0x40 && b >= r && gg < 0x40,
                "screenshot: panel at the bottom",
                &mut failures,
            );
            step(
                count(px, (0x0d, 0x11, 0x17)) > 20_000,
                "screenshot: terminal window",
                &mut failures,
            );
            step(
                count(px, (0xf4, 0xf5, 0xf7)) > 20_000,
                "screenshot: About window",
                &mut failures,
            );
            // The focused window's title bar follows the green accent.
            let green = px
                .chunks_exact(3)
                .filter(|p| p[1] as i32 > p[0] as i32 + 70 && p[1] as i32 > p[2] as i32 + 50)
                .count();
            step(
                green > 5_000,
                "screenshot: windows follow the new accent colour",
                &mut failures,
            );
            // The notification stays in the top-right corner.
            let toast = (0..80)
                .flat_map(|y| (W - 300..W).map(move |x| (x, y)))
                .filter(|&(x, y)| pixel(px, x, y) == (0x26, 0x2b, 0x33))
                .count();
            step(
                toast > 5_000,
                "screenshot: notification shown",
                &mut failures,
            );
            println!("gui test: screenshot {}", shot.display());
        }
        _ => step(false, "screenshot written", &mut failures),
    }
    if !failures.is_empty() {
        fail(&format!(
            "GUI test failed: {} (serial log: {})",
            failures.join(", "),
            log.display()
        ));
    }
}
