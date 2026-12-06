//! desktop: the wallpaper with application icons and the contents of
//! `~/Desktop`, and the panel at the bottom of the screen (launcher menu,
//! open windows, workspace pager, clock).
//! Started by wsd. Opens a terminal at start (`desktop --no-terminal` to skip).
#![no_std]
#![no_main]

extern crate alloc;

use abi::input::key;
use gfx::font::{SANS, SANS_BOLD, SANS_LARGE};
use gfx::Surface;
use gfx::{rgb, Rect};
use gui::apps::{self, draw_icon, App, Icon};
use gui::panelui::*;
use gui::theme::*;
use gui::widgets::ClickTracker;
use gui::{flags, Display, Msg, Window};
use ui::config::{mix, Appearance};
use ulib::prelude::*;
use wsproto::{button, pointer, WindowInfo};

const ICON: i32 = 44;
const CELL_W: i32 = 96;
const CELL_H: i32 = 84;
const START_W: i32 = 92;
const TASK_W: i32 = 160;
const MENU_ROW: i32 = 34;
/// Workspace pager cell width.
const PAGER_W: i32 = 36;
/// `panel_hit` codes for the start button and the pager cells.
const HIT_START: usize = usize::MAX;
const HIT_PAGER: usize = usize::MAX - 16;
/// The launcher's link to the session dialog.
const POWER: &str = "Power…";
const HIT_BELL: usize = usize::MAX - 1;
const HIT_CLOCK: usize = usize::MAX - 2;
const HIT_METER: usize = usize::MAX - 3;

/// A popup opened from the panel's status area.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pop {
    Calendar(i32, u32),
    History,
}

struct Desktop {
    apps: Vec<App>,
    /// `~/Desktop` entries (name, is a folder), shown after the apps.
    files: Vec<(String, bool)>,
    wall: Window,
    panel: Window,
    menu: Option<Window>,
    menu_hover: Option<usize>,
    selected_icon: Option<usize>,
    icon_clicks: ClickTracker,
    windows: Vec<WindowInfo>,
    panel_hover: Option<usize>,
    clock: String,
    width: i32,
    /// Workspace shown and how many there are.
    workspace: u8,
    workspaces: u8,
    /// Settings, and the wallpaper picture scaled to the wall (with its path).
    look: Appearance,
    wallpaper: Option<(String, Surface)>,
    /// Notifications received (title, body), newest first, and how many
    /// are unread; "do not disturb".
    history: Vec<(String, String)>,
    unread: usize,
    quiet: bool,
    popup: Option<(Pop, Window)>,
    cpu_prev: (u64, u64),
    cpu: u32,
    mem: u32,
}

fn clock_text(look: &Appearance) -> String {
    let (_, _, _, h, m, s, _) = ulib::time::civil(ulib::time::now());
    look.clock(h, m, s)
}

/// A picture scaled to cover `w` x `h` (cropping what sticks out).
fn load_wallpaper(path: &str, w: u32, h: u32) -> Option<Surface> {
    let img = gfx::image::decode(&fs::read(path).ok()?).ok()?;
    if img.width == 0 || img.height == 0 {
        return None;
    }
    // Scale by the larger ratio so no edge is left uncovered.
    let (sw, sh) = (img.width as u64, img.height as u64);
    let (dw, dh) = if w as u64 * sh > h as u64 * sw {
        (w as u64, sh * w as u64 / sw)
    } else {
        (sw * h as u64 / sh, h as u64)
    };
    let mut out = Surface::new(w, h, 0);
    let dst = Rect::new(
        (w as i32 - dw as i32) / 2,
        (h as i32 - dh as i32) / 2,
        dw as i32,
        dh as i32,
    );
    out.canvas().blit_scaled(&img.view(), dst);
    Some(out)
}

fn launch(app: &App) {
    let _ = gui::spawn(&app.path, &[]);
}

/// Starts the programs in `~/.config/autostart/*.app` (the same format as
/// `/usr/share/applications`).
fn autostart() {
    let dir = fs::join(env::var("HOME").unwrap_or("/"), ".config/autostart");
    let mut names: Vec<String> = fs::read_dir(&dir)
        .unwrap_or_default()
        .into_iter()
        .map(|e| e.name)
        .filter(|n| n.ends_with(".app"))
        .collect();
    names.sort();
    for n in names {
        let Ok(text) = fs::read(&fs::join(&dir, &n)) else {
            continue;
        };
        if let Some(app) = apps::parse_app(&n, &String::from_utf8_lossy(&text)) {
            launch(&app);
        }
    }
}

