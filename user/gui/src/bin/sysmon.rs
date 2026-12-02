//! sysmon: CPU and memory graphs and the process list, from /proc.
//! Select a process and press "End process" (or Delete) to send SIGTERM.
#![no_std]
#![no_main]

extern crate alloc;

use abi::input::key;
use alloc::collections::VecDeque;
use gfx::font::{SANS, SANS_BOLD};
use gfx::{rgb, Canvas, Rect};
use gui::theme::*;
use gui::widgets::{Button, ListAction, ListItem, ListView};
use gui::{flags, Display, Msg, Window};
use ulib::prelude::*;

const HISTORY: usize = 120;
const GRAPH_H: i32 = 90;

struct Proc {
    pid: u32,
    name: String,
    state: String,
    cpu_ticks: u64,
    rss_kb: u64,
}

fn read_cpu() -> Option<(u64, u64)> {
    let s = fs::read_to_string("/proc/stat").ok()?;
    let line = s.lines().next()?;
    let v: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|x| x.parse().ok())
        .collect();
    let idle = *v.get(3)?;
    Some((v.iter().sum(), idle))
}

fn read_mem() -> (u64, u64) {
    let s = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let get = |k: &str| {
        s.lines()
            .find(|l| l.starts_with(k))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse().ok())
            .unwrap_or(0u64)
    };
    (get("MemTotal:"), get("MemFree:"))
}

fn read_procs() -> Vec<Proc> {
    let mut v = Vec::new();
    for e in fs::read_dir("/proc").unwrap_or_default() {
        let Ok(pid) = e.name.parse::<u32>() else {
            continue;
        };
        let Ok(stat) = fs::read_to_string(&format!("/proc/{pid}/stat")) else {
            continue;
        };
        // pid (comm) state ppid pgid sid utime stime nice start rss uid
        let (Some(l), Some(r)) = (stat.find('('), stat.rfind(')')) else {
            continue;
        };
        let name = String::from(&stat[l + 1..r]);
        let f: Vec<&str> = stat[r + 1..].split_whitespace().collect();
        let n = |i: usize| f.get(i).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
        v.push(Proc {
            pid,
            name,
            state: String::from(*f.first().unwrap_or(&"?")),
            cpu_ticks: n(4) + n(5),
            rss_kb: n(8) * 4,
        });
    }
    v.sort_by_key(|p| p.pid);
    v
}

struct Monitor {
    win: Window,
    cpu: VecDeque<u32>,
    mem: VecDeque<u32>,
    last_cpu: Option<(u64, u64)>,
    mem_kb: (u64, u64),
    load: String,
    procs: Vec<Proc>,
    list: ListView,
    kill: Button,
}

fn graph(
    c: &mut Canvas,
    r: Rect,
    data: &VecDeque<u32>,
    line: gfx::Color,
    fill: gfx::Color,
    label: &str,
) {
    c.fill_rect(r, rgb(0x10, 0x16, 0x21));
    for i in 1..4 {
        c.fill_rect(
            Rect::new(r.x, r.y + r.h * i / 4, r.w, 1),
            rgb(0x1f, 0x29, 0x37),
        );
    }
    let n = data.len();
    let step = r.w as f32 / (HISTORY - 1) as f32;
    let mut prev: Option<(i32, i32)> = None;
    for (i, &v) in data.iter().enumerate() {
        let x = r.x + r.w - 1 - ((n - 1 - i) as f32 * step) as i32;
        let y = r.bottom() - 1 - (v.min(100) as i32 * (r.h - 2)) / 100;
        c.fill_rect_alpha(
            Rect::new(x, y, (step as i32).max(1), r.bottom() - y),
            fill,
            90,
        );
        if let Some((px, py)) = prev {
            c.line(px, py, x, y, line);
            c.line(px, py + 1, x, y + 1, line);
        }
        prev = Some((x, y));
    }
    c.text(SANS_BOLD, r.x + 8, r.y + 6, label, rgb(0xe6, 0xed, 0xf3));
}

impl Monitor {
    fn sample(&mut self) {
        if let Some(now) = read_cpu() {
            if let Some(last) = self.last_cpu {
                let total = now.0.saturating_sub(last.0).max(1);
                let idle = now.1.saturating_sub(last.1);
                let busy = (100 * (total - idle.min(total)) / total) as u32;
                push(&mut self.cpu, busy);
            }
            self.last_cpu = Some(now);
        }
        self.mem_kb = read_mem();
        let (t, f) = self.mem_kb;
        push(
            &mut self.mem,
            (100 * t.saturating_sub(f)).checked_div(t).unwrap_or(0) as u32,
        );
        self.load = fs::read_to_string("/proc/loadavg")
            .map(|s| s.split_whitespace().take(3).collect::<Vec<_>>().join(" "))
            .unwrap_or_default();
        let sel = self
            .list
            .selected
            .and_then(|i| self.procs.get(i))
            .map(|p| p.pid);
        self.procs = read_procs();
        let top = self.list.top;
        self.list.items = self
            .procs
            .iter()
            .map(|p| {
                let mut it = ListItem::new(&format!("{:>5}  {}", p.pid, p.name));
                it.detail = format!(
                    "{}   {} KiB   {}.{:02}s",
                    p.state,
                    p.rss_kb,
                    p.cpu_ticks / 100,
                    p.cpu_ticks % 100
                );
                it
            })
            .collect();
        self.list.selected = sel.and_then(|pid| self.procs.iter().position(|p| p.pid == pid));
        self.list.top = top.min(self.list.items.len().saturating_sub(1));
    }

