//! imgview: shows PPM, PGM and BMP images, scaled to fit the window.
//!
//!   imgview [file]   (without a file: a generated test picture)
#![no_std]
#![no_main]

extern crate alloc;

use gfx::font::SANS;
use gfx::{rgb, Rect, Surface};
use gui::theme::*;
use gui::{flags, Display, Msg, Window};
use ulib::prelude::*;

const STATUS: i32 = 24;

/// A colourful generated picture for when no file is given.
fn sample() -> Surface {
    let (w, h) = (320u32, 200u32);
    let mut s = Surface::new(w, h, 0);
    for y in 0..h {
        for x in 0..w {
            let r = (x * 255 / w) as u8;
            let g = (y * 255 / h) as u8;
            let b = (255 - (x + y) * 255 / (w + h)) as u8;
            s.pixels[(y * w + x) as usize] = gfx::argb(255, r, g, b);
        }
    }
    let mut c = s.canvas();
    c.fill_round_rect(Rect::new(110, 70, 100, 60), 12, rgb(0xff, 0xff, 0xff));
    c.text_centered(
        gfx::font::SANS_LARGE,
        Rect::new(110, 70, 100, 60),
        "Rux32",
        rgb(0x25, 0x63, 0xeb),
    );
    s
}

fn draw(win: &mut Window, img: &Surface, label: &str) {
    let (w, h) = (win.width as i32, win.height as i32);
    let area = Rect::new(0, 0, w, h - STATUS);
    let mut c = win.canvas();
    // Checkerboard behind the picture.
    for y in (0..area.h).step_by(16) {
        for x in (0..area.w).step_by(16) {
            let dark = (x / 16 + y / 16) % 2 == 0;
            c.fill_rect(
                Rect::new(x, y, 16, 16),
                if dark {
                    rgb(0x2a, 0x2f, 0x37)
                } else {
                    rgb(0x33, 0x39, 0x42)
                },
            );
        }
    }
    let (iw, ih) = (img.width as i32, img.height as i32);
    let scale_num = (area.w * 1000 / iw.max(1))
        .min(area.h * 1000 / ih.max(1))
        .min(1000 * 4);
    let (dw, dh) = (
        (iw * scale_num / 1000).max(1),
        (ih * scale_num / 1000).max(1),
    );
    let dst = Rect::new((area.w - dw) / 2, (area.h - dh) / 2, dw, dh);
    c.blit_scaled(&img.view(), dst);
    let sb = Rect::new(0, h - STATUS, w, STATUS);
    c.fill_rect(sb, WINDOW_BG);
    c.fill_rect(Rect::new(0, sb.y, w, 1), BORDER);
    let text = format!("{label}   {}x{}   {}%", iw, ih, scale_num / 10);
    c.text_clipped(SANS, Rect::new(8, sb.y, w - 16, sb.h), &text, TEXT_MUTED);
    win.present_all();
}

#[no_mangle]
pub fn main() -> i32 {
    let Ok(mut d) = Display::connect() else {
        eprintln!("imgview: no window server");
        return 1;
    };
    let path = env::args().get(1).cloned();
    let (img, label) = match &path {
        Some(p) => match fs::read(p)
            .map_err(|e| format!("{e}"))
            .and_then(|b| gfx::image::decode(&b))
        {
            Ok(i) => (i, String::from(fs::basename(p))),
            Err(e) => {
                eprintln!("imgview: {p}: {e}");
                (sample(), format!("{p}: {e}"))
            }
        },
        None => (sample(), String::from("sample picture")),
    };
    let maxw = d.width - 80;
    let maxh = d.height - 140;
    let w = img.width.clamp(240, maxw);
    let h = (img.height + STATUS as u32).clamp(160, maxh);
    let title = format!("{} — Image Viewer", label);
    let mut win = d
        .create_window(&title, -1, -1, w, h, flags::DECORATED | flags::RESIZABLE)
        .unwrap();
    draw(&mut win, &img, &label);
    loop {
        d.wait(&[], -1);
        if d.closed() {
            return 0;
        }
        while let Some(m) = d.next_event() {
            match m {
                Msg::CloseRequest { .. } => return 0,
                Msg::Key {
                    code: abi::input::key::ESC,
                    state: 1,
                    ..
                } => return 0,
                Msg::Configure { w, h, .. } => {
                    let _ = win.resize(w, h);
                    draw(&mut win, &img, &label);
                }
                _ => {}
            }
        }
    }
}