fn desktop_dir() -> String {
    fs::join(env::var("HOME").unwrap_or("/"), "Desktop")
}

/// The `~/Desktop` folder's entries, folders first.
fn desktop_files() -> Vec<(String, bool)> {
    let dir = desktop_dir();
    let mut v: Vec<(String, bool)> = fs::read_dir(&dir)
        .unwrap_or_default()
        .into_iter()
        .filter(|e| !e.name.starts_with('.'))
        .map(|e| {
            let dir = fs::is_dir(&fs::join(&dir, &e.name));
            (e.name, dir)
        })
        .collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v
}

fn file_icon(name: &str, dir: bool) -> Icon {
    if dir {
        return Icon::Files;
    }
    if ui::files::is_image(name) {
        Icon::Viewer
    } else {
        Icon::Editor
    }
}

impl Desktop {
    fn icon_rect(&self, i: usize) -> Rect {
        let rows = ((self.wall.height as i32 - 16) / CELL_H).max(1) as usize;
        let (col, row) = (i / rows, i % rows);
        Rect::new(
            12 + col as i32 * CELL_W,
            12 + row as i32 * CELL_H,
            CELL_W,
            CELL_H,
        )
    }

    /// Every wall icon: (label, picture).
    fn wall_icons(&self) -> Vec<(String, Icon)> {
        let mut v: Vec<(String, Icon)> =
            self.apps.iter().map(|a| (a.name.clone(), a.icon)).collect();
        v.extend(
            self.files
                .iter()
                .map(|(n, d)| (n.clone(), file_icon(n, *d))),
        );
        v
    }

    /// Opens wall icon `i`: an application, or a `~/Desktop` entry with its
    /// default application (folders in the file manager).
    fn activate(&self, i: usize) {
        if let Some(app) = self.apps.get(i) {
            launch(app);
        } else if let Some((name, dir)) = self.files.get(i - self.apps.len()) {
            let p = fs::join(&desktop_dir(), name);
            if *dir {
                let _ = gui::spawn("/bin/files", &[&p]);
            } else if let Err(e) = gui::assoc::open(&p) {
                eprintln!("desktop: {e}");
            }
        }
    }

    /// Re-reads `~/Desktop`; redraws when it changed.
    fn refresh_files(&mut self) {
        let f = desktop_files();
        if f != self.files {
            self.files = f;
            if self
                .selected_icon
                .is_some_and(|i| i >= self.apps.len() + self.files.len())
            {
                self.selected_icon = None;
            }
            self.draw_wall();
        }
    }

    /// Applies changed settings.
    fn reload_settings(&mut self) {
        self.look = gui::config::appearance();
        self.quiet =
            gui::config::load(gui::config::DESKTOP).get_bool("notifications", "dnd", false);
        let path = self.look.wallpaper.clone();
        if path.is_empty() {
            self.wallpaper = None;
        } else if self.wallpaper.as_ref().map(|w| &w.0) != Some(&path) {
            let (w, h) = (self.wall.width, self.wall.height);
            self.wallpaper = load_wallpaper(&path, w, h).map(|s| (path, s));
        }
        if !self.look.show_icons {
            self.selected_icon = None;
        }
        self.clock = clock_text(&self.look);
        self.draw_wall();
        self.draw_panel();
    }

