//! Status-area pieces of the desktop panel: the CPU and memory meter, the
//! notification bell with its history popup, and the calendar popup that
//! opens from the clock.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use gfx::font::{SANS, SANS_BOLD};
use gfx::{rgb, Canvas, Color, Rect};
use ui::calendar;
use ulib::prelude::*;

pub const METER_W: i32 = 22;
pub const BELL_W: i32 = 28;
pub const CAL_W: i32 = 238;
pub const CAL_H: i32 = 226;
pub const HIST_W: i32 = 300;
const HIST_HEAD: i32 = 36;
const HIST_ROW: i32 = 44;
pub const HIST_MAX: usize = 30;

const BG: Color = rgb(0x24, 0x2b, 0x38);
const FG: Color = rgb(0xf0, 0xf3, 0xf7);
const MUTED: Color = rgb(0x9a, 0xa4, 0xb2);
const LINE: Color = rgb(0x3d, 0x47, 0x58);

/// CPU time counters from `/proc/stat`: (total, idle).
pub fn cpu_times() -> Option<(u64, u64)> {
    let s = fs::read_to_string("/proc/stat").ok()?;
    let v: Vec<u64> = s
        .lines()
        .next()?
        .split_whitespace()
        .skip(1)
        .filter_map(|x| x.parse().ok())
        .collect();
    Some((v.iter().sum(), *v.get(3)?))
}

/// Memory in use, in percent.
pub fn mem_percent() -> u32 {
    let s = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let get = |k: &str| {
        s.lines()
            .find(|l| l.starts_with(k))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0)
    };
    let (total, free) = (get("MemTotal:"), get("MemFree:"));
    ((total - free.min(total)) * 100)
        .checked_div(total)
        .unwrap_or(0) as u32
}

/// CPU usage between two `cpu_times` readings, in percent.
pub fn cpu_percent(prev: (u64, u64), now: (u64, u64)) -> u32 {
    let total = now.0.saturating_sub(prev.0);
    let idle = now.1.saturating_sub(prev.1);
    (idle.min(total) * 100)
        .checked_div(total)
        .map_or(0, |i| (100 - i) as u32)
}

/// Two small bars: CPU (green) and memory (blue).
pub fn draw_meter(c: &mut Canvas, r: Rect, cpu: u32, mem: u32) {
    let bar = |c: &mut Canvas, x: i32, pct: u32, col: Color| {
        let full = Rect::new(x, r.y + 2, 7, r.h - 4);
        c.fill_rect(full, rgb(0x1a, 0x20, 0x2a));
        let h = (full.h * pct.min(100) as i32 / 100).max(1);
        c.fill_rect(Rect::new(full.x, full.bottom() - h, full.w, h), col);
    };
    bar(c, r.x + 2, cpu, rgb(0x34, 0xd3, 0x99));
    bar(c, r.x + 12, mem, rgb(0x60, 0xa5, 0xfa));
}

/// A bell, with the number of unread notifications on a badge.
pub fn draw_bell(c: &mut Canvas, r: Rect, unread: usize, quiet: bool, hover: bool) {
    if hover {
        c.fill_round_rect(r, 4, rgb(0x34, 0x3e, 0x50));
    }
    let col = if quiet { MUTED } else { FG };
    let (cx, top) = (r.x + r.w / 2, r.y + 8);
    // Dome, body, rim and clapper.
    c.fill_round_rect(Rect::new(cx - 5, top, 10, 10), 5, col);
    c.fill_rect(Rect::new(cx - 5, top + 5, 10, 7), col);
    c.fill_rect(Rect::new(cx - 7, top + 12, 14, 2), col);
    c.fill_round_rect(Rect::new(cx - 2, top + 14, 4, 4), 2, col);
    if quiet {
        // Struck through.
        for i in 0..16 {
            c.put(cx - 8 + i, top + 16 - i, rgb(0xe8, 0x3e, 0x3e));
        }
    }
    if unread > 0 {
        let t = if unread > 9 {
            String::from("9+")
        } else {
            format!("{unread}")
        };
        let b = Rect::new(r.right() - 13, r.y + 3, 12, 12);
        c.fill_round_rect(b, 6, rgb(0xe8, 0x3e, 0x3e));
        c.text_centered(SANS, b, &t, FG);
    }
}

