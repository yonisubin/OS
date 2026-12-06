//! wmctl: inspect and control the window manager from the shell.
//!
//!   wmctl [list]        windows: id, workspace, geometry, state, title
//!   wmctl ws N          show workspace N (1-based)
//!   wmctl move ID N     move window ID to workspace N
//!   wmctl activate ID   raise and focus window ID
#![no_std]
#![no_main]

extern crate alloc;

use gui::{Display, Msg};
use ulib::prelude::*;

fn usage() -> i32 {
    eprintln!("usage: wmctl [list | ws N | move ID N | activate ID]");
    2
}

fn num(s: Option<&String>) -> Option<u32> {
    s.and_then(|s| s.parse().ok())
}

fn list(d: &mut Display) -> i32 {
    if d.send(&Msg::ListWindows).is_err() {
        eprintln!("wmctl: cannot talk to the window server");
        return 1;
    }
    let (mut windows, mut ws) = (None, None);
    let start = ulib::time::uptime_ms();
    while windows.is_none() || ws.is_none() {
        if ulib::time::uptime_ms() - start > 5000 || d.closed() {
            eprintln!("wmctl: no answer from the window server");
            return 1;
        }
        d.wait(&[], 500);
        while let Some(m) = d.next_event() {
            match m {
                Msg::WindowList { windows: w } => windows = Some(w),
                Msg::Workspace { current, count } => ws = Some((current, count)),
                _ => {}
            }
        }
    }
    let (cur, count) = ws.unwrap_or((0, 1));
    println!("workspace {}/{}", cur + 1, count);
    for w in windows.unwrap_or_default() {
        let mut state = String::new();
        if w.focused {
            state.push_str(" focused");
        }
        if w.minimized {
            state.push_str(" minimized");
        }
        println!(
            "{} ws{} {},{} {}x{}{} {}",
            w.wid,
            w.workspace + 1,
            w.x,
            w.y,
            w.w,
            w.h,
            state,
            w.title
        );
    }
    0
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let Ok(mut d) = Display::connect() else {
        eprintln!("wmctl: no window server");
        return 1;
    };
    let msg = match args.get(1).map(String::as_str) {
        None | Some("list") => return list(&mut d),
        Some("ws") => match num(args.get(2)) {
            Some(n) if n >= 1 => Msg::SetWorkspace {
                ws: (n - 1) as u8,
                wid: 0,
            },
            _ => return usage(),
        },
        Some("move") => match (num(args.get(2)), num(args.get(3))) {
            (Some(wid), Some(n)) if n >= 1 && wid != 0 => Msg::SetWorkspace {
                ws: (n - 1) as u8,
                wid,
            },
            _ => return usage(),
        },
        Some("activate") => match num(args.get(2)) {
            Some(wid) => Msg::Activate { wid },
            None => return usage(),
        },
        _ => return usage(),
    };
    match d.send(&msg) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("wmctl: {e}");
            1
        }
    }
}
