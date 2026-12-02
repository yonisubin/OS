//! files: a file manager. Double-click (or Enter) opens folders, text in
//! Text Editor, images in Image Viewer, and runs programs in a terminal.
//!
//!   files [directory]
#![no_std]
#![no_main]

extern crate alloc;

use abi::input::key;
use abi::mode::*;
use gfx::font::SANS;
use gfx::{rgb, Rect};
use gui::theme::*;
use gui::widgets::{Button, FieldAction, ListAction, ListItem, ListView, TextField};
use gui::{flags, Display, Msg, Window};
use ulib::prelude::*;

const TOOLBAR: i32 = 40;
const STATUS: i32 = 24;

struct Entry {
    name: String,
    mode: u32,
    size: u64,
}

fn human(n: u64) -> String {
    match n {
        0..=1023 => format!("{n} B"),
        1024..=1_048_575 => format!("{}.{} KiB", n / 1024, n % 1024 * 10 / 1024),
        _ => format!("{}.{} MiB", n >> 20, ((n & 0xfffff) * 10) >> 20),
    }
}

fn kind_color(e: &Entry) -> gfx::Color {
    match e.mode & S_IFMT {
        S_IFDIR => rgb(0xf5, 0xbd, 0x2e),
        S_IFLNK => rgb(0x39, 0xc5, 0xcf),
        S_IFCHR | S_IFBLK => rgb(0xb0, 0x83, 0xf0),
        _ if e.mode & 0o111 != 0 => rgb(0x57, 0xab, 0x5a),
        _ if is_image(&e.name) => rgb(0x53, 0x9b, 0xf5),
        _ => rgb(0xc4, 0xcb, 0xd4),
    }
}

fn is_image(name: &str) -> bool {
    [".ppm", ".pgm", ".bmp"]
        .iter()
        .any(|x| name.to_ascii_lowercase().ends_with(x))
}

struct Files {
    win: Window,
    path: String,
    entries: Vec<Entry>,
    list: ListView,
    up: Button,
    home: Button,
    field: TextField,
    status: String,
}

impl Files {
    fn layout(&mut self) {
        let (w, h) = (self.win.width as i32, self.win.height as i32);
        self.up.rect = Rect::new(8, 6, 44, BUTTON_H);
        self.home.rect = Rect::new(56, 6, 60, BUTTON_H);
        self.field.rect = Rect::new(124, 6, w - 132, BUTTON_H);
        self.list.rect = Rect::new(0, TOOLBAR, w, h - TOOLBAR - STATUS);
    }

    fn load(&mut self, path: &str) {
        let path = if path.is_empty() { "/" } else { path };
        match fs::read_dir(path) {
            Ok(list) => {
                let mut entries: Vec<Entry> = list
                    .into_iter()
                    .filter(|e| e.name != "." && e.name != "..")
                    .map(|e| {
                        let st = fs::lstat(&fs::join(path, &e.name)).ok();
                        Entry {
                            name: e.name,
                            mode: st.map_or(0, |s| s.mode),
                            size: st.map_or(0, |s| s.size),
                        }
                    })
                    .collect();
                entries.sort_by(|a, b| {
                    let (da, db) = (a.mode & S_IFMT == S_IFDIR, b.mode & S_IFMT == S_IFDIR);
                    db.cmp(&da)
                        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                });
                let items = entries
                    .iter()
                    .map(|e| {
                        let mut it = ListItem::new(&e.name);
                        it.icon = Some(kind_color(e));
                        it.detail = if e.mode & S_IFMT == S_IFDIR {
                            String::from("folder")
                        } else {
                            human(e.size)
                        };
                        it.bold = e.mode & S_IFMT == S_IFDIR;
                        it
                    })
                    .collect();
                self.list.set_items(items);
                self.status = format!("{} items", entries.len());
                self.entries = entries;
                self.path = String::from(path);
                self.field.set_text(path);
                self.win
                    .set_title(&format!("{} — Files", fs::basename(path).max("/")));
            }
            Err(e) => self.status = format!("{path}: {e}"),
        }
    }