    fn draw_wall(&mut self) {
        let (w, h) = (self.wall.width as i32, self.wall.height as i32);
        let apps = if self.look.show_icons {
            self.wall_icons()
        } else {
            Vec::new()
        };
        let sel = self.selected_icon;
        let rects: Vec<Rect> = (0..apps.len()).map(|i| self.icon_rect(i)).collect();
        let (top, bottom) = self.look.backdrop;
        let picture = self.wallpaper.as_ref().map(|w| &w.1);
        let mut c = self.wall.canvas();
        match picture {
            Some(p) => c.blit(&p.view(), 0, 0),
            None => {
                c.fill_gradient(Rect::new(0, 0, w, h), top, bottom);
                // Watermark, in a lighter shade of the background.
                let t = "Rux32";
                let tw = SANS_LARGE.width(t) as i32;
                let white = rgb(0xff, 0xff, 0xff);
                c.text(SANS_LARGE, w - tw - 24, h - 56, t, mix(bottom, white, 110));
                let sub = "a UNIX-like OS in Rust for RISC-V";
                let sw = SANS.width(sub) as i32;
                c.text(SANS, w - sw - 24, h - 30, sub, mix(bottom, white, 80));
            }
        }
        for (i, (name, icon)) in apps.iter().enumerate() {
            let cell = rects[i];
            if sel == Some(i) {
                c.fill_round_rect(cell.inset(4), 6, rgb(0x3b, 0x5e, 0x9a));
            }
            let ir = Rect::new(cell.x + (CELL_W - ICON) / 2, cell.y + 6, ICON, ICON);
            draw_icon(&mut c, *icon, ir);
            let label = Rect::new(cell.x + 2, cell.y + ICON + 10, CELL_W - 4, 18);
            let lw = SANS.width(name) as i32;
            let lx = label.x + ((label.w - lw) / 2).max(0);
            // Text with a soft shadow for contrast.
            c.text_clipped(
                SANS,
                Rect::new(lx + 1, label.y + 1, label.w, label.h),
                name,
                rgb(0, 0, 0),
            );
            c.text_clipped(
                SANS,
                Rect::new(lx, label.y, label.w, label.h),
                name,
                rgb(0xff, 0xff, 0xff),
            );
        }
        self.wall.present_all();
    }

    /// Windows on the current workspace (the task buttons).
    fn tasks(&self) -> Vec<WindowInfo> {
        self.windows
            .iter()
            .filter(|w| w.workspace == self.workspace)
            .cloned()
            .collect()
    }

    fn clock_w(&self) -> i32 {
        SANS_BOLD.width(&self.clock) as i32 + 24
    }

    fn bell_rect(&self) -> Rect {
        Rect::new(
            self.panel.width as i32 - self.clock_w() - BELL_W - 2,
            4,
            BELL_W,
            PANEL_H - 8,
        )
    }

    fn meter_rect(&self) -> Rect {
        let b = self.bell_rect();
        Rect::new(b.x - METER_W - 4, 6, METER_W, PANEL_H - 12)
    }

    fn clock_rect(&self) -> Rect {
        let w = self.panel.width as i32;
        Rect::new(w - self.clock_w(), 0, self.clock_w(), PANEL_H)
    }

    fn pager_rect(&self, i: usize) -> Rect {
        let n = self.workspaces as i32;
        let x0 = self.meter_rect().x - 6 - n * (PAGER_W + 2);
        Rect::new(x0 + i as i32 * (PAGER_W + 2), 6, PAGER_W, PANEL_H - 12)
    }

    /// Task buttons share the space between the start button and the
    /// pager, narrowing when there are many.
    fn task_rect(&self, i: usize) -> Rect {
        let n = self
            .windows
            .iter()
            .filter(|w| w.workspace == self.workspace)
            .count()
            .max(1) as i32;
        let x0 = START_W + 12;
        let avail = self.pager_rect(0).x - 6 - x0;
        let w = (avail / n - 6).clamp(40, TASK_W);
        Rect::new(x0 + i as i32 * (w + 6), 4, w, PANEL_H - 8)
    }

