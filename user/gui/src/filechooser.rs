//! The file chooser: a modal dialog to pick a file to open, a name to
//! save as, or a folder. Places on the left (home folders, recent files,
//! the root), the folder's contents on the right, a name field and an
//! optional filter by type.

use crate::assoc;
use crate::uiwin::UiWindow;
use crate::{dialogs, flags, Display};
use abi::mode::*;
use alloc::string::String;
use alloc::vec::Vec;
use gfx::rgb;
use ui::{
    anon, column, node, row, Action, Button, ComboBox, Label, ListItem, ListView, Spacer,
    TextField, Ui,
};
use ulib::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Open,
    Save,
    Folder,
}

/// A filter: a name and the extensions it shows (with dots).
pub type Filter<'a> = (&'a str, &'a [&'a str]);

const UP: u32 = 1;
const PATH: u32 = 2;
const PLACES: u32 = 3;
const LIST: u32 = 4;
const NAME: u32 = 5;
const FILTER: u32 = 6;
const CANCEL: u32 = 7;
const OK: u32 = 8;
const ESC: u32 = 9;
const BACK: u32 = 10;

struct Entry {
    name: String,
    dir: bool,
    size: u64,
}

struct Chooser<'a> {
    mode: Mode,
    dir: String,
    entries: Vec<Entry>,
    /// Showing the recent files (full paths) instead of a folder.
    recent: bool,
    places: Vec<(String, String)>,
    filters: Vec<Filter<'a>>,
}

fn home() -> String {
    String::from(env::var("HOME").unwrap_or("/"))
}

/// Places: (label, path); "" is the recent-files list.
fn places() -> Vec<(String, String)> {
    let h = home();
    let mut p = vec![(String::from("Home"), h.clone())];
    for d in ["Desktop", "Documents", "Downloads", "Pictures"] {
        let path = fs::join(&h, d);
        if fs::is_dir(&path) {
            p.push((String::from(d), path));
        }
    }
    p.push((String::from("Recent"), String::new()));
    p.push((String::from("Computer"), String::from("/")));
    p.push((String::from("Temporary"), String::from("/tmp")));
    if fs::is_dir("/mnt/host") {
        p.push((String::from("Host folder"), String::from("/mnt/host")));
    }
    p
}

use ui::files::human_size as human;

