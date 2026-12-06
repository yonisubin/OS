//! Notifications drawn by the window server: toasts stacked in the
//! top-right corner, and the lock screen.

use crate::deco::Deco;
use alloc::string::String;
use alloc::vec::Vec;
use gfx::font::{Font, SANS, SANS_BOLD, SANS_LARGE};
use gfx::{rgb, Canvas, Rect};

pub const TOAST_W: i32 = 300;
const PAD: i32 = 10;
const LINE: i32 = 18;
const MAX_LINES: usize = 4;
/// How long a toast stays by default.
pub const DEFAULT_MS: u32 = 6000;

/// Urgency levels (as in the freedesktop.org notification spec).
pub mod urgency {
    pub const LOW: u8 = 0;
    pub const NORMAL: u8 = 1;
    pub const CRITICAL: u8 = 2;
}

#[derive(Clone, Debug)]
pub struct Toast {
    pub id: u32,
    pub app: String,
    pub title: String,
    pub body: String,
    pub urgency: u8,
    /// Uptime (ms) when it goes away; 0 = stays until clicked.
    pub expires: u64,
}

/// Breaks text into lines no wider than `w` (at spaces where possible).
pub fn wrap(font: &Font, text: &str, w: i32, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        for word in para.split(' ') {
            let cand = if line.is_empty() {
                String::from(word)
            } else {
                alloc::format!("{line} {word}")
            };
            if font.width(&cand) as i32 <= w || line.is_empty() {
                line = cand;
            } else {
                out.push(core::mem::replace(&mut line, String::from(word)));
            }
        }
        out.push(line);
    }
    if out.len() > max {
        out.truncate(max);
        if let Some(l) = out.last_mut() {
            l.push('…');
        }
    }
    out
}

fn body_lines(t: &Toast) -> Vec<String> {
    if t.body.is_empty() {
        Vec::new()
    } else {
        wrap(SANS, &t.body, TOAST_W - 2 * PAD, MAX_LINES)
    }
}

pub fn toast_height(t: &Toast) -> i32 {
    2 * PAD + LINE + body_lines(t).len() as i32 * LINE
}

/// Where each toast goes, newest at the top.
pub fn toast_rects(screen: Rect, toasts: &[Toast]) -> Vec<Rect> {
    let mut y = screen.y + 8;
    toasts
        .iter()
        .rev()
        .map(|t| {
            let h = toast_height(t);
            let r = Rect::new(screen.right() - TOAST_W - 8, y, TOAST_W, h);
            y += h + 6;
            r
        })
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

pub fn draw_toast(c: &mut Canvas, r: Rect, t: &Toast, d: &Deco) {
    c.shadow(r, 8, 120);
    let bg = rgb(0x26, 0x2b, 0x33);
    c.fill_round_rect(r, 6, bg);
    let bar = if t.urgency >= urgency::CRITICAL {
        rgb(0xe8, 0x3e, 0x3e)
    } else {
        d.active_top
    };
    c.fill_rect(Rect::new(r.x, r.y + 6, 4, r.h - 12), bar);
    let white = rgb(0xf0, 0xf3, 0xf7);
    let title = if t.app.is_empty() || t.app == t.title {
        t.title.clone()
    } else {
        alloc::format!("{} — {}", t.title, t.app)
    };
    c.text_clipped(
        SANS_BOLD,
        Rect::new(r.x + PAD, r.y + PAD, r.w - 2 * PAD, LINE),
        &title,
        white,
    );
    for (i, l) in body_lines(t).iter().enumerate() {
        c.text_clipped(
            SANS,
            Rect::new(
                r.x + PAD,
                r.y + PAD + LINE * (i as i32 + 1),
                r.w - 2 * PAD,
                LINE,
            ),
            l,
            rgb(0xc4, 0xcb, 0xd4),
        );
    }
}

/// The lock screen: the clock, whose session it is, a password box with
/// one dot per typed character, and a message.
pub fn draw_lock(c: &mut Canvas, screen: Rect, user: &str, clock: &str, typed: usize, msg: &str) {
    c.fill_gradient(screen, rgb(0x14, 0x1b, 0x2b), rgb(0x05, 0x08, 0x10));
    let white = rgb(0xf0, 0xf3, 0xf7);
    let muted = rgb(0x9a, 0xa3, 0xad);
    let cx = screen.x + screen.w / 2;
    let cy = screen.y + screen.h / 2;
    let center = |c: &mut Canvas, font: &Font, y: i32, s: &str, col| {
        let w = font.width(s) as i32;
        c.text(font, cx - w / 2, y, s, col);
    };
    center(c, SANS_LARGE, cy - 90, clock, white);
    center(
        c,
        SANS_BOLD,
        cy - 40,
        &alloc::format!("Locked — {user}"),
        white,
    );
    let field = Rect::new(cx - 120, cy - 10, 240, 32);
    c.fill_round_rect(field, 6, rgb(0x2a, 0x31, 0x3c));
    c.stroke_rect(field, rgb(0x5c, 0x66, 0x72));
    if typed == 0 {
        center(c, SANS, cy - 2, "Password", muted);
    } else {
        let n = typed.min(24) as i32;
        let x0 = cx - n * 6;
        for i in 0..n {
            c.fill_round_rect(Rect::new(x0 + i * 12 + 2, cy + 2, 8, 8), 4, white);
        }
    }
    center(c, SANS, cy + 34, msg, muted);
}