// ---- calendar ----

/// What a click on the calendar hit.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CalHit {
    Prev,
    Next,
    Today,
}

pub fn calendar_hit(x: i32, y: i32) -> Option<CalHit> {
    if y < 34 {
        if x < 34 {
            return Some(CalHit::Prev);
        }
        if x > CAL_W - 34 {
            return Some(CalHit::Next);
        }
        return Some(CalHit::Today);
    }
    None
}

/// A month: `today` is (year, month, day) for the highlight.
pub fn draw_calendar(c: &mut Canvas, year: i32, month: u32, today: (i32, u32, u32), accent: Color) {
    let (w, h) = (CAL_W, CAL_H);
    c.fill_rect(Rect::new(0, 0, w, h), LINE);
    c.fill_rect(Rect::new(1, 1, w - 2, h - 2), BG);
    let title = format!("{} {year}", calendar::MONTHS[(month - 1) as usize]);
    let tw = SANS_BOLD.width(&title) as i32;
    c.text(SANS_BOLD, (w - tw) / 2, 9, &title, FG);
    c.text(SANS_BOLD, 14, 9, "<", FG);
    c.text(SANS_BOLD, w - 22, 9, ">", FG);
    let cell = (w - 16) / 7;
    for (i, d) in calendar::WEEKDAYS.iter().enumerate() {
        let r = Rect::new(8 + i as i32 * cell, 36, cell, 18);
        c.text_centered(SANS, r, d, MUTED);
    }
    for (row, week) in calendar::month_grid(year, month).iter().enumerate() {
        for (col, &d) in week.iter().enumerate() {
            if d == 0 {
                continue;
            }
            let r = Rect::new(8 + col as i32 * cell, 58 + row as i32 * 26, cell, 24);
            let is_today = (year, month, d) == today;
            if is_today {
                c.fill_round_rect(r.inset(1), 12, accent);
            }
            let fg = if col >= 5 && !is_today { MUTED } else { FG };
            c.text_centered(SANS, r, &format!("{d}"), fg);
        }
    }
}

// ---- notification history ----

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HistHit {
    Quiet,
    Clear,
}

pub fn history_height(n: usize) -> i32 {
    HIST_HEAD + (n.max(1) as i32) * HIST_ROW + 4
}

pub fn history_hit(x: i32, y: i32) -> Option<HistHit> {
    if y >= HIST_HEAD {
        return None;
    }
    if x < HIST_W / 2 {
        Some(HistHit::Quiet)
    } else {
        Some(HistHit::Clear)
    }
}

/// Past notifications, newest first: (title, body).
pub fn draw_history(c: &mut Canvas, items: &[(String, String)], quiet: bool) {
    let (w, h) = (HIST_W, history_height(items.len()));
    c.fill_rect(Rect::new(0, 0, w, h), LINE);
    c.fill_rect(Rect::new(1, 1, w - 2, h - 2), BG);
    let mark = if quiet { "[x]" } else { "[ ]" };
    c.text(SANS, 12, 10, &format!("{mark} Do not disturb"), FG);
    let clear = "Clear all";
    c.text(SANS, w - SANS.width(clear) as i32 - 12, 10, clear, FG);
    c.fill_rect(Rect::new(1, HIST_HEAD - 1, w - 2, 1), LINE);
    if items.is_empty() {
        c.text(SANS, 12, HIST_HEAD + 12, "No notifications", MUTED);
        return;
    }
    for (i, (title, body)) in items.iter().enumerate() {
        let y = HIST_HEAD + i as i32 * HIST_ROW;
        c.text_clipped(SANS_BOLD, Rect::new(12, y + 4, w - 24, 18), title, FG);
        let first = body.lines().next().unwrap_or("");
        c.text_clipped(SANS, Rect::new(12, y + 22, w - 24, 18), first, MUTED);
        c.fill_rect(Rect::new(8, y + HIST_ROW - 1, w - 16, 1), LINE);
    }
}