    fn draw_panel(&mut self) {
        let (w, h) = (self.panel.width as i32, self.panel.height as i32);
        let menu_open = self.menu.is_some();
        let hover = self.panel_hover;
        let windows = self.tasks();
        let clock = self.clock.clone();
        let rects: Vec<Rect> = (0..windows.len()).map(|i| self.task_rect(i)).collect();
        let pager: Vec<Rect> = (0..self.workspaces as usize)
            .map(|i| self.pager_rect(i))
            .collect();
        let all = self.windows.clone();
        let (bell, meter) = (self.bell_rect(), self.meter_rect());
        let (unread, quiet, cpu, mem) = (self.unread, self.quiet, self.cpu, self.mem);
        let task_end = pager.first().map_or(w - self.clock_w(), |p| p.x - 6);
        let (cur, sw, sh) = (
            self.workspace as usize,
            self.width.max(1),
            self.wall.height as i32 + PANEL_H,
        );
        let mut c = self.panel.canvas();
        c.fill_gradient(
            Rect::new(0, 0, w, h),
            rgb(0x24, 0x2b, 0x38),
            rgb(0x16, 0x1b, 0x24),
        );
        c.fill_rect(Rect::new(0, 0, w, 1), rgb(0x3d, 0x47, 0x58));
        // Start button.
        let sb = Rect::new(6, 4, START_W, h - 8);
        let bg = if menu_open {
            ACCENT
        } else if hover == Some(HIT_START) {
            rgb(0x3a, 0x45, 0x58)
        } else {
            rgb(0x2c, 0x35, 0x45)
        };
        c.fill_round_rect(sb, 5, bg);
        c.fill_round_rect(
            Rect::new(sb.x + 8, sb.y + 7, 14, 14),
            3,
            rgb(0x60, 0xa5, 0xfa),
        );
        c.text(
            SANS_BOLD,
            sb.x + 30,
            sb.y + (sb.h - 16) / 2,
            "Rux32",
            rgb(0xff, 0xff, 0xff),
        );
        // Workspace pager: each cell shows its windows in miniature.
        for (i, &pr) in pager.iter().enumerate() {
            let bg = if i == cur {
                rgb(0x3b, 0x5b, 0x96)
            } else if hover == Some(HIT_PAGER + i) {
                rgb(0x34, 0x3e, 0x50)
            } else {
                rgb(0x26, 0x2e, 0x3c)
            };
            c.fill_rect(pr, bg);
            c.stroke_rect(pr, rgb(0x4a, 0x55, 0x68));
            for win in all
                .iter()
                .filter(|x| x.workspace as usize == i && !x.minimized)
            {
                let mr = Rect::new(
                    pr.x + 1 + win.x * (pr.w - 2) / sw,
                    pr.y + 1 + win.y * (pr.h - 2) / sh,
                    (win.w as i32 * (pr.w - 2) / sw).max(2),
                    (win.h as i32 * (pr.h - 2) / sh).max(2),
                )
                .intersect(&pr.inset(1));
                c.fill_rect(mr, rgb(0x93, 0xa3, 0xb8));
                c.stroke_rect(mr, rgb(0xd6, 0xde, 0xe8));
            }
        }
        // Open windows.
        for (i, win) in windows.iter().enumerate() {
            let r = rects[i];
            if r.right() > task_end {
                break;
            }
            let bg = if win.focused && !win.minimized {
                rgb(0x3b, 0x5b, 0x96)
            } else if hover == Some(i) {
                rgb(0x34, 0x3e, 0x50)
            } else {
                rgb(0x26, 0x2e, 0x3c)
            };
            c.fill_round_rect(r, 4, bg);
            if win.focused && !win.minimized {
                c.fill_rect(
                    Rect::new(r.x + 8, r.bottom() - 2, r.w - 16, 2),
                    rgb(0x93, 0xc5, 0xfd),
                );
            }
            let fg = if win.minimized {
                rgb(0x9a, 0xa4, 0xb2)
            } else {
                rgb(0xf0, 0xf3, 0xf7)
            };
            let n = wsproto::LIST_ICON as i32;
            let tx = if win.icon.len() == (n * n) as usize {
                let img = gfx::Image {
                    width: n as u32,
                    height: n as u32,
                    stride: n as u32,
                    pixels: &win.icon,
                };
                c.blit_alpha(&img, r.x + 8, r.y + (r.h - n) / 2);
                r.x + 8 + n + 6
            } else {
                r.x + 10
            };
            c.text_clipped(
                SANS,
                Rect::new(tx, r.y, r.right() - 6 - tx, r.h),
                &win.title,
                fg,
            );
        }
        draw_meter(&mut c, meter, cpu, mem);
        draw_bell(&mut c, bell, unread, quiet, hover == Some(HIT_BELL));
        let cw = SANS_BOLD.width(&clock) as i32;
        c.text(
            SANS_BOLD,
            w - cw - 12,
            (h - 16) / 2,
            &clock,
            rgb(0xf0, 0xf3, 0xf7),
        );
        self.panel.present_all();
    }

    fn panel_hit(&self, x: i32, y: i32) -> Option<usize> {
        if Rect::new(6, 4, START_W, PANEL_H - 8).contains(x, y) {
            return Some(HIT_START);
        }
        if self.bell_rect().contains(x, y) {
            return Some(HIT_BELL);
        }
        if self.meter_rect().contains(x, y) {
            return Some(HIT_METER);
        }
        if self.clock_rect().contains(x, y) {
            return Some(HIT_CLOCK);
        }
        if let Some(i) = (0..self.workspaces as usize).find(|&i| self.pager_rect(i).contains(x, y))
        {
            return Some(HIT_PAGER + i);
        }
        (0..self.tasks().len()).find(|&i| self.task_rect(i).contains(x, y))
    }

