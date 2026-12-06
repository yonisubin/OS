//! Things the window server draws over the windows itself: the window
//! menu, the Alt+Tab switcher, the snap preview and the "not responding"
//! prompt. Layout and painting only; wsd owns the state.

use crate::theme::*;
use alloc::string::String;
use alloc::vec::Vec;
use gfx::font::{SANS, SANS_BOLD};
use gfx::{rgb, Canvas, Image, Rect};

pub const MENU_ROW: i32 = 26;
pub const MENU_SEP: i32 = 9;
const MENU_W: i32 = 220;

/// A window-menu entry. An empty label is a separator.
pub struct MenuEntry {
    pub label: String,
    pub checked: bool,
    pub enabled: bool,
    pub key: &'static str,
}

impl MenuEntry {
    pub fn new(label: &str, key: &'static str) -> MenuEntry {
        MenuEntry {
            label: String::from(label),
            checked: false,
            enabled: true,
            key,
        }
    }

    pub fn separator() -> MenuEntry {
        MenuEntry::new("", "")
    }

    pub fn is_separator(&self) -> bool {
        self.label.is_empty()
    }
}

fn row_h(e: &MenuEntry) -> i32 {
    if e.is_separator() {
        MENU_SEP
    } else {
        MENU_ROW
    }
}

/// The menu's rectangle opened at (x, y), kept on screen.
pub fn menu_rect(items: &[MenuEntry], x: i32, y: i32, screen: Rect) -> Rect {
    let h = items.iter().map(row_h).sum::<i32>() + 8;
    let x = x.min(screen.right() - MENU_W).max(screen.x);
    let y = y.min(screen.bottom() - h).max(screen.y);
    Rect::new(x, y, MENU_W, h)
}

/// The enabled entry at a point.
pub fn menu_item_at(items: &[MenuEntry], r: Rect, x: i32, y: i32) -> Option<usize> {
    if !r.contains(x, y) {
        return None;
    }
    let mut top = r.y + 4;
    for (i, e) in items.iter().enumerate() {
        let h = row_h(e);
        if y >= top && y < top + h {
            return (!e.is_separator() && e.enabled).then_some(i);
        }
        top += h;
    }
    None
}

/// The next selectable entry from `from` in direction `dir` (±1).
pub fn menu_step(items: &[MenuEntry], from: Option<usize>, dir: i32) -> Option<usize> {
    let n = items.len() as i32;
    if n == 0 {
        return None;
    }
    let mut i = from.map_or(if dir > 0 { -1 } else { n }, |f| f as i32);
    for _ in 0..n {
        i = (i + dir).rem_euclid(n);
        let e = &items[i as usize];
        if !e.is_separator() && e.enabled {
            return Some(i as usize);
        }
    }
    from
}

pub fn draw_menu(c: &mut Canvas, r: Rect, items: &[MenuEntry], hot: Option<usize>) {
    c.shadow(r, 6, 110);
    c.fill_rect(r, BORDER_STRONG);
    c.fill_rect(r.inset(1), PANEL_BG);
    let mut top = r.y + 4;
    for (i, e) in items.iter().enumerate() {
        let h = row_h(e);
        if e.is_separator() {
            c.fill_rect(Rect::new(r.x + 8, top + h / 2, r.w - 16, 1), BORDER);
        } else {
            let row = Rect::new(r.x + 4, top, r.w - 8, h);
            let fg = if !e.enabled {
                TEXT_MUTED
            } else if hot == Some(i) {
                c.fill_round_rect(row, 4, ACCENT);
                TEXT_ON_ACCENT
            } else {
                TEXT
            };
            if e.checked {
                // A check mark.
                let (x, y) = (row.x + 8, row.y + h / 2);
                for d in 0..3 {
                    c.put(x + d, y + d, fg);
                    c.put(x + d, y + d - 1, fg);
                }
                for d in 0..6 {
                    c.put(x + 3 + d, y + 2 - d, fg);
                    c.put(x + 3 + d, y + 1 - d, fg);
                }
            }
            c.text(SANS, row.x + 24, row.y + (h - 16) / 2, &e.label, fg);
            if !e.key.is_empty() {
                let kw = SANS.width(e.key) as i32;
                let kc = if hot == Some(i) && e.enabled {
                    TEXT_ON_ACCENT
                } else {
                    TEXT_MUTED
                };
                c.text(SANS, row.right() - kw - 8, row.y + (h - 16) / 2, e.key, kc);
            }
        }
        top += h;
    }
}

/// One window in the Alt+Tab switcher.
pub struct SwitchEntry<'a> {
    pub title: &'a str,
    /// `LIST_ICON`² pixels or empty.
    pub icon: &'a [u32],
    /// Thumbnail pixels (tw×th).
    pub thumb: Vec<u32>,
    pub tw: u32,
    pub th: u32,
}

pub const THUMB_W: u32 = 128;
pub const THUMB_H: u32 = 96;
const TILE_PAD: i32 = 10;