    fn open(&mut self, i: usize) {
        let Some(e) = self.entries.get(i) else { return };
        let full = fs::join(&self.path, &e.name);
        let is_dir =
            e.mode & S_IFMT == S_IFDIR || (e.mode & S_IFMT == S_IFLNK && fs::is_dir(&full));
        if is_dir {
            self.load(&full);
        } else if is_image(&e.name) {
            let _ = gui::spawn("/bin/imgview", &[&full]);
        } else if e.mode & 0o111 != 0 && e.mode & S_IFMT == S_IFREG {
            let _ = gui::spawn("/bin/term", &[&full]);
        } else {
            let _ = gui::spawn("/bin/textpad", &[&full]);
        }
    }

    fn draw(&mut self) {
        let (w, h) = (self.win.width as i32, self.win.height as i32);
        let status = self.status.clone();
        let sel = self.list.selected.and_then(|i| self.entries.get(i));
        let info = sel.map(|e| format!("{}   {:o}   {}", e.name, e.mode & 0o7777, human(e.size)));
        let mut c = self.win.canvas();
        c.fill_rect(Rect::new(0, 0, w, TOOLBAR), WINDOW_BG);
        c.fill_rect(Rect::new(0, TOOLBAR - 1, w, 1), BORDER);
        self.up.draw(&mut c);
        self.home.draw(&mut c);
        self.field.draw(&mut c);
        self.list.draw(&mut c);
        let sb = Rect::new(0, h - STATUS, w, STATUS);
        c.fill_rect(sb, WINDOW_BG);
        c.fill_rect(Rect::new(0, sb.y, w, 1), BORDER);
        c.text_clipped(
            SANS,
            Rect::new(8, sb.y, w / 2 - 8, sb.h),
            &status,
            TEXT_MUTED,
        );
        if let Some(i) = info {
            let iw = SANS.width(&i) as i32;
            c.text_clipped(
                SANS,
                Rect::new((w - iw - 8).max(w / 2), sb.y, w / 2 - 8, sb.h),
                &i,
                TEXT_MUTED,
            );
        }
        self.win.present_all();
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let Ok(mut d) = Display::connect() else {
        eprintln!("files: no window server");
        return 1;
    };
    let win = d
        .create_window(
            "Files",
            -1,
            -1,
            460,
            420,
            flags::DECORATED | flags::RESIZABLE,
        )
        .unwrap();
    gui::apps::set_window_icon(&win, gui::apps::Icon::Files);
    let start = env::args()
        .get(1)
        .cloned()
        .or_else(|| env::var("HOME").map(String::from))
        .unwrap_or_else(|| String::from("/"));
    let mut f = Files {
        win,
        path: String::new(),
        entries: Vec::new(),
        list: ListView::new(),
        up: Button::new("Up"),
        home: Button::new("Home"),
        field: TextField::new(""),
        status: String::new(),
    };
    f.layout();
    f.load(&start);
    f.draw();
    loop {
        d.wait(&[], -1);
        if d.closed() {
            return 0;
        }
        let mut redraw = false;
        while let Some(m) = d.next_event() {
            match &m {
                Msg::CloseRequest { .. } => return 0,
                Msg::Configure { w, h, .. } => {
                    let _ = f.win.resize(*w, *h);
                    f.layout();
                    redraw = true;
                    continue;
                }
                Msg::Key {
                    code: key::BACKSPACE,
                    state: 1,
                    ..
                } if !f.field.focused => {
                    let parent = String::from(fs::dirname(&f.path));
                    f.load(&parent);
                    redraw = true;
                    continue;
                }
                _ => {}
            }
            let (up, r1) = f.up.event(&m);
            let (home, r2) = f.home.event(&m);
            redraw |= r1 || r2;
            if up {
                let parent = String::from(fs::dirname(&f.path));
                f.load(&parent);
                redraw = true;
            }
            if home {
                let h = String::from(env::var("HOME").unwrap_or("/"));
                f.load(&h);
                redraw = true;
            }
            match f.field.event(&m) {
                FieldAction::Submit => {
                    let p = f.field.text.clone();
                    f.field.focused = false;
                    f.load(&p);
                    redraw = true;
                }
                FieldAction::None => {}
                _ => redraw = true,
            }
            if !f.field.focused {
                match f.list.event(&m) {
                    ListAction::Activated(i) => {
                        f.open(i);
                        redraw = true;
                    }
                    ListAction::None => {}
                    _ => redraw = true,
                }
            }
        }
        if redraw {
            f.draw();
        }
        gui::reap_children();
    }
}