    fn layout(&mut self) {
        let (w, h) = (self.win.width as i32, self.win.height as i32);
        let y = 16 + 2 * (GRAPH_H + 30) + 8;
        self.list.rect = Rect::new(12, y + 22, w - 24, h - y - 22 - 48);
        self.kill.rect = Rect::new(w - 132, h - 40, 120, BUTTON_H);
    }

    fn draw(&mut self) {
        let (w, h) = (self.win.width as i32, self.win.height as i32);
        let cpu_now = self.cpu.back().copied().unwrap_or(0);
        let (t, f) = self.mem_kb;
        let cpu_label = format!("CPU  {cpu_now}%   load {}", self.load);
        let mem_label = format!("Memory  {} / {} MiB used", (t - f.min(t)) / 1024, t / 1024);
        let count = format!("Processes ({})", self.procs.len());
        let (cpu, mem) = (self.cpu.clone(), self.mem.clone());
        let mut c = self.win.canvas();
        c.clear(WINDOW_BG);
        graph(
            &mut c,
            Rect::new(12, 16, w - 24, GRAPH_H),
            &cpu,
            rgb(0x34, 0xd3, 0x99),
            rgb(0x10, 0xb9, 0x81),
            &cpu_label,
        );
        graph(
            &mut c,
            Rect::new(12, 16 + GRAPH_H + 30, w - 24, GRAPH_H),
            &mem,
            rgb(0x60, 0xa5, 0xfa),
            rgb(0x3b, 0x82, 0xf6),
            &mem_label,
        );
        let y = 16 + 2 * (GRAPH_H + 30) + 8;
        c.text(SANS_BOLD, 12, y, &count, TEXT);
        c.text(SANS, 160, y, "state · memory · CPU time", TEXT_MUTED);
        c.fill_rect(self.list.rect.inset(-1), BORDER);
        self.list.draw(&mut c);
        self.kill.draw(&mut c);
        let _ = h;
        self.win.present_all();
    }

    fn kill_selected(&mut self) {
        if let Some(p) = self.list.selected.and_then(|i| self.procs.get(i)) {
            if p.pid > 1 {
                let _ = sys::kill(p.pid as i32, abi::signal::SIGTERM);
            }
        }
    }
}

fn push(q: &mut VecDeque<u32>, v: u32) {
    if q.len() >= HISTORY {
        q.pop_front();
    }
    q.push_back(v);
}

#[no_mangle]
pub fn main() -> i32 {
    let Ok(mut d) = Display::connect() else {
        eprintln!("sysmon: no window server");
        return 1;
    };
    let win = d
        .create_window(
            "System Monitor",
            -1,
            -1,
            520,
            520,
            flags::DECORATED | flags::RESIZABLE,
        )
        .unwrap();
    gui::apps::set_window_icon(&win, gui::apps::Icon::Monitor);
    let mut m = Monitor {
        win,
        cpu: VecDeque::new(),
        mem: VecDeque::new(),
        last_cpu: None,
        mem_kb: (0, 0),
        load: String::new(),
        procs: Vec::new(),
        list: ListView::new(),
        kill: Button::new("End process"),
    };
    m.layout();
    m.sample();
    m.draw();
    let mut next = gui::now_ms() + 1000;
    loop {
        let wait = next.saturating_sub(gui::now_ms()) as i32;
        d.wait(&[], wait.max(1));
        if d.closed() {
            return 0;
        }
        let mut redraw = false;
        while let Some(e) = d.next_event() {
            match &e {
                Msg::CloseRequest { .. } => return 0,
                Msg::Configure { w, h, .. } => {
                    let _ = m.win.resize(*w, *h);
                    m.layout();
                    redraw = true;
                    continue;
                }
                Msg::Key {
                    code: key::DELETE,
                    state: 1,
                    ..
                } => {
                    m.kill_selected();
                    continue;
                }
                _ => {}
            }
            let (clicked, r) = m.kill.event(&e);
            if clicked {
                m.kill_selected();
            }
            redraw |= r;
            if m.list.event(&e) != ListAction::None {
                redraw = true;
            }
        }
        if gui::now_ms() >= next {
            next = gui::now_ms() + 1000;
            m.sample();
            redraw = true;
        }
        if redraw {
            m.draw();
        }
    }
}
