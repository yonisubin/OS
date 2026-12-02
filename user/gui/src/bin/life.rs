//! life: Conway's Game of Life on a wrapping grid. Click cells to toggle
//! them; Space pauses, R randomizes, C clears, N steps.
#![no_std]
#![no_main]

extern crate alloc;

use abi::input::key;
use gfx::font::SANS;
use gfx::{rgb, Rect};
use gui::{flags, Display, Msg, Window};
use ulib::prelude::*;
use wsproto::{button, pointer};

const CELL: i32 = 8;
const BAR: i32 = 26;

struct Life {
    cols: usize,
    rows: usize,
    cells: Vec<bool>,
    gen: u64,
    running: bool,
    seed: u64,
}

impl Life {
    fn new(cols: usize, rows: usize) -> Life {
        let mut l = Life {
            cols,
            rows,
            cells: vec![false; cols * rows],
            gen: 0,
            running: true,
            seed: ulib::time::uptime_ms() | 1,
        };
        l.randomize();
        l
    }

    fn rand(&mut self) -> u64 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        self.seed
    }

    fn randomize(&mut self) {
        for i in 0..self.cells.len() {
            self.cells[i] = self.rand().is_multiple_of(4);
        }
        self.gen = 0;
    }

    fn resize(&mut self, cols: usize, rows: usize) {
        let mut n = vec![false; cols * rows];
        for y in 0..rows.min(self.rows) {
            for x in 0..cols.min(self.cols) {
                n[y * cols + x] = self.cells[y * self.cols + x];
            }
        }
        self.cells = n;
        self.cols = cols;
        self.rows = rows;
    }

    fn step(&mut self) {
        let (w, h) = (self.cols, self.rows);
        let mut n = vec![false; w * h];
        for y in 0..h {
            for x in 0..w {
                let mut k = 0;
                for dy in [h - 1, 0, 1] {
                    for dx in [w - 1, 0, 1] {
                        if (dx, dy) != (0, 0) && self.cells[((y + dy) % h) * w + (x + dx) % w] {
                            k += 1;
                        }
                    }
                }
                let alive = self.cells[y * w + x];
                n[y * w + x] = k == 3 || (alive && k == 2);
            }
        }
        self.cells = n;
        self.gen += 1;
    }

    fn draw(&self, win: &mut Window) {
        let (w, h) = (win.width as i32, win.height as i32);
        let mut c = win.canvas();
        c.fill_rect(Rect::new(0, BAR, w, h - BAR), rgb(0x12, 0x14, 0x2b));
        for y in 0..self.rows {
            for x in 0..self.cols {
                if self.cells[y * self.cols + x] {
                    c.fill_rect(
                        Rect::new(x as i32 * CELL, BAR + y as i32 * CELL, CELL - 1, CELL - 1),
                        rgb(0xa5, 0xb4, 0xfc),
                    );
                }
            }
        }
        c.fill_rect(Rect::new(0, 0, w, BAR), rgb(0xf4, 0xf5, 0xf7));
        let live = self.cells.iter().filter(|&&c| c).count();
        let status = format!(
            "Generation {}   Live {}   {}   Space pause · N step · R random · C clear",
            self.gen,
            live,
            if self.running { "running" } else { "paused" }
        );
        c.text_clipped(
            SANS,
            Rect::new(8, 0, w - 16, BAR),
            &status,
            rgb(0x3a, 0x40, 0x48),
        );
        win.present_all();
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let Ok(mut d) = Display::connect() else {
        eprintln!("life: no window server");
        return 1;
    };
    let (cols, rows) = (60usize, 40usize);
    let mut win = d
        .create_window(
            "Life",
            -1,
            -1,
            cols as u32 * CELL as u32,
            rows as u32 * CELL as u32 + BAR as u32,
            flags::DECORATED | flags::RESIZABLE,
        )
        .unwrap();
    gui::apps::set_window_icon(&win, gui::apps::Icon::Life);
    let mut life = Life::new(cols, rows);
    life.draw(&mut win);
    let mut painting: Option<bool> = None;
    loop {
        let timeout = if life.running { 120 } else { -1 };
        d.wait(&[], timeout);
        if d.closed() {
            return 0;
        }
        let mut dirty = false;
        while let Some(m) = d.next_event() {
            match m {
                Msg::CloseRequest { .. } => return 0,
                Msg::Configure { w, h, .. } => {
                    let _ = win.resize(w, h);
                    life.resize(
                        (w as i32 / CELL).max(1) as usize,
                        ((h as i32 - BAR) / CELL).max(1) as usize,
                    );
                    dirty = true;
                }
                Msg::Key { code, state: 1, .. } => {
                    match code {
                        key::SPACE => life.running = !life.running,
                        c if c == key::Q + 3 => life.randomize(), // R
                        c if c == key::Z + 2 => {
                            life.cells.iter_mut().for_each(|c| *c = false); // C
                            life.gen = 0;
                        }
                        c if c == key::Z + 5 => life.step(), // N
                        key::ESC => return 0,
                        _ => {}
                    }
                    dirty = true;
                }
                Msg::Pointer {
                    kind,
                    x,
                    y,
                    button: b,
                    buttons,
                    ..
                } => {
                    let cell =
                        (y >= BAR).then(|| ((x / CELL) as usize, ((y - BAR) / CELL) as usize));
                    if kind == pointer::DOWN && b == button::LEFT {
                        if let Some((cx, cy)) =
                            cell.filter(|&(cx, cy)| cx < life.cols && cy < life.rows)
                        {
                            let v = !life.cells[cy * life.cols + cx];
                            painting = Some(v);
                            life.cells[cy * life.cols + cx] = v;
                            dirty = true;
                        }
                    } else if kind == pointer::MOVE && buttons & button::LEFT != 0 {
                        if let (Some(v), Some((cx, cy))) = (painting, cell) {
                            if cx < life.cols && cy < life.rows {
                                life.cells[cy * life.cols + cx] = v;
                                dirty = true;
                            }
                        }
                    } else if kind == pointer::UP {
                        painting = None;
                    }
                }
                _ => {}
            }
        }
        if life.running && painting.is_none() {
            life.step();
            dirty = true;
        }
        if dirty {
            life.draw(&mut win);
        }
    }
}