/// The tile size and switcher rectangle for `n` windows.
pub fn switcher_rect(screen: Rect, n: usize) -> (i32, Rect) {
    let n = n.max(1) as i32;
    let max_w = screen.w - 40;
    let mut tile = THUMB_W as i32 + 2 * TILE_PAD;
    if n * tile + 2 * TILE_PAD > max_w {
        tile = ((max_w - 2 * TILE_PAD) / n).max(40);
    }
    let w = n * tile + 2 * TILE_PAD;
    let h = THUMB_H as i32 + 2 * TILE_PAD + 44;
    (
        tile,
        Rect::new(
            screen.x + (screen.w - w) / 2,
            screen.y + (screen.h - h) / 2,
            w,
            h,
        ),
    )
}

pub fn draw_switcher(c: &mut Canvas, screen: Rect, entries: &[SwitchEntry], sel: usize) {
    let (tile, r) = switcher_rect(screen, entries.len());
    c.shadow(r, 10, 140);
    c.fill_round_rect(r, 8, rgb(0x1c, 0x22, 0x2c));
    for (i, e) in entries.iter().enumerate() {
        let t = Rect::new(
            r.x + TILE_PAD + i as i32 * tile,
            r.y + TILE_PAD,
            tile,
            THUMB_H as i32 + 2 * TILE_PAD,
        );
        if i == sel {
            c.fill_round_rect(t.inset(2), 6, rgb(0x3b, 0x5b, 0x96));
        }
        let avail = t.inset(TILE_PAD);
        if e.tw > 0 && e.th > 0 {
            let x = avail.x + (avail.w - e.tw as i32) / 2;
            let y = avail.y + (avail.h - e.th as i32) / 2;
            c.blit(
                &Image {
                    width: e.tw,
                    height: e.th,
                    stride: e.tw,
                    pixels: &e.thumb,
                },
                x,
                y,
            );
            c.stroke_rect(Rect::new(x, y, e.tw as i32, e.th as i32), BORDER_STRONG);
        }
        let n = wsproto::LIST_ICON;
        if e.icon.len() == (n * n) as usize {
            c.blit_alpha(
                &Image {
                    width: n,
                    height: n,
                    stride: n,
                    pixels: e.icon,
                },
                t.right() - n as i32 - 6,
                t.bottom() - n as i32 - 6,
            );
        }
    }
    if let Some(e) = entries.get(sel) {
        let tr = Rect::new(r.x + 12, r.bottom() - 34, r.w - 24, 24);
        let tw = SANS_BOLD.width(e.title) as i32;
        let x = tr.x + ((tr.w - tw) / 2).max(0);
        c.text_clipped(
            SANS_BOLD,
            Rect::new(x, tr.y, tr.right() - x, tr.h),
            e.title,
            rgb(0xf0, 0xf3, 0xf7),
        );
    }
}

/// The translucent area a window will snap to.
pub fn draw_snap_preview(c: &mut Canvas, r: Rect) {
    c.fill_rect_alpha(r.inset(4), ACCENT, 70);
    c.stroke_rect(r.inset(4), ACCENT);
    c.stroke_rect(r.inset(5), ACCENT);
}

/// A small server-drawn message box (for unresponsive programs).
pub struct Prompt {
    pub title: String,
    pub text: String,
    pub buttons: Vec<&'static str>,
}

const PROMPT_W: i32 = 360;
const PROMPT_H: i32 = 140;
const PBTN_W: i32 = 100;

pub fn prompt_rect(screen: Rect) -> Rect {
    Rect::new(
        screen.x + (screen.w - PROMPT_W) / 2,
        screen.y + (screen.h - PROMPT_H) / 3,
        PROMPT_W,
        PROMPT_H,
    )
}

fn prompt_button(r: Rect, n: usize, i: usize) -> Rect {
    let x = r.right() - 12 - (n - i) as i32 * (PBTN_W + 8) + 8;
    Rect::new(x, r.bottom() - 12 - BUTTON_H, PBTN_W, BUTTON_H)
}

pub fn prompt_button_at(p: &Prompt, r: Rect, x: i32, y: i32) -> Option<usize> {
    (0..p.buttons.len()).find(|&i| prompt_button(r, p.buttons.len(), i).contains(x, y))
}

pub fn draw_prompt(c: &mut Canvas, r: Rect, p: &Prompt, sel: usize) {
    c.shadow(r, 10, 150);
    c.fill_rect(r, BORDER_STRONG);
    c.fill_rect(r.inset(1), WINDOW_BG);
    let t = Rect::new(r.x + 1, r.y + 1, r.w - 2, TITLE_H);
    c.fill_gradient(t, TITLE_ACTIVE_TOP, TITLE_ACTIVE_BOTTOM);
    c.text_clipped(
        SANS_BOLD,
        Rect::new(t.x + 10, t.y, t.w - 20, t.h),
        &p.title,
        TITLE_TEXT_ACTIVE,
    );
    let mut y = t.bottom() + 12;
    for line in p.text.lines() {
        c.text_clipped(SANS, Rect::new(r.x + 14, y, r.w - 28, 18), line, TEXT);
        y += 18;
    }
    let n = p.buttons.len();
    for (i, b) in p.buttons.iter().enumerate() {
        let br = prompt_button(r, n, i);
        let (bg, fg) = if i == sel {
            (ACCENT, TEXT_ON_ACCENT)
        } else {
            (BUTTON_BG, TEXT)
        };
        c.fill_round_rect(br, RADIUS, BORDER_STRONG);
        c.fill_round_rect(br.inset(1), RADIUS - 1, bg);
        c.text_centered(SANS, br, b, fg);
    }
}
