//! files: a file manager. Double-click (or Enter) opens folders, text in
//! Text Editor, images in Image Viewer, and runs programs in a terminal.
//! Drag files to other windows (as `text/uri-list`); files dropped on the
//! window are copied into the folder shown.
//!
//!   files [directory]
#![no_std]
#![no_main]

extern crate alloc;

use abi::input::key;
use abi::mode::*;
use gfx::rgb;
use gui::uiwin::UiWindow;
use gui::{flags, mime, Display};
use ui::{
    anon, column, node, toolbar, Action, Button, ListItem, ListView, StatusBar, TextField, Ui,
};
use ulib::prelude::*;

const UP: u32 = 1;
const HOME: u32 = 2;
const PATH: u32 = 3;
const LIST: u32 = 4;
const STATUS: u32 = 5;
const BACK: u32 = 10;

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
    path: String,
    entries: Vec<Entry>,
}

impl Files {
    fn load(&mut self, w: &mut UiWindow, path: &str) {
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
                        let mut it = ListItem::new(&e.name)
                            .color(kind_color(e))
                            .detail(&if e.mode & S_IFMT == S_IFDIR {
                                String::from("folder")
                            } else {
                                human(e.size)
                            });
                        if e.mode & S_IFMT == S_IFDIR {
                            it = it.bold();
                        }
                        it
                    })
                    .collect();
                if let Some(l) = w.ui.get_mut::<ListView>(LIST) {
                    l.set_items(items);
                }
                self.status(w, &format!("{} items", entries.len()));
                self.entries = entries;
                self.path = String::from(path);
                if let Some(f) = w.ui.get_mut::<TextField>(PATH) {
                    f.set_text(path);
                }
                w.win
                    .set_title(&format!("{} — Files", fs::basename(path).max("/")));
            }
            Err(e) => self.status(w, &format!("{path}: {e}")),
        }
    }

    fn status(&self, w: &mut UiWindow, s: &str) {
        if let Some(b) = w.ui.get_mut::<StatusBar>(STATUS) {
            b.left = String::from(s);
        }
    }

    fn open(&mut self, w: &mut UiWindow, i: usize) {
        let Some(e) = self.entries.get(i) else { return };
        let full = fs::join(&self.path, &e.name);
        let is_dir =
            e.mode & S_IFMT == S_IFDIR || (e.mode & S_IFMT == S_IFLNK && fs::is_dir(&full));
        if is_dir {
            self.load(w, &full);
        } else if is_image(&e.name) {
            let _ = gui::spawn("/bin/imgview", &[&full]);
        } else if e.mode & 0o111 != 0 && e.mode & S_IFMT == S_IFREG {
            let _ = gui::spawn("/bin/term", &[&full]);
        } else {
            let _ = gui::spawn("/bin/textpad", &[&full]);
        }
    }

    /// Full paths of the selected entries.
    fn selected(&self, w: &UiWindow) -> Vec<String> {
        w.ui.get::<ListView>(LIST)
            .map(|l| l.selection())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|i| self.entries.get(i))
            .map(|e| fs::join(&self.path, &e.name))
            .collect()
    }

    /// Copies dropped files into the current folder.
    fn receive(&mut self, w: &mut UiWindow, paths: Vec<String>) {
        let mut copied = 0;
        let mut err = None;
        for p in &paths {
            let dest = fs::join(&self.path, fs::basename(p));
            if dest == *p {
                continue;
            }
            match copy_file(p, &dest) {
                Ok(()) => copied += 1,
                Err(e) => err = Some(format!("{}: {e}", fs::basename(p))),
            }
        }
        let path = self.path.clone();
        self.load(w, &path);
        match err {
            Some(e) => self.status(w, &format!("Copied {copied} of {}; {e}", paths.len())),
            None => self.status(w, &format!("Copied {copied} file(s)")),
        }
    }
}