    /// Opens (or, if it is open, closes) a status-area popup.
    fn toggle_popup(&mut self, d: &mut Display, pop: Pop) {
        let same = self.popup.as_ref().is_some_and(|(p, _)| {
            matches!(
                (p, pop),
                (Pop::History, Pop::History) | (Pop::Calendar(..), Pop::Calendar(..))
            )
        });
        self.popup = None;
        if same {
            return;
        }
        self.menu = None;
        let (w, h) = match pop {
            Pop::Calendar(..) => (CAL_W, CAL_H),
            Pop::History => (HIST_W, history_height(self.history.len())),
        };
        let x = (self.panel.width as i32 - w - 4).max(0);
        let y = self.wall.height as i32 - h - 4;
        if let Ok(win) = d.create_window("Panel popup", x, y, w as u32, h as u32, flags::POPUP) {
            self.popup = Some((pop, win));
            if pop == Pop::History {
                self.unread = 0;
                self.draw_panel();
            }
            self.draw_popup();
        }
    }

    fn draw_popup(&mut self) {
        let today = {
            let (y, m, d, ..) = ulib::time::civil(ulib::time::now());
            (y as i32, m, d)
        };
        let accent = gui::deco::Deco::from_appearance(&self.look).active_bottom;
        let (history, quiet) = (self.history.clone(), self.quiet);
        let Some((pop, win)) = self.popup.as_mut() else {
            return;
        };
        let mut c = win.canvas();
        match *pop {
            Pop::Calendar(y, m) => draw_calendar(&mut c, y, m, today, accent),
            Pop::History => draw_history(&mut c, &history, quiet),
        }
        win.present_all();
    }

    fn popup_click(&mut self, d: &mut Display, x: i32, y: i32) {
        let Some((pop, _)) = self.popup.as_ref() else {
            return;
        };
        match *pop {
            Pop::Calendar(yy, mm) => {
                let (ny, nm) = match calendar_hit(x, y) {
                    Some(CalHit::Prev) => ui::calendar::add_months(yy, mm, -1),
                    Some(CalHit::Next) => ui::calendar::add_months(yy, mm, 1),
                    Some(CalHit::Today) => {
                        let (y, m, ..) = ulib::time::civil(ulib::time::now());
                        (y as i32, m)
                    }
                    None => return,
                };
                if let Some(p) = self.popup.as_mut() {
                    p.0 = Pop::Calendar(ny, nm);
                }
                self.draw_popup();
            }
            Pop::History => match history_hit(x, y) {
                Some(HistHit::Quiet) => {
                    self.quiet = !self.quiet;
                    let v = if self.quiet { "yes" } else { "no" };
                    let _ = gui::config::set(gui::config::DESKTOP, "notifications", "dnd", v);
                    gui::config::changed(d);
                    self.draw_popup();
                    self.draw_panel();
                }
                Some(HistHit::Clear) => {
                    self.history.clear();
                    self.popup = None;
                    self.draw_panel();
                }
                None => {}
            },
        }
    }

    /// Refreshes the CPU and memory meter (about once a second).
    fn sample_meter(&mut self) {
        if let Some(now) = cpu_times() {
            self.cpu = cpu_percent(self.cpu_prev, now);
            self.cpu_prev = now;
        }
        self.mem = mem_percent();
    }

    fn open_menu(&mut self, d: &mut Display) {
        if self.menu.is_some() {
            self.menu = None;
            self.draw_panel();
            return;
        }
        let h = self.apps.len() as i32 * MENU_ROW + 44 + 8;
        let w = 240;
        let y = self.wall.height as i32 - h - 4;
        if let Ok(m) = d.create_window("Applications", 6, y, w as u32, h as u32, flags::POPUP) {
            self.menu = Some(m);
            self.menu_hover = None;
            self.draw_menu();
        }
        self.draw_panel();
    }

