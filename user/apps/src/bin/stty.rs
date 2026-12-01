//! stty: show or change terminal settings: -a, size, rows N, cols N,
//! raw, sane, [-]echo, [-]icanon, [-]isig, [-]icrnl, [-]onlcr, [-]opost,
//! intr/erase/kill/eof/susp CHAR.
#![no_std]
#![no_main]

use abi::termios::*;
use ulib::prelude::*;
use ulib::term;

fn cc_name(c: u8) -> String {
    match c {
        0 => String::from("<undef>"),
        0x7f => String::from("^?"),
        c if c < 32 => format!("^{}", (c + 64) as char),
        c => format!("{}", c as char),
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let Ok(mut t) = term::get_attr(0) else {
        eprintln!("stty: standard input: Not a tty");
        return 1;
    };
    let mut ws = WinSize::default();
    let _ = sys::ioctl(0, abi::ioctl::TIOCGWINSZ, &mut ws as *mut WinSize as usize);
    if args.len() == 1 || args[1] == "-a" {
        let flag = |on: bool, n: &str| if on { String::from(n) } else { format!("-{n}") };
        println!("rows {}; columns {};", ws.rows, ws.cols);
        println!(
            "intr = {}; quit = {}; erase = {}; kill = {}; eof = {}; susp = {}; werase = {};",
            cc_name(t.cc[VINTR]),
            cc_name(t.cc[VQUIT]),
            cc_name(t.cc[VERASE]),
            cc_name(t.cc[VKILL]),
            cc_name(t.cc[VEOF]),
            cc_name(t.cc[VSUSP]),
            cc_name(t.cc[VWERASE])
        );
        println!(
            "{} {} {} {} {} {} {}",
            flag(t.lflag & ISIG != 0, "isig"),
            flag(t.lflag & ICANON != 0, "icanon"),
            flag(t.lflag & ECHO != 0, "echo"),
            flag(t.lflag & ECHOE != 0, "echoe"),
            flag(t.iflag & ICRNL != 0, "icrnl"),
            flag(t.oflag & OPOST != 0, "opost"),
            flag(t.oflag & ONLCR != 0, "onlcr")
        );
        return 0;
    }
    let mut i = 1;
    let mut ws_changed = false;
    while i < args.len() {
        let a = args[i].as_str();
        let (neg, name) = match a.strip_prefix('-') {
            Some(n) => (true, n),
            None => (false, a),
        };
        let set = |field: &mut u32, bit: u32| {
            if neg {
                *field &= !bit;
            } else {
                *field |= bit;
            }
        };
        match name {
            "size" => {
                println!("{} {}", ws.rows, ws.cols);
                return 0;
            }
            "rows" | "cols" | "columns" => {
                i += 1;
                let v: u16 = args.get(i).and_then(|v| v.parse().ok()).unwrap_or(0);
                if name == "rows" {
                    ws.rows = v;
                } else {
                    ws.cols = v;
                }
                ws_changed = true;
            }
            "echo" => set(&mut t.lflag, ECHO),
            "icanon" => set(&mut t.lflag, ICANON),
            "isig" => set(&mut t.lflag, ISIG),
            "echoe" => set(&mut t.lflag, ECHOE),
            "icrnl" => set(&mut t.iflag, ICRNL),
            "opost" => set(&mut t.oflag, OPOST),
            "onlcr" => set(&mut t.oflag, ONLCR),
            "raw" => {
                t.lflag &= !(ICANON | ECHO | ISIG | IEXTEN);
                t.iflag &= !(ICRNL | IXON);
                t.oflag &= !OPOST;
            }
            "cooked" | "sane" => {
                t.lflag |= ICANON | ECHO | ECHOE | ECHOK | ISIG | IEXTEN;
                t.iflag |= ICRNL;
                t.oflag |= OPOST | ONLCR;
            }
            "intr" | "quit" | "erase" | "kill" | "eof" | "susp" | "werase" => {
                i += 1;
                let v = args.get(i).cloned().unwrap_or_default();
                let c = if v.starts_with('^') && v.len() == 2 {
                    let ch = v.as_bytes()[1];
                    if ch == b'?' {
                        0x7f
                    } else {
                        ch.to_ascii_uppercase() & 0x1f
                    }
                } else {
                    v.bytes().next().unwrap_or(0)
                };
                let idx = match name {
                    "intr" => VINTR,
                    "quit" => VQUIT,
                    "erase" => VERASE,
                    "kill" => VKILL,
                    "eof" => VEOF,
                    "susp" => VSUSP,
                    _ => VWERASE,
                };
                t.cc[idx] = c;
            }
            _ => {
                eprintln!("stty: invalid argument '{a}'");
                return 1;
            }
        }
        i += 1;
    }
    if ws_changed {
        let _ = sys::ioctl(0, abi::ioctl::TIOCSWINSZ, &ws as *const WinSize as usize);
    }
    if let Err(e) = term::set_attr(0, &t) {
        eprintln!("stty: {e}");
        return 1;
    }
    0
}
