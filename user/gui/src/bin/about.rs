//! about: information about Rux32 and this machine.
#![no_std]
#![no_main]

extern crate alloc;

use gfx::font::{SANS, SANS_BOLD, SANS_LARGE};
use gfx::{rgb, Rect};
use gui::apps::{draw_icon, Icon};
use gui::theme::*;
use gui::widgets::Button;
use gui::{flags, Display, Msg};
use ulib::prelude::*;

fn info() -> Vec<(&'static str, String)> {
    let mut v = Vec::new();
    if let Ok(u) = sys::uname() {
        let s = |b: &[u8]| {
            String::from_utf8_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())])
                .into_owned()
        };
        v.push(("System", format!("{} {}", s(&u.sysname), s(&u.release))));
        v.push(("Machine", s(&u.machine)));
    }
    if let Ok(i) = sys::sysinfo() {
        let mb = |x: u32| (x as u64 * i.mem_unit as u64) >> 20;
        v.push((
            "Memory",
            format!("{} MiB free of {} MiB", mb(i.freeram), mb(i.totalram)),
        ));
        v.push((
            "Uptime",
            format!(
                "{}:{:02}:{:02}",
                i.uptime / 3600,
                i.uptime / 60 % 60,
                i.uptime % 60
            ),
        ));
        v.push(("Processes", format!("{}", i.procs)));
    }
    if let Ok(fb) = ulib::fb::Framebuffer::open() {
        v.push(("Display", format!("{}x{}, 32-bit", fb.width(), fb.height())));
    }
    v
}

#[no_mangle]
pub fn main() -> i32 {
    let Ok(mut d) = Display::connect() else {
        eprintln!("about: no window server");
        return 1;
    };
    let mut win = d
        .create_window("About Rux32", -1, -1, 380, 300, flags::DECORATED)
        .unwrap();
    let mut ok = Button::new("Close");
    ok.primary = true;
    ok.rect = Rect::new(380 - 96, 300 - 44, 84, BUTTON_H);
    let lines = info();
    let mut redraw = true;
    loop {
        if redraw {
            redraw = false;
            let mut c = win.canvas();
            c.clear(WINDOW_BG);
            draw_icon(&mut c, Icon::About, Rect::new(20, 20, 48, 48));
            c.text(SANS_LARGE, 84, 20, "Rux32", TEXT);
            c.text(
                SANS,
                84,
                48,
                "A UNIX-like OS for 32-bit RISC-V, in Rust",
                TEXT_MUTED,
            );
            c.fill_rect(Rect::new(20, 84, 340, 1), BORDER);
            for (i, (k, v)) in lines.iter().enumerate() {
                let y = 98 + i as i32 * 22;
                c.text(SANS_BOLD, 20, y, k, TEXT);
                c.text(SANS, 120, y, v, rgb(0x3a, 0x40, 0x48));
            }
            ok.draw(&mut c);
            win.present_all();
        }
        d.wait(&[], -1);
        if d.closed() {
            return 0;
        }
        while let Some(m) = d.next_event() {
            match &m {
                Msg::CloseRequest { .. } => return 0,
                Msg::Key {
                    code: abi::input::key::ENTER | abi::input::key::ESC,
                    state: 1,
                    ..
                } => return 0,
                _ => {}
            }
            let (clicked, changed) = ok.event(&m);
            if clicked {
                return 0;
            }
            redraw |= changed;
        }
    }
}