fn copy_file(from: &str, to: &str) -> Result<(), String> {
    let st = fs::stat(from).map_err(|e| format!("{e}"))?;
    if st.mode & S_IFMT != S_IFREG {
        return Err(String::from("only plain files can be copied here"));
    }
    if fs::exists(to) {
        return Err(String::from("already exists"));
    }
    let data = fs::read(from).map_err(|e| format!("{e}"))?;
    fs::write(to, &data).map_err(|e| format!("{e}"))?;
    let _ = fs::chmod(to, st.mode & 0o7777);
    Ok(())
}

#[no_mangle]
pub fn main() -> i32 {
    let Ok(mut d) = Display::connect() else {
        eprintln!("files: no window server");
        return 1;
    };
    let root = column([
        anon(toolbar(vec![
            node(UP, Button::new("Up").flat()).tip("Parent folder (Backspace)"),
            node(HOME, Button::new("Home").flat()),
            node(PATH, TextField::new("")).stretch(1),
        ])),
        node(LIST, ListView::new(Vec::new()).multi().draggable()).stretch(1),
        node(STATUS, StatusBar::new("")),
    ]);
    let mut ui = Ui::new(anon(root));
    ui.add_shortcut(key::BACKSPACE, 0, BACK);
    ui.set_focus(Some(LIST));
    let Ok(mut w) = UiWindow::new(
        &mut d,
        "Files",
        460,
        420,
        flags::DECORATED | flags::RESIZABLE,
        ui,
    ) else {
        return 1;
    };
    gui::apps::set_window_icon(&w.win, gui::apps::Icon::Files);
    w.win.set_size_limits(260, 200, 0, 0);
    let start = env::args()
        .get(1)
        .cloned()
        .or_else(|| env::var("HOME").map(String::from))
        .unwrap_or_else(|| String::from("/"));
    let mut f = Files {
        path: String::new(),
        entries: Vec::new(),
    };
    f.load(&mut w, &start);
    loop {
        w.render();
        d.wait(&[], w.timeout());
        if d.closed() {
            return 0;
        }
        while let Some(m) = d.next_event() {
            w.handle(&m);
        }
        w.tick();
        if w.close_requested {
            return 0;
        }
        for a in w.take_actions() {
            match a {
                Action::Clicked(UP) | Action::Command(BACK) => {
                    // Backspace in the path field edits it instead.
                    if matches!(a, Action::Command(_)) && w.ui.focus() == Some(PATH) {
                        continue;
                    }
                    let parent = String::from(fs::dirname(&f.path));
                    f.load(&mut w, &parent);
                }
                Action::Clicked(HOME) => {
                    let h = String::from(env::var("HOME").unwrap_or("/"));
                    f.load(&mut w, &h);
                }
                Action::Submitted(PATH) => {
                    let p =
                        w.ui.get::<TextField>(PATH)
                            .map(|t| t.text())
                            .unwrap_or_default();
                    f.load(&mut w, &p);
                    w.ui.set_focus(Some(LIST));
                }
                Action::Activated(LIST, i) => f.open(&mut w, i),
                Action::Selected(LIST, i) => {
                    if let Some(e) = f.entries.get(i) {
                        let s = format!("{}   {:o}   {}", e.name, e.mode & 0o7777, human(e.size));
                        if let Some(b) = w.ui.get_mut::<StatusBar>(STATUS) {
                            b.right = s;
                        }
                    }
                }
                Action::DragStart(LIST) => {
                    let paths = f.selected(&w);
                    let refs: Vec<&str> = paths.iter().map(|p| p.as_str()).collect();
                    w.start_drag(mime::URI_LIST, wsproto::uri_list(&refs).as_bytes());
                }
                Action::Dropped(_, m, data) if m == mime::URI_LIST => {
                    let paths = wsproto::parse_uri_list(&String::from_utf8_lossy(&data));
                    f.receive(&mut w, paths);
                }
                _ => {}
            }
        }
        gui::reap_children();
    }
}
