//! textpad: a graphical text editor.
//!
//!   textpad [file]
//!
//! Ctrl+N new, Ctrl+O open, Ctrl+S save, Ctrl+Q quit; the usual editing
//! keys, mouse selection, undo/redo and the desktop clipboard come from
//! the toolkit's text area. Dropping a file on the window opens it.
#![no_std]
#![no_main]

extern crate alloc;

use abi::input::key;
use gui::uiwin::UiWindow;
use gui::{dialogs, flags, mime, selection, Display};
use ui::{anon, column, node, Action, MenuBar, MenuItem, StatusBar, TextArea, Ui};
use ulib::prelude::*;

const TEXT: u32 = 1;
const STATUS: u32 = 2;

const NEW: u32 = 100;
const OPEN: u32 = 101;
const SAVE: u32 = 102;
const SAVE_AS: u32 = 103;
const QUIT: u32 = 104;
const UNDO: u32 = 110;
const REDO: u32 = 111;
const CUT: u32 = 112;
const COPY: u32 = 113;
const PASTE: u32 = 114;
const SELECT_ALL: u32 = 115;
const LINE_NUMBERS: u32 = 120;

struct Editor {
    path: Option<String>,
    /// Text as last saved or loaded.
    saved: String,
    /// Title and status shown (to send only changes).
    shown: (String, String),
}