impl Chooser<'_> {
    fn filter_exts(&self, w: &UiWindow) -> Option<Vec<String>> {
        let i = w.ui.get::<ComboBox>(FILTER).map_or(0, |c| c.selected);
        let (_, exts) = self.filters.get(i)?;
        if exts.is_empty() {
            return None;
        }
        Some(exts.iter().map(|e| String::from(*e)).collect())
    }

    fn load(&mut self, w: &mut UiWindow, dir: &str) {
        let dir = if dir.is_empty() { "/" } else { dir };
        let Ok(list) = fs::read_dir(dir) else {
            return;
        };
        self.recent = false;
        let exts = self.filter_exts(w);
        let mut entries: Vec<Entry> = list
            .into_iter()
            .filter(|e| !e.name.starts_with('.'))
            .filter_map(|e| {
                let full = fs::join(dir, &e.name);
                let st = fs::stat(&full).ok()?;
                let is_dir = st.mode & S_IFMT == S_IFDIR;
                if !is_dir && self.mode == Mode::Folder {
                    return None;
                }
                if let (false, Some(x)) = (is_dir, &exts) {
                    if !x.contains(&assoc::extension(&e.name)) {
                        return None;
                    }
                }
                Some(Entry {
                    name: e.name,
                    dir: is_dir,
                    size: st.size,
                })
            })
            .collect();
        entries.sort_by(|a, b| {
            b.dir
                .cmp(&a.dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        self.dir = String::from(dir);
        self.show(w, entries);
        if let Some(f) = w.ui.get_mut::<TextField>(PATH) {
            f.set_text(dir);
        }
    }

    fn load_recent(&mut self, w: &mut UiWindow) {
        let exts = self.filter_exts(w);
        let entries = assoc::recent()
            .into_iter()
            .filter(|p| {
                exts.as_ref()
                    .is_none_or(|x| x.contains(&assoc::extension(p)))
            })
            .map(|p| Entry {
                size: fs::stat(&p).map_or(0, |s| s.size),
                name: p,
                dir: false,
            })
            .collect();
        self.show(w, entries);
        self.recent = true;
        if let Some(f) = w.ui.get_mut::<TextField>(PATH) {
            f.set_text("Recent files");
        }
    }

    fn show(&mut self, w: &mut UiWindow, entries: Vec<Entry>) {
        let items = entries
            .iter()
            .map(|e| {
                let it = ListItem::new(&e.name);
                if e.dir {
                    it.color(rgb(0xf5, 0xbd, 0x2e)).bold().detail("folder")
                } else {
                    it.color(rgb(0xc4, 0xcb, 0xd4)).detail(&human(e.size))
                }
            })
            .collect();
        if let Some(l) = w.ui.get_mut::<ListView>(LIST) {
            l.set_items(items);
        }
        self.entries = entries;
    }

    fn full(&self, name: &str) -> String {
        if name.starts_with('/') || self.recent {
            String::from(name)
        } else {
            fs::join(&self.dir, name)
        }
    }

    fn name_text(&self, w: &UiWindow) -> String {
        w.ui.get::<TextField>(NAME)
            .map(|t| t.text())
            .unwrap_or_default()
    }
}

/// Picks a file to open. `filters` are offered in a list (an "All files"
/// entry is added).
pub fn open_file(
    d: &mut Display,
    owner: &mut UiWindow,
    title: &str,
    start: &str,
    filters: &[Filter],
) -> Option<String> {
    run(d, owner, Mode::Open, title, start, "", filters)
}

/// Asks for a file name to save as, starting in `start` (a folder or a
/// file whose folder and name are used).
pub fn save_file(
    d: &mut Display,
    owner: &mut UiWindow,
    title: &str,
    start: &str,
    name: &str,
) -> Option<String> {
    run(d, owner, Mode::Save, title, start, name, &[])
}

pub fn choose_folder(
    d: &mut Display,
    owner: &mut UiWindow,
    title: &str,
    start: &str,
) -> Option<String> {
    run(d, owner, Mode::Folder, title, start, "", &[])
}

fn run(
    d: &mut Display,
    owner: &mut UiWindow,
    mode: Mode,
    title: &str,
    start: &str,
    name: &str,
    filters: &[Filter],
) -> Option<String> {
    let mut all: Vec<Filter> = filters.to_vec();
    if !all.is_empty() {
        all.push(("All files", &[]));
    }
    let (start_dir, start_name) = if start.is_empty() {
        (home(), String::from(name))
    } else if fs::is_dir(start) {
        (String::from(start), String::from(name))
    } else {
        let n = if name.is_empty() {
            fs::basename(start)
        } else {
            name
        };
        (String::from(fs::dirname(start)), String::from(n))
    };
    let places = places();
    let place_items = places
        .iter()
        .map(|(l, _)| ListItem::new(l).color(rgb(0x53, 0x9b, 0xf5)))
        .collect();
    let ok_label = match mode {
        Mode::Open => "Open",
        Mode::Save => "Save",
        Mode::Folder => "Choose",
    };
    let mut bottom: Vec<ui::Node> = Vec::new();
    if !all.is_empty() {
        let names: Vec<&str> = all.iter().map(|f| f.0).collect();
        bottom.push(node(FILTER, ComboBox::new(&names, 0)).min_size(150, 0));
    }
    bottom.push(anon(Spacer).stretch(1));
    bottom.push(node(CANCEL, Button::new("Cancel")).min_size(80, 0));
    bottom.push(node(OK, Button::new(ok_label).primary()).min_size(80, 0));
    let name_label = if mode == Mode::Folder {
        "Folder:"
    } else {
        "Name:"
    };
    let root = column([
        anon(row([
            node(UP, Button::new("Up").flat()).tip("Parent folder"),
            node(PATH, TextField::new("")).stretch(1),
        ])),
        anon(row([
            node(PLACES, ListView::new(place_items)).min_size(120, 0),
            node(LIST, ListView::new(Vec::new())).stretch(1),
        ]))
        .stretch(1),
        anon(row([
            anon(Label::new(name_label)),
            node(NAME, TextField::new(&start_name)).stretch(1),
        ])),
        anon(ui::Flex::new(false, bottom).spacing(8)),
    ])
    .spacing(8)
    .padding(10);
    let mut ui = Ui::new(anon(root));
    ui.add_shortcut(abi::input::key::ESC, 0, ESC);
    ui.add_shortcut(abi::input::key::BACKSPACE, ui::mods::ALT, BACK);
    ui.set_focus(Some(if mode == Mode::Save { NAME } else { LIST }));
    let mut w = UiWindow::with_parent(
        d,
        title,
        540,
        380,
        flags::DECORATED | flags::MODAL | flags::RESIZABLE,
        owner.id(),
        ui,
    )
    .ok()?;
    w.win.set_size_limits(400, 280, 0, 0);
    let mut c = Chooser {
        mode,
        dir: String::new(),
        entries: Vec::new(),
        recent: false,
        places,
        filters: all,
    };
    c.load(&mut w, &start_dir);
    if c.dir.is_empty() {
        c.load(&mut w, &home());
    }
    loop {
        w.render();
        owner.render();
        let t = match (w.timeout(), owner.timeout()) {
            (a, b) if a < 0 => b,
            (a, b) if b < 0 => a,
            (a, b) => a.min(b),
        };
        d.wait(&[], t);
        if d.closed() {
            return None;
        }
        while let Some(m) = d.next_event() {
            if !w.handle(&m) {
                owner.handle(&m);
            }
        }
        w.tick();
        if w.close_requested {
            return None;
        }
        for a in w.take_actions() {
            match a {
                Action::Clicked(CANCEL) | Action::Command(ESC) => return None,
                Action::Clicked(UP) | Action::Command(BACK) => {
                    let p = String::from(fs::dirname(&c.dir));
                    c.load(&mut w, &p);
                }
                Action::Submitted(PATH) => {
                    let p = w.ui.get::<TextField>(PATH).map(|t| t.text());
                    if let Some(p) = p {
                        c.load(&mut w, &p);
                    }
                }
                Action::Selected(PLACES, i) => {
                    let path = c.places.get(i).map(|p| p.1.clone());
                    match path.as_deref() {
                        Some("") => c.load_recent(&mut w),
                        Some(p) => c.load(&mut w, p),
                        None => {}
                    }
                }
                Action::Changed(FILTER) => {
                    if c.recent {
                        c.load_recent(&mut w);
                    } else {
                        let dir = c.dir.clone();
                        c.load(&mut w, &dir);
                    }
                }
                Action::Selected(LIST, i) => {
                    let pick = c.entries.get(i).map(|e| (e.dir, e.name.clone()));
                    if let Some((dir, n)) = pick {
                        if !dir || mode == Mode::Folder {
                            let shown = if c.recent {
                                n
                            } else {
                                String::from(fs::basename(&n))
                            };
                            if let Some(f) = w.ui.get_mut::<TextField>(NAME) {
                                f.set_text(&shown);
                            }
                        }
                    }
                }
                Action::Activated(LIST, i) => {
                    let pick = c.entries.get(i).map(|e| (e.dir, c.full(&e.name)));
                    match pick {
                        Some((true, p)) => c.load(&mut w, &p),
                        Some((false, p)) if mode == Mode::Open => {
                            assoc::add_recent(&p);
                            return Some(p);
                        }
                        Some((false, p))
                            if mode == Mode::Save && confirm_replace(d, &mut w, &p) =>
                        {
                            return Some(p);
                        }
                        _ => {}
                    }
                }
                Action::Clicked(OK) | Action::Submitted(NAME) => {
                    let name = c.name_text(&w);
                    if name.is_empty() {
                        if mode == Mode::Folder && !c.recent {
                            return Some(c.dir.clone());
                        }
                        continue;
                    }
                    let p = c.full(&name);
                    if fs::is_dir(&p) && mode != Mode::Folder {
                        c.load(&mut w, &p);
                        if let Some(f) = w.ui.get_mut::<TextField>(NAME) {
                            f.set_text("");
                        }
                        continue;
                    }
                    match mode {
                        Mode::Folder if fs::is_dir(&p) => return Some(p),
                        Mode::Folder => {}
                        Mode::Open if fs::exists(&p) => {
                            assoc::add_recent(&p);
                            return Some(p);
                        }
                        Mode::Open => {
                            dialogs::message(
                                d,
                                &mut w,
                                "Not found",
                                &format!("{p} does not exist."),
                                &["OK"],
                            );
                        }
                        Mode::Save => {
                            if confirm_replace(d, &mut w, &p) {
                                return Some(p);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

fn confirm_replace(d: &mut Display, w: &mut UiWindow, p: &str) -> bool {
    !fs::exists(p)
        || dialogs::message(
            d,
            w,
            "Replace file?",
            &format!("{} already exists. Replace it?", fs::basename(p)),
            &["Cancel", "Replace"],
        ) == Some(1)
}