    fn draw_menu(&mut self) {
        let apps = self.apps.clone();
        let deco = gui::deco::Deco::from_appearance(&self.look);
        let hover = self.menu_hover;
        let Some(m) = self.menu.as_mut() else { return };
        let (w, h) = (m.width as i32, m.height as i32);
        let mut c = m.canvas();
        c.fill_rect(Rect::new(0, 0, w, h), rgb(0xc9, 0xce, 0xd6));
        c.fill_rect(Rect::new(1, 1, w - 2, h - 2), PANEL_BG);
        c.fill_gradient(
            Rect::new(1, 1, w - 2, 40),
            deco.active_top,
            deco.active_bottom,
        );
        c.text(SANS_BOLD, 14, 13, "Applications", deco.text_active);
        let pw = SANS.width(POWER) as i32;
        c.text(SANS, w - pw - 14, 13, POWER, deco.text_active);
        for (i, app) in apps.iter().enumerate() {
            let row = Rect::new(5, 44 + i as i32 * MENU_ROW, w - 10, MENU_ROW);
            let fg = if hover == Some(i) {
                c.fill_round_rect(row, 4, ACCENT_LIGHT);
                TEXT
            } else {
                TEXT
            };
            draw_icon(&mut c, app.icon, Rect::new(row.x + 6, row.y + 5, 24, 24));
            c.text(SANS, row.x + 40, row.y + (MENU_ROW - 16) / 2, &app.name, fg);
        }
        m.present_all();
    }

    fn menu_row(&self, y: i32) -> Option<usize> {
        let i = (y - 44).div_euclid(MENU_ROW);
        (y >= 44 && (i as usize) < self.apps.len()).then_some(i as usize)
    }