impl Editor {
    fn area<'a>(&self, w: &'a mut UiWindow) -> &'a mut TextArea {
        w.ui.get_mut::<TextArea>(TEXT).expect("text area")
    }

    fn text(&self, w: &UiWindow) -> String {
        w.ui.get::<TextArea>(TEXT)
            .map(|t| t.text())
            .unwrap_or_default()
    }

    fn modified(&self, w: &UiWindow) -> bool {
        self.text(w) != self.saved
    }

    fn update(&mut self, w: &mut UiWindow) {
        let name = self.path.as_deref().map_or("Untitled", fs::basename);
        let m = if self.modified(w) { "*" } else { "" };
        let title = format!("{m}{name} — Text Editor");
        if title != self.shown.0 {
            w.win.set_title(&title);
            self.shown.0 = title;
        }
        let (line, col, lines) = match w.ui.get::<TextArea>(TEXT) {
            Some(t) => (
                t.buf.cur.line + 1,
                t.buf.char_col(t.buf.cur) + 1,
                t.buf.line_count(),
            ),
            None => (1, 1, 1),
        };
        let pos = format!("Ln {line}, Col {col}   {lines} lines");
        if pos != self.shown.1 {
            if let Some(s) = w.ui.get_mut::<StatusBar>(STATUS) {
                s.right = pos.clone();
            }
            self.shown.1 = pos;
        }
    }

    fn status(&self, w: &mut UiWindow, msg: &str) {
        if let Some(s) = w.ui.get_mut::<StatusBar>(STATUS) {
            s.left = String::from(msg);
        }
    }

    fn load(&mut self, w: &mut UiWindow, path: &str) {
        match fs::read(path) {
            Ok(b) => {
                let text = String::from_utf8_lossy(&b).into_owned();
                self.area(w).set_text(&text);
                self.saved = self.text(w);
                self.path = Some(String::from(path));
                self.status(w, &format!("Opened {path}"));
                gui::assoc::add_recent(path);
            }
            Err(e) if e.0 == abi::errno::ENOENT => {
                // A new file: saved on the first Ctrl+S.
                self.area(w).set_text("");
                self.saved = String::new();
                self.path = Some(String::from(path));
                self.status(w, &format!("New file {path}"));
            }
            Err(e) => self.status(w, &format!("{path}: {e}")),
        }
        self.update(w);
    }

    /// Saves; asks for a name first if there is none (or `ask`).
    fn save(&mut self, d: &mut Display, w: &mut UiWindow, ask: bool) -> bool {
        let path = match (&self.path, ask) {
            (Some(p), false) => p.clone(),
            _ => {
                let cur = self
                    .path
                    .clone()
                    .unwrap_or_else(|| fs::join(env::var("HOME").unwrap_or("/"), "untitled.txt"));
                let name = String::from(fs::basename(&cur));
                match gui::filechooser::save_file(d, w, "Save As", &cur, &name) {
                    Some(p) => p,
                    None => return false,
                }
            }
        };
        let text = self.text(w);
        match fs::write(&path, text.as_bytes()) {
            Ok(()) => {
                self.saved = text;
                self.status(w, &format!("Saved {path}"));
                gui::assoc::add_recent(&path);
                self.path = Some(path);
                self.update(w);
                true
            }
            Err(e) => {
                dialogs::message(d, w, "Cannot save", &format!("{path}: {e}"), &["OK"]);
                false
            }
        }
    }

    /// Before the text is replaced: offers to save changes. False = cancel.
    fn may_discard(&mut self, d: &mut Display, w: &mut UiWindow) -> bool {
        if !self.modified(w) {
            return true;
        }
        let name = self.path.as_deref().map_or("Untitled", fs::basename);
        match dialogs::message(
            d,
            w,
            "Unsaved changes",
            &format!("Save the changes to {name}?"),
            &["Don't save", "Cancel", "Save"],
        ) {
            Some(0) => true,
            Some(2) => self.save(d, w, false),
            _ => false,
        }
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let Ok(mut d) = Display::connect() else {
        eprintln!("textpad: no window server");
        return 1;
    };
    let menu = MenuBar::new(vec![
        (
            "File",
            vec![
                MenuItem::new("New", NEW).key("Ctrl+N"),
                MenuItem::new("Open…", OPEN).key("Ctrl+O"),
                MenuItem::new("Save", SAVE).key("Ctrl+S"),
                MenuItem::new("Save As…", SAVE_AS),
                MenuItem::separator(),
                MenuItem::new("Quit", QUIT).key("Ctrl+Q"),
            ],
        ),
        (
            "Edit",
            vec![
                MenuItem::new("Undo", UNDO).key("Ctrl+Z"),
                MenuItem::new("Redo", REDO).key("Ctrl+Y"),
                MenuItem::separator(),
                MenuItem::new("Cut", CUT).key("Ctrl+X"),
                MenuItem::new("Copy", COPY).key("Ctrl+C"),
                MenuItem::new("Paste", PASTE).key("Ctrl+V"),
                MenuItem::separator(),
                MenuItem::new("Select All", SELECT_ALL).key("Ctrl+A"),
            ],
        ),
        ("View", vec![MenuItem::new("Line Numbers", LINE_NUMBERS)]),
    ]);
    let mut area = TextArea::new("");
    area.line_numbers = true;
    area.drop_paths = false;
    let root = column([
        anon(menu),
        node(TEXT, area).stretch(1),
        node(STATUS, StatusBar::new("")),
    ]);
    let mut ui = Ui::new(anon(root));
    ui.set_focus(Some(TEXT));
    let ctrl = ui::mods::CTRL;
    for (code, cmd) in [(49, NEW), (24, OPEN), (31, SAVE), (key::Q, QUIT)] {
        ui.add_shortcut(code, ctrl, cmd); // N, O, S, Q
    }
    let Ok(mut w) = UiWindow::new(
        &mut d,
        "Text Editor",
        560,
        420,
        flags::DECORATED | flags::RESIZABLE,
        ui,
    ) else {
        return 1;
    };
    gui::apps::set_window_icon(&w.win, gui::apps::Icon::Editor);
    w.win.set_size_limits(240, 160, 0, 0);
    w.win.set_cursor(wsproto::cursor::IBEAM);
    let mut e = Editor {
        path: None,
        saved: String::new(),
        shown: Default::default(),
    };
    if let Some(p) = env::args().get(1).cloned() {
        e.load(&mut w, &p);
    } else {
        e.update(&mut w);
    }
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
            w.close_requested = false;
            if e.may_discard(&mut d, &mut w) {
                return 0;
            }
        }
        for a in w.take_actions() {
            match a {
                Action::Changed(TEXT) => e.update(&mut w),
                Action::Command(NEW) => {
                    if e.may_discard(&mut d, &mut w) {
                        e.area(&mut w).set_text("");
                        e.saved = String::new();
                        e.path = None;
                        e.status(&mut w, "");
                        e.update(&mut w);
                    }
                }
                Action::Command(OPEN) => {
                    if e.may_discard(&mut d, &mut w) {
                        let cur = e
                            .path
                            .clone()
                            .unwrap_or_else(|| String::from(env::var("HOME").unwrap_or("/")));
                        if let Some(p) = gui::filechooser::open_file(
                            &mut d,
                            &mut w,
                            "Open",
                            &cur,
                            &[("Text files", &["txt", "md", "rs", "sh", "conf", "c", "h"])],
                        ) {
                            e.load(&mut w, &p);
                        }
                    }
                }
                Action::Command(SAVE) => {
                    e.save(&mut d, &mut w, false);
                }
                Action::Command(SAVE_AS) => {
                    e.save(&mut d, &mut w, true);
                }
                Action::Command(QUIT) => {
                    if e.may_discard(&mut d, &mut w) {
                        return 0;
                    }
                }
                Action::Command(UNDO) => {
                    e.area(&mut w).buf.undo();
                    e.update(&mut w);
                }
                Action::Command(REDO) => {
                    e.area(&mut w).buf.redo();
                    e.update(&mut w);
                }
                Action::Command(c @ (CUT | COPY)) => {
                    let t = e.area(&mut w).buf.selected_text();
                    if !t.is_empty() {
                        let _ = w
                            .win
                            .set_selection(selection::CLIPBOARD, mime::TEXT, t.as_bytes());
                        if c == CUT {
                            e.area(&mut w).buf.delete_selection();
                            e.update(&mut w);
                        }
                    }
                }
                Action::Command(PASTE) => w.paste(selection::CLIPBOARD, TEXT),
                Action::Command(SELECT_ALL) => e.area(&mut w).buf.select_all(),
                Action::Command(LINE_NUMBERS) => {
                    let a = e.area(&mut w);
                    a.line_numbers = !a.line_numbers;
                }
                Action::Dropped(_, m, data) if m == mime::URI_LIST => {
                    let paths = wsproto::parse_uri_list(&String::from_utf8_lossy(&data));
                    if let Some(p) = paths.first() {
                        if e.may_discard(&mut d, &mut w) {
                            e.load(&mut w, p);
                        }
                    }
                }
                _ => {}
            }
        }
        // The cursor moves without changing the text: keep Ln/Col current.
        if w.ui.dirty() {
            e.update(&mut w);
        }
    }
}
