//! fbtest: draws a test pattern on the framebuffer; `fbtest input` then
//! prints input events until a key is pressed (Esc) or 10 s pass.
#![no_std]
#![no_main]

use gfx::{font, rgb, Canvas, Rect};
use ulib::fb::Framebuffer;
use ulib::input::InputDevice;
use ulib::prelude::*;

/// Draws the test pattern: colour bars, a gradient, text and a frame.
fn pattern(c: &mut Canvas) {
    let (w, h) = (c.width as i32, c.height as i32);
    c.fill_gradient(
        Rect::new(0, 0, w, h),
        rgb(0x20, 0x30, 0x60),
        rgb(0x05, 0x08, 0x12),
    );
    let bars = [
        rgb(255, 255, 255),
        rgb(255, 255, 0),
        rgb(0, 255, 255),
        rgb(0, 255, 0),
        rgb(255, 0, 255),
        rgb(255, 0, 0),
        rgb(0, 0, 255),
        rgb(0, 0, 0),
    ];
    let bw = w / bars.len() as i32;
    for (i, &col) in bars.iter().enumerate() {
        c.fill_rect(Rect::new(i as i32 * bw, h - 60, bw, 60), col);
    }
    c.stroke_rect(Rect::new(0, 0, w, h), rgb(255, 255, 255));
    c.fill_round_rect(Rect::new(40, 40, 300, 90), 12, rgb(0xf0, 0xf0, 0xf0));
    c.text(
        font::SANS_LARGE,
        60,
        52,
        "Rux32 graphics",
        rgb(0x20, 0x30, 0x60),
    );
    let info = format!("{}x{} framebuffer", w, h);
    c.text(font::SANS, 60, 90, &info, rgb(0x40, 0x40, 0x40));
    c.text(
        font::MONO,
        40,
        150,
        "fbtest: virtio-gpu via /dev/fb0",
        rgb(0xc0, 0xd0, 0xff),
    );
}

/// A 12x19 arrow cursor (`0xAARRGGBB`).
fn arrow() -> Vec<u32> {
    const ROWS: [&str; 19] = [
        "X           ",
        "XX          ",
        "X.X         ",
        "X..X        ",
        "X...X       ",
        "X....X      ",
        "X.....X     ",
        "X......X    ",
        "X.......X   ",
        "X........X  ",
        "X.........X ",
        "X......XXXXX",
        "X...X..X    ",
        "X..XX..X    ",
        "X.X  X..X   ",
        "XX   X..X   ",
        "X     X..X  ",
        "      X..X  ",
        "       XX   ",
    ];
    let mut v = Vec::new();
    for r in ROWS {
        for ch in r.bytes() {
            v.push(match ch {
                b'X' => 0xff00_0000,
                b'.' => 0xffff_ffff,
                _ => 0,
            });
        }
    }
    v
}

#[no_mangle]
pub fn main() -> i32 {
    let mut fb = match Framebuffer::open() {
        Ok(f) => f,
        Err(e) => {
            eprintln!("fbtest: /dev/fb0: {e}");
            return 1;
        }
    };
    let (w, h, stride) = (fb.width(), fb.height(), fb.info.stride / 4);
    {
        let mut c = Canvas::new(fb.pixels(), w, h, stride);
        pattern(&mut c);
    }
    fb.flush_all().unwrap();
    let cur = arrow();
    fb.set_cursor(&cur, 12, 19, 0, 0).unwrap();
    fb.move_cursor(w / 2, h / 2).unwrap();
    println!("fbtest: {w}x{h} ok");
    if env::args().get(1).map(|s| s.as_str()) != Some("input") {
        return 0;
    }
    let devs = InputDevice::open_all();
    for d in &devs {
        println!(
            "fbtest: input {}{}",
            d.name,
            if d.abs.is_some() { " (absolute)" } else { "" }
        );
    }
    let start = ulib::time::uptime_ms();
    while ulib::time::uptime_ms() - start < 10_000 {
        let mut fds: Vec<abi::poll::PollFd> = devs
            .iter()
            .map(|d| abi::poll::PollFd {
                fd: d.file.fd(),
                events: abi::poll::POLLIN,
                revents: 0,
            })
            .collect();
        let _ = sys::poll(&mut fds, 500);
        for d in &devs {
            for e in d.read_events().unwrap_or_default() {
                if e.kind == 0 {
                    continue;
                }
                println!("fbtest: event {} {} {}", e.kind, e.code, e.value);
                if e.kind == abi::input::EV_KEY && e.code == abi::input::key::ESC {
                    return 0;
                }
            }
        }
    }
    0
}