    fn event(&mut self, d: &mut Display, m: Msg) {
        let wall = self.wall.id;
        let panel = self.panel.id;
        let menu = self.menu.as_ref().map(|w| w.id);
        match m {
            Msg::WindowList { windows } => {
                self.windows = windows;
                self.draw_panel();
            }
            Msg::ConfigChanged => self.reload_settings(),
            Msg::Notification { title, body, .. } => {
                self.history.insert(0, (title, body));
                self.history.truncate(HIST_MAX);
                if !matches!(self.popup, Some((Pop::History, _))) {
                    self.unread += 1;
                }
                self.draw_panel();
            }
            Msg::Focus { id, focused: false }
                if self.popup.as_ref().is_some_and(|p| p.1.id == id) =>
            {
                self.popup = None;
            }
            Msg::Pointer {
                id,
                kind: pointer::DOWN,
                x,
                y,
                button: button::LEFT,
                ..
            } if self.popup.as_ref().is_some_and(|p| p.1.id == id) => self.popup_click(d, x, y),
            Msg::Workspace { current, count } => {
                if (current, count) != (self.workspace, self.workspaces) {
                    self.workspace = current;
                    self.workspaces = count.min(9);
                    self.draw_panel();
                }
            }
            Msg::Hotkey { code, .. } => match code {
                key::LEFTMETA => self.open_menu(d),
                _ if code == key::Q + 4 => {
                    // Ctrl+Alt+T
                    if let Some(app) = self.apps.iter().find(|a| a.path == "/bin/term") {
                        launch(app);
                    }
                }
                _ => {}
            },
            Msg::Focus { id, focused: false } if Some(id) == menu => {
                self.menu = None;
                self.draw_panel();
            }
            Msg::Key {
                id,
                code: key::ESC,
                state: 1,
                ..
            } if Some(id) == menu => {
                self.menu = None;
                self.draw_panel();
            }
            Msg::Pointer {
                id,
                kind,
                x,
                y,
                button: b,
                ..
            } if Some(id) == menu => match kind {
                pointer::MOVE | pointer::LEAVE => {
                    let h = if kind == pointer::LEAVE {
                        None
                    } else {
                        self.menu_row(y)
                    };
                    if h != self.menu_hover {
                        self.menu_hover = h;
                        self.draw_menu();
                    }
                }
                pointer::DOWN if b == button::LEFT => {
                    let mw = self.menu.as_ref().map_or(0, |m| m.width as i32);
                    if y < 40 && x > mw - 90 {
                        let _ = gui::spawn("/bin/session", &[]);
                        self.menu = None;
                        self.draw_panel();
                    } else if let Some(i) = self.menu_row(y) {
                        launch(&self.apps[i]);
                        self.menu = None;
                        self.draw_panel();
                    }
                }
                _ => {}
            },
            Msg::Pointer {
                id,
                kind,
                x,
                y,
                button: b,
                ..
            } if id == panel => match kind {
                pointer::MOVE | pointer::LEAVE => {
                    let h = if kind == pointer::LEAVE {
                        None
                    } else {
                        self.panel_hit(x, y)
                    };
                    if h != self.panel_hover {
                        self.panel_hover = h;
                        self.draw_panel();
                    }
                }
                pointer::DOWN if b == button::LEFT => match self.panel_hit(x, y) {
                    Some(HIT_START) => self.open_menu(d),
                    Some(HIT_BELL) => self.toggle_popup(d, Pop::History),
                    Some(HIT_CLOCK) => {
                        let (y, m, ..) = ulib::time::civil(ulib::time::now());
                        self.toggle_popup(d, Pop::Calendar(y as i32, m));
                    }
                    Some(HIT_METER) => {
                        let _ = gui::spawn("/bin/sysmon", &[]);
                    }
                    Some(i) if i >= HIT_PAGER => {
                        let ws = (i - HIT_PAGER) as u8;
                        let _ = d.send(&Msg::SetWorkspace { ws, wid: 0 });
                    }
                    Some(i) => {
                        let tasks = self.tasks();
                        let w = &tasks[i];
                        let msg = if w.focused && !w.minimized {
                            Msg::Minimize { wid: w.wid }
                        } else {
                            Msg::Activate { wid: w.wid }
                        };
                        let _ = d.send(&msg);
                    }
                    None => {}
                },
                _ => {}
            },
            Msg::Pointer {
                id,
                kind: pointer::DOWN,
                x,
                y,
                button: b,
                ..
            } if id == wall => {
                if self.menu.take().is_some() {
                    self.draw_panel();
                }
                let n = if self.look.show_icons {
                    self.apps.len() + self.files.len()
                } else {
                    0
                };
                let hit = (0..n).find(|&i| self.icon_rect(i).contains(x, y));
                let double = b == button::LEFT && self.icon_clicks.press(x, y);
                if hit != self.selected_icon {
                    self.selected_icon = hit;
                    self.draw_wall();
                }
                if let (Some(i), true) = (hit, double) {
                    self.activate(i);
                }
            }
            Msg::Key {
                id, code, state: 1, ..
            } if id == wall => {
                if let (key::ENTER, Some(i)) = (code, self.selected_icon) {
                    self.activate(i);
                }
            }
            _ => {}
        }
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let mut d = match Display::connect() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("desktop: cannot connect to the window server: {e}");
            return 1;
        }
    };
    let (w, h) = (d.width, d.height);
    let wall = d
        .create_window("Desktop", 0, 0, w, h - PANEL_H as u32, flags::BACKGROUND)
        .expect("desktop window");
    let panel = d
        .create_window(
            "Panel",
            0,
            (h - PANEL_H as u32) as i32,
            w,
            PANEL_H as u32,
            flags::PANEL,
        )
        .expect("panel window");
    // The usual folders of a home directory.
    let home = String::from(env::var("HOME").unwrap_or("/"));
    for dir in ["Desktop", "Documents", "Downloads", "Pictures"] {
        let _ = fs::mkdir(&fs::join(&home, dir), 0o755);
    }
    let mut desk = Desktop {
        apps: apps::installed(),
        files: desktop_files(),
        wall,
        panel,
        menu: None,
        menu_hover: None,
        selected_icon: None,
        icon_clicks: ClickTracker::default(),
        windows: Vec::new(),
        panel_hover: None,
        clock: String::new(),
        width: w as i32,
        workspace: 0,
        workspaces: wsproto::WORKSPACES,
        look: Appearance::default(),
        wallpaper: None,
        history: Vec::new(),
        unread: 0,
        quiet: false,
        popup: None,
        cpu_prev: cpu_times().unwrap_or((0, 0)),
        cpu: 0,
        mem: 0,
    };
    desk.reload_settings();
    if !env::args().iter().any(|a| a == "--no-terminal") {
        if let Some(app) = desk.apps.iter().find(|a| a.path == "/bin/term") {
            launch(app);
        }
    }
    autostart();
    loop {
        d.wait(&[], 1000);
        while let Some(m) = d.next_event() {
            desk.event(&mut d, m);
        }
        if d.closed() {
            return 0;
        }
        {
            desk.sample_meter();
            let now = clock_text(&desk.look);
            desk.clock = now;
            desk.draw_panel();
        }
        desk.refresh_files();
        gui::reap_children();
    }
}
