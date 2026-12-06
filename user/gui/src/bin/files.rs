//! files: the file manager.
//!
//!   files [directory]
//!
//! Icons or list view, places (home folders, Trash, the root), back and
//! forward, search by name, copy/cut/paste with the desktop clipboard
//! (`text/uri-list`), rename (F2), new folders, the Trash (Delete; Shift+
//! Delete deletes for good), a properties dialog with permissions, "Open
//! with" from the context menu, image thumbnails, and drag and drop to
//! and from other windows.
#![no_std]
#![no_main]

extern crate alloc;

use abi::input::key;
use abi::mode::*;
use gfx::{rgb, Color, Rect, Surface};
use gui::apps::App;
use gui::fileops::{self, Conflict};
use gui::uiwin::UiWindow;
use gui::{assoc, dialogs, flags, mime, selection, Display};
use ui::{
    anon, column, node, row, toolbar, Action, Button, CheckBox, IconView, Label, ListItem,
    ListView, MenuItem, Spacer, StatusBar, TextField, Ui,
};
use ulib::prelude::*;

// Widgets.
const BACK_BTN: u32 = 1;
const FWD_BTN: u32 = 2;
const UP_BTN: u32 = 3;
const PATH: u32 = 4;
const SEARCH: u32 = 5;
const VIEW_BTN: u32 = 6;
const PLACES: u32 = 7;
const ICONS: u32 = 8;
const LIST: u32 = 9;
const STATUS: u32 = 10;

// Commands (menus and shortcuts).
const C_OPEN: u32 = 100;
const C_CUT: u32 = 101;
const C_COPY: u32 = 102;
const C_PASTE: u32 = 103;
const C_RENAME: u32 = 104;
const C_TRASH: u32 = 105;
const C_DELETE: u32 = 106;
const C_PROPS: u32 = 107;
const C_NEW_FOLDER: u32 = 108;
const C_NEW_FILE: u32 = 109;
const C_SELECT_ALL: u32 = 110;
const C_HIDDEN: u32 = 111;
const C_RESTORE: u32 = 112;
const C_EMPTY: u32 = 113;
const C_REFRESH: u32 = 114;
const C_UP: u32 = 115;
const C_BACK: u32 = 116;
const C_FWD: u32 = 117;
const C_TERMINAL: u32 = 118;
const C_FOCUS_PATH: u32 = 119;
const C_FOCUS_SEARCH: u32 = 120;
const C_ICONS: u32 = 121;
const C_LIST: u32 = 122;
const C_ESC: u32 = 123;
const C_OPEN_WITH: u32 = 200;

/// Location shown instead of a folder.
const TRASH: &str = "trash:";

#[derive(Clone)]
struct Entry {
    /// Shown name (relative path in search results).
    name: String,
    path: String,
    mode: u32,
    size: u64,
    mtime: i64,
    /// In the Trash: its name there.
    trashed: Option<String>,
}

impl Entry {
    fn is_dir(&self) -> bool {
        self.mode & S_IFMT == S_IFDIR || (self.mode & S_IFMT == S_IFLNK && fs::is_dir(&self.path))
    }
}

use ui::files::human_size as human;

fn date(t: i64) -> String {
    let (y, mo, d, h, mi, _, _) = ulib::time::civil(t);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}")
}

use ui::files::is_image;

fn kind_color(e: &Entry) -> Color {
    match e.mode & S_IFMT {
        _ if e.is_dir() => rgb(0xf5, 0xbd, 0x2e),
        S_IFLNK => rgb(0x39, 0xc5, 0xcf),
        S_IFCHR | S_IFBLK => rgb(0xb0, 0x83, 0xf0),
        _ if e.mode & 0o111 != 0 => rgb(0x57, 0xab, 0x5a),
        _ if is_image(&e.name) => rgb(0x53, 0x9b, 0xf5),
        _ => rgb(0xc4, 0xcb, 0xd4),
    }
}

fn kind_name(e: &Entry) -> &'static str {
    match e.mode & S_IFMT {
        _ if e.is_dir() => "Folder",
        S_IFLNK => "Link",
        S_IFCHR => "Character device",
        S_IFBLK => "Block device",
        S_IFIFO => "Pipe",
        S_IFSOCK => "Socket",
        _ if e.mode & 0o111 != 0 => "Program",
        _ if is_image(&e.name) => "Image",
        _ => "File",
    }
}

const OPAQUE: u32 = 0xff00_0000;

/// A 48-pixel icon for a file kind.
fn kind_icon(e: &Entry) -> Surface {
    let mut s = Surface::new(48, 48, 0);
    let mut c = s.canvas();
    let col = kind_color(e) | OPAQUE;
    if e.is_dir() {
        c.fill_round_rect(Rect::new(4, 8, 18, 8), 3, gfx::mix(col, 0, 40) | OPAQUE);
        c.fill_round_rect(Rect::new(4, 12, 40, 30), 4, col);
        c.fill_rect(
            Rect::new(4, 16, 40, 2),
            gfx::mix(col, 0xffffff, 120) | OPAQUE,
        );
    } else {
        // A page with a folded corner and a coloured band.
        let page = Rect::new(10, 4, 28, 40);
        c.fill_rect(page, 0x8c95a1 | OPAQUE);
        c.fill_rect(page.inset(1), 0xffffff | OPAQUE);
        for k in 0..9 {
            c.fill_rect(Rect::new(38 - 9 + k, 4, 9 - k, 1), 0);
        }
        for k in 0..9 {
            c.put(29 + k, 4 + k, 0x8c95a1 | OPAQUE);
        }
        c.fill_rect(Rect::new(11, 30, 26, 8), col);
        for y in [12, 17, 22] {
            c.fill_rect(Rect::new(15, y, 18, 2), 0xc9ced6 | OPAQUE);
        }
    }
    s
}

/// A thumbnail for an image, cached in `~/.cache/thumbs`.
fn thumbnail(e: &Entry) -> Option<Surface> {
    if e.size > 4 << 20 {
        return None;
    }
    let home = String::from(env::var("HOME").unwrap_or("/"));
    let dir = fs::join(&fs::join(&home, ".cache"), "thumbs");
    let mut h: u32 = 2166136261;
    for b in e.path.bytes() {
        h = (h ^ b as u32).wrapping_mul(16777619);
    }
    let cached = fs::join(&dir, &format!("{h:08x}-{}-{}.ppm", e.mtime, e.size));
    if let Ok(data) = fs::read(&cached) {
        if let Ok(s) = gfx::image::decode(&data) {
            return Some(opaque(s));
        }
    }
    let img = gfx::image::decode(&fs::read(&e.path).ok()?).ok()?;
    let (tw, th) = ui::wm::fit(img.width, img.height, 46, 46);
    let px = ui::wm::thumbnail(&img.pixels, img.width, img.height, img.width, tw, th);
    let mut t = Surface::new(tw, th, 0);
    t.pixels.copy_from_slice(&px);
    let _ = fileops::mkdir_all(&dir);
    let _ = fs::write(&cached, &gfx::image::encode_ppm(&t));
    Some(opaque(t))
}

fn opaque(mut s: Surface) -> Surface {
    for p in &mut s.pixels {
        *p |= OPAQUE;
    }
    s
}

/// User names from /etc/passwd.
fn user_name(uid: u32) -> String {
    let text = fs::read("/etc/passwd").unwrap_or_default();
    String::from_utf8_lossy(&text)
        .lines()
        .find_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            (f.len() > 2 && f[2].parse() == Ok(uid)).then(|| String::from(f[0]))
        })
        .unwrap_or_else(|| format!("{uid}"))
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

struct Files {
    dir: String,
    entries: Vec<Entry>,
    history: Vec<String>,
    hpos: usize,
    show_hidden: bool,
    icons: bool,
    places: Vec<(String, String)>,
    /// Applications offered by the open context menu.
    open_with: Vec<App>,
}

fn places() -> Vec<(String, String)> {
    let h = String::from(env::var("HOME").unwrap_or("/"));
    let mut p = vec![(String::from("Home"), h.clone())];
    for d in ["Desktop", "Documents", "Downloads", "Pictures"] {
        let path = fs::join(&h, d);
        if fs::is_dir(&path) {
            p.push((String::from(d), path));
        }
    }
    p.push((String::from("Trash"), String::from(TRASH)));
    p.push((String::from("Computer"), String::from("/")));
    p.push((String::from("Temporary"), String::from("/tmp")));
    if fs::is_dir("/mnt/host") {
        p.push((String::from("Host folder"), String::from("/mnt/host")));
    }
    p
}

impl Files {
    fn in_trash(&self) -> bool {
        self.dir == TRASH
    }

    fn read_dir(&self, dir: &str) -> Result<Vec<Entry>, String> {
        let list = fs::read_dir(dir).map_err(|e| format!("{dir}: {e}"))?;
        Ok(list
            .into_iter()
            .filter(|e| e.name != "." && e.name != "..")
            .filter(|e| self.show_hidden || !e.name.starts_with('.'))
            .map(|e| {
                let path = fs::join(dir, &e.name);
                let st = fs::lstat(&path).ok();
                Entry {
                    name: e.name,
                    path,
                    mode: st.map_or(0, |s| s.mode),
                    size: st.map_or(0, |s| s.size),
                    mtime: st.map_or(0, |s| s.mtime),
                    trashed: None,
                }
            })
            .collect())
    }

    /// Shows a folder (or the Trash), recording it in the history.
    fn go(&mut self, w: &mut UiWindow, dir: &str) {
        let dir = if dir.is_empty() { "/" } else { dir };
        if self.load(w, dir) {
            self.history.truncate(self.hpos + 1);
            if self.history.last().map(String::as_str) != Some(dir) {
                self.history.push(String::from(dir));
            }
            self.hpos = self.history.len() - 1;
            self.update_nav(w);
        }
    }

    fn load(&mut self, w: &mut UiWindow, dir: &str) -> bool {
        let entries = if dir == TRASH {
            let files = fileops::trash_files();
            fileops::trash_list()
                .into_iter()
                .map(|t| {
                    let path = fs::join(&files, &t.name);
                    let st = fs::lstat(&path).ok();
                    Entry {
                        name: String::from(fs::basename(&t.original).max(t.name.as_str())),
                        path,
                        mode: st.map_or(0, |s| s.mode),
                        size: st.map_or(0, |s| s.size),
                        mtime: st.map_or(0, |s| s.mtime),
                        trashed: Some(t.name),
                    }
                })
                .collect()
        } else {
            match self.read_dir(dir) {
                Ok(e) => e,
                Err(e) => {
                    self.status(w, &e);
                    return false;
                }
            }
        };
        self.dir = String::from(dir);
        self.show(w, entries);
        let shown = if dir == TRASH { "Trash" } else { dir };
        if let Some(f) = w.ui.get_mut::<TextField>(PATH) {
            f.set_text(shown);
        }
        let title = if dir == TRASH {
            String::from("Trash")
        } else {
            String::from(fs::basename(dir).max("/"))
        };
        w.win.set_title(&format!("{title} — Files"));
        true
    }

    fn reload(&mut self, w: &mut UiWindow) {
        let d = self.dir.clone();
        self.load(w, &d);
    }

    fn show(&mut self, w: &mut UiWindow, mut entries: Vec<Entry>) {
        entries.sort_by(|a, b| {
            b.is_dir()
                .cmp(&a.is_dir())
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        let list: Vec<ListItem> = entries
            .iter()
            .map(|e| {
                let detail = if e.is_dir() {
                    String::from("folder")
                } else {
                    human(e.size)
                };
                let it = ListItem::new(&e.name).color(kind_color(e)).detail(&detail);
                if e.is_dir() {
                    it.bold()
                } else {
                    it
                }
            })
            .collect();
        if let Some(l) = w.ui.get_mut::<ListView>(LIST) {
            l.set_items(list);
        }
        self.entries = entries;
        if self.icons {
            self.fill_icons(w);
        }
        self.update_status(w);
    }

    fn fill_icons(&mut self, w: &mut UiWindow) {
        let items: Vec<ListItem> = self
            .entries
            .iter()
            .map(|e| {
                let mut it = ListItem::new(&e.name);
                let img = if is_image(&e.name) && e.mode & S_IFMT == S_IFREG {
                    thumbnail(e)
                } else {
                    None
                };
                it.icon = Some(img.unwrap_or_else(|| kind_icon(e)));
                it
            })
            .collect();
        if let Some(v) = w.ui.get_mut::<IconView>(ICONS) {
            v.set_items(items);
        }
    }

    fn set_view(&mut self, w: &mut UiWindow, icons: bool) {
        let sel = self.selection(w);
        self.icons = icons;
        w.ui.set_visible(ICONS, icons);
        w.ui.set_visible(LIST, !icons);
        if icons {
            self.fill_icons(w);
        }
        // Keep the selection across views.
        let first = sel.first().copied();
        if icons {
            if let Some(v) = w.ui.get_mut::<IconView>(ICONS) {
                v.select(first);
            }
        } else if let Some(l) = w.ui.get_mut::<ListView>(LIST) {
            l.select(first);
        }
        if let Some(b) = w.ui.get_mut::<Button>(VIEW_BTN) {
            b.label = String::from(if icons { "List" } else { "Icons" });
        }
        w.ui.set_focus(Some(if icons { ICONS } else { LIST }));
    }

    fn selection(&self, w: &UiWindow) -> Vec<usize> {
        if self.icons {
            w.ui.get::<IconView>(ICONS)
                .map(|v| v.selection())
                .unwrap_or_default()
        } else {
            w.ui.get::<ListView>(LIST)
                .map(|v| v.selection())
                .unwrap_or_default()
        }
    }

    fn selected(&self, w: &UiWindow) -> Vec<Entry> {
        self.selection(w)
            .into_iter()
            .filter_map(|i| self.entries.get(i).cloned())
            .collect()
    }

    fn select_name(&mut self, w: &mut UiWindow, name: &str) {
        let i = self.entries.iter().position(|e| e.name == name);
        if let Some(v) = w.ui.get_mut::<IconView>(ICONS) {
            v.select(i);
        }
        if let Some(l) = w.ui.get_mut::<ListView>(LIST) {
            l.select(i);
        }
        self.update_status(w);
    }

    fn status(&self, w: &mut UiWindow, s: &str) {
        if let Some(b) = w.ui.get_mut::<StatusBar>(STATUS) {
            b.left = String::from(s);
        }
    }

    fn update_status(&self, w: &mut UiWindow) {
        let sel = self.selected(w);
        let left = match sel.len() {
            0 if self.entries.len() == 1 => String::from("1 item"),
            0 => format!("{} items", self.entries.len()),
            1 => format!(
                "“{}” — {}, {}",
                sel[0].name,
                kind_name(&sel[0]),
                if sel[0].is_dir() {
                    String::from("folder")
                } else {
                    human(sel[0].size)
                }
            ),
            n => format!(
                "{n} of {} items selected ({})",
                self.entries.len(),
                human(sel.iter().filter(|e| !e.is_dir()).map(|e| e.size).sum())
            ),
        };
        let right = sel
            .first()
            .map(|e| format!("{:o}  {}", e.mode & 0o7777, date(e.mtime)))
            .unwrap_or_default();
        if let Some(b) = w.ui.get_mut::<StatusBar>(STATUS) {
            b.left = left;
            b.right = right;
        }
    }

    fn update_nav(&self, w: &mut UiWindow) {
        w.ui.set_enabled(BACK_BTN, self.hpos > 0);
        w.ui.set_enabled(FWD_BTN, self.hpos + 1 < self.history.len());
        w.ui.set_enabled(UP_BTN, self.dir != "/" && self.dir != TRASH);
    }

    fn history_step(&mut self, w: &mut UiWindow, d: i32) {
        let n = self.hpos as i32 + d;
        if n < 0 || n as usize >= self.history.len() {
            return;
        }
        let dir = self.history[n as usize].clone();
        if self.load(w, &dir) {
            self.hpos = n as usize;
            self.update_nav(w);
        }
    }

    fn open(&mut self, w: &mut UiWindow, i: usize) {
        let Some(e) = self.entries.get(i).cloned() else {
            return;
        };
        if e.trashed.is_some() {
            self.status(w, "Restore the item to open it.");
            return;
        }
        if e.is_dir() {
            self.go(w, &e.path);
        } else if let Err(err) = assoc::open(&e.path) {
            self.status(w, &err);
        }
    }

    // ---- clipboard ----

    fn copy(&self, w: &mut UiWindow, cut: bool) {
        let paths: Vec<String> = self
            .selected(w)
            .into_iter()
            .filter(|e| e.trashed.is_none())
            .map(|e| e.path)
            .collect();
        if paths.is_empty() {
            return;
        }
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        let mut list = String::new();
        if cut {
            // A comment marks a cut; other programs see a plain list.
            list.push_str("# cut\r\n");
        }
        list.push_str(&wsproto::uri_list(&refs));
        let _ = w
            .win
            .set_selection(selection::CLIPBOARD, mime::URI_LIST, list.as_bytes());
        self.status(
            w,
            &format!(
                "{} {} item(s)",
                if cut { "Cut" } else { "Copied" },
                paths.len()
            ),
        );
    }

    fn paste(&mut self, d: &mut Display, w: &mut UiWindow) {
        if self.in_trash() {
            return;
        }
        let Ok((m, data)) = d.read_selection(selection::CLIPBOARD) else {
            return;
        };
        if m != mime::URI_LIST {
            self.status(w, "The clipboard holds no files.");
            return;
        }
        let text = String::from_utf8_lossy(&data).into_owned();
        let cut = text.starts_with("# cut");
        let paths = wsproto::parse_uri_list(&text);
        self.transfer(d, w, paths, cut);
        if cut {
            // The files moved: the old list is stale.
            let _ = w.win.set_selection(selection::CLIPBOARD, mime::TEXT, b"");
        }
    }

    /// Copies (or moves) files into the current folder, asking about
    /// names that are taken.
    fn transfer(&mut self, d: &mut Display, w: &mut UiWindow, paths: Vec<String>, mv: bool) {
        let n = paths.len();
        let (mut done, mut errors) = (0, Vec::new());
        let mut last = String::new();
        for (k, p) in paths.iter().enumerate() {
            let name = String::from(fs::basename(p));
            let mut dest = fs::join(&self.dir, &name);
            if dest == *p {
                if mv {
                    continue;
                }
                // A copy in the same folder gets a new name.
                dest = fs::join(&self.dir, &fileops::unique_name(&self.dir, &name));
            } else if fs::exists(&dest) {
                match ask_conflict(d, w, &name) {
                    Conflict::Cancel => break,
                    Conflict::Skip => continue,
                    Conflict::KeepBoth => {
                        dest = fs::join(&self.dir, &fileops::unique_name(&self.dir, &name));
                    }
                    Conflict::Replace => {
                        if let Err(e) = fileops::remove_tree(&dest) {
                            errors.push(e);
                            continue;
                        }
                    }
                }
            }
            self.status(
                w,
                &format!(
                    "{} {} of {n}: {name}",
                    if mv { "Moving" } else { "Copying" },
                    k + 1
                ),
            );
            w.render();
            let r = if mv {
                fileops::move_tree(p, &dest)
            } else {
                fileops::copy_tree(p, &dest).map(|_| ())
            };
            match r {
                Ok(()) => {
                    done += 1;
                    last = String::from(fs::basename(&dest));
                }
                Err(e) => errors.push(e),
            }
        }
        self.reload(w);
        if !last.is_empty() {
            self.select_name(w, &last);
        }
        let verb = if mv { "Moved" } else { "Copied" };
        match errors.first() {
            Some(e) => {
                self.status(w, &format!("{verb} {done} of {n}"));
                dialogs::message(
                    d,
                    w,
                    "Some files were not copied",
                    &format!("{e}{}", if errors.len() > 1 { " (and more)" } else { "" }),
                    &["OK"],
                );
            }
            None => self.status(w, &format!("{verb} {done} item(s)")),
        }
    }

    // ---- file operations ----

    fn rename(&mut self, d: &mut Display, w: &mut UiWindow) {
        let sel = self.selected(w);
        let Some(e) = sel.first().filter(|e| e.trashed.is_none()) else {
            return;
        };
        let Some(new) = dialogs::input(d, w, "Rename", "New name:", &e.name) else {
            return;
        };
        if new.is_empty() || new == e.name || new.contains('/') {
            return;
        }
        let dest = fs::join(fs::dirname(&e.path), &new);
        if fs::exists(&dest) {
            dialogs::message(d, w, "Rename", &format!("“{new}” already exists."), &["OK"]);
            return;
        }
        match fs::rename(&e.path, &dest) {
            Ok(()) => {
                self.reload(w);
                self.select_name(w, &new);
            }
            Err(err) => self.status(w, &format!("{}: {err}", e.name)),
        }
    }

    fn new_item(&mut self, d: &mut Display, w: &mut UiWindow, folder: bool) {
        if self.in_trash() {
            return;
        }
        let base = if folder { "New Folder" } else { "New File.txt" };
        let suggest = if fs::exists(&fs::join(&self.dir, base)) {
            fileops::unique_name(&self.dir, base)
        } else {
            String::from(base)
        };
        let (title, prompt) = if folder {
            ("New Folder", "Name of the new folder:")
        } else {
            ("New File", "Name of the new file:")
        };
        let Some(name) = dialogs::input(d, w, title, prompt, &suggest) else {
            return;
        };
        if name.is_empty() || name.contains('/') {
            return;
        }
        let p = fs::join(&self.dir, &name);
        if fs::exists(&p) {
            dialogs::message(d, w, title, &format!("“{name}” already exists."), &["OK"]);
            return;
        }
        let r = if folder {
            fs::mkdir(&p, 0o755)
        } else {
            fs::write(&p, b"")
        };
        match r {
            Ok(()) => {
                self.reload(w);
                self.select_name(w, &name);
            }
            Err(e) => self.status(w, &format!("{name}: {e}")),
        }
    }

    fn trash(&mut self, d: &mut Display, w: &mut UiWindow, forever: bool) {
        let sel = self.selected(w);
        if sel.is_empty() {
            return;
        }
        let forever = forever || self.in_trash();
        if forever {
            let what = if sel.len() == 1 {
                format!("“{}”", sel[0].name)
            } else {
                format!("these {} items", sel.len())
            };
            let q = format!("Delete {what} for good? This cannot be undone.");
            if dialogs::message(d, w, "Delete", &q, &["Cancel", "Delete"]) != Some(1) {
                return;
            }
        }
        let mut errors = Vec::new();
        for e in &sel {
            let r = if forever {
                let r = fileops::remove_tree(&e.path);
                if let (Ok(()), Some(t)) = (&r, &e.trashed) {
                    let info = fs::join(
                        &fs::join(&fileops::trash_dir(), "info"),
                        &format!("{t}.trashinfo"),
                    );
                    let _ = fs::remove_file(&info);
                }
                r
            } else {
                fileops::trash(&e.path).map(|_| ())
            };
            if let Err(err) = r {
                errors.push(err);
            }
        }
        self.reload(w);
        match errors.first() {
            Some(e) => self.status(w, e),
            None => self.status(
                w,
                &format!(
                    "{} {} item(s)",
                    if forever {
                        "Deleted"
                    } else {
                        "Moved to the Trash"
                    },
                    sel.len()
                ),
            ),
        }
    }

    fn restore(&mut self, w: &mut UiWindow) {
        let mut last = Err(String::new());
        for e in self.selected(w) {
            if let Some(t) = &e.trashed {
                last = fileops::restore(t);
            }
        }
        self.reload(w);
        match last {
            Ok(p) => self.status(w, &format!("Restored to {}", fs::dirname(&p))),
            Err(e) if !e.is_empty() => self.status(w, &e),
            _ => {}
        }
    }

    fn search(&mut self, w: &mut UiWindow, q: &str) {
        if q.is_empty() {
            self.reload(w);
            return;
        }
        let base = if self.in_trash() {
            String::from("/")
        } else {
            self.dir.clone()
        };
        let q = q.to_lowercase();
        let mut found = Vec::new();
        let mut stack = vec![(base.clone(), 0)];
        while let Some((dir, depth)) = stack.pop() {
            if found.len() >= 300 || ["/proc", "/sys", "/dev"].contains(&dir.as_str()) {
                continue;
            }
            for mut e in self.read_dir(&dir).unwrap_or_default() {
                if e.mode & S_IFMT == S_IFDIR && depth < 8 {
                    stack.push((e.path.clone(), depth + 1));
                }
                if e.name.to_lowercase().contains(&q) {
                    let rel = e.path.strip_prefix(&base).unwrap_or(&e.path);
                    e.name = String::from(rel.trim_start_matches('/'));
                    found.push(e);
                }
            }
        }
        let n = found.len();
        self.show(w, found);
        self.status(w, &format!("{n} found under {base}"));
        if let Some(f) = w.ui.get_mut::<TextField>(PATH) {
            f.set_text(&format!("Search: {q}"));
        }
    }

    fn context_menu(&mut self, w: &mut UiWindow, owner: u32, x: i32, y: i32) {
        let sel = self.selected(w);
        let mut items = Vec::new();
        if self.in_trash() {
            if !sel.is_empty() {
                items.push(MenuItem::new("Restore", C_RESTORE));
                items.push(MenuItem::new("Delete Permanently", C_DELETE).key("Delete"));
                items.push(MenuItem::separator());
            }
            items.push(MenuItem::new("Empty Trash", C_EMPTY));
        } else if sel.is_empty() {
            items.push(MenuItem::new("New Folder…", C_NEW_FOLDER).key("Ctrl+Shift+N"));
            items.push(MenuItem::new("New File…", C_NEW_FILE));
            items.push(MenuItem::new("Paste", C_PASTE).key("Ctrl+V"));
            items.push(MenuItem::separator());
            items.push(MenuItem::new("Select All", C_SELECT_ALL).key("Ctrl+A"));
            items.push(MenuItem::new("Show Hidden Files", C_HIDDEN).checked(self.show_hidden));
            items.push(MenuItem::new("Open Terminal Here", C_TERMINAL));
            items.push(MenuItem::separator());
            items.push(MenuItem::new("Properties", C_PROPS).key("Alt+Enter"));
        } else {
            items.push(MenuItem::new("Open", C_OPEN).key("Enter"));
            self.open_with.clear();
            if sel.len() == 1 && !sel[0].is_dir() {
                let apps = assoc::apps_for(&sel[0].path);
                for (k, a) in apps.iter().enumerate().skip(1).take(8) {
                    items.push(MenuItem::new(
                        &format!("Open With {}", a.name),
                        C_OPEN_WITH + k as u32,
                    ));
                }
                self.open_with = apps;
            }
            items.push(MenuItem::separator());
            items.push(MenuItem::new("Cut", C_CUT).key("Ctrl+X"));
            items.push(MenuItem::new("Copy", C_COPY).key("Ctrl+C"));
            items.push(MenuItem::separator());
            let mut rn = MenuItem::new("Rename…", C_RENAME).key("F2");
            if sel.len() != 1 {
                rn = rn.disabled();
            }
            items.push(rn);
            items.push(MenuItem::new("Move to Trash", C_TRASH).key("Delete"));
            items.push(MenuItem::separator());
            items.push(MenuItem::new("Properties", C_PROPS).key("Alt+Enter"));
        }
        w.ui.context_menu(owner, items, x, y);
    }
}

fn ask_conflict(d: &mut Display, w: &mut UiWindow, name: &str) -> Conflict {
    match dialogs::message(
        d,
        w,
        "File exists",
        &format!("“{name}” already exists in this folder."),
        &["Cancel", "Skip", "Replace", "Keep Both"],
    ) {
        Some(1) => Conflict::Skip,
        Some(2) => Conflict::Replace,
        Some(3) => Conflict::KeepBoth,
        _ => Conflict::Cancel,
    }
}

// ---- properties dialog ----

const P_NAME: u32 = 1;
const P_APPLY: u32 = 2;
const P_CLOSE: u32 = 3;
const P_ESC: u32 = 4;
const P_BITS: u32 = 10;

fn properties(d: &mut Display, owner: &mut UiWindow, path: &str) -> bool {
    let Ok(st) = fs::lstat(path) else {
        return false;
    };
    let name = String::from(fs::basename(path).max("/"));
    let e = Entry {
        name: name.clone(),
        path: String::from(path),
        mode: st.mode,
        size: st.size,
        mtime: st.mtime,
        trashed: None,
    };
    let size = if e.is_dir() {
        let (bytes, files) = fileops::tree_size(path);
        format!("{} in {files} files", human(bytes))
    } else {
        format!("{} ({} bytes)", human(st.size), st.size)
    };
    let mut kind = String::from(kind_name(&e));
    if st.mode & S_IFMT == S_IFLNK {
        kind = format!("Link to {}", fs::read_link(path).unwrap_or_default());
    } else if !e.is_dir() {
        if let Some(a) = assoc::default_app(path) {
            kind = format!("{kind}, opens with {}", a.name);
        }
    }
    let info = |k: &str, v: &str| {
        anon(row([
            anon(Label::new(k)).min_size(90, 0),
            anon(Label::new(v)).stretch(1),
        ]))
    };
    let mut perm_rows = Vec::new();
    for (r, who) in ["Owner", "Group", "Others"].iter().enumerate() {
        let mut cells = vec![anon(Label::new(who)).min_size(90, 0)];
        for (b, what) in ["Read", "Write", "Run"].iter().enumerate() {
            let bit = 0o400 >> (r * 3 + b);
            cells.push(
                node(
                    P_BITS + (r * 3 + b) as u32,
                    CheckBox::new(what, st.mode & bit != 0),
                )
                .min_size(80, 0),
            );
        }
        perm_rows.push(anon(ui::Flex::new(false, cells).spacing(6)));
    }
    let mut children = vec![
        anon(row([
            anon(Label::new("Name")).min_size(90, 0),
            node(P_NAME, TextField::new(&name)).stretch(1),
        ])),
        info("Type", &kind),
        info("Location", fs::dirname(path)),
        info("Size", &size),
        info("Modified", &date(st.mtime)),
        info(
            "Owner",
            &format!("{} (uid {}, gid {})", user_name(st.uid), st.uid, st.gid),
        ),
        anon(Label::new("Permissions").bold()),
    ];
    children.extend(perm_rows);
    children.push(anon(Spacer).stretch(1));
    children.push(anon(row([
        anon(Spacer).stretch(1),
        node(P_CLOSE, Button::new("Close")).min_size(80, 0),
        node(P_APPLY, Button::new("Apply").primary()).min_size(80, 0),
    ])));
    let root = anon(ui::Flex::new(true, children).spacing(8).padding(14));
    let mut ui = Ui::new(root);
    ui.add_shortcut(key::ESC, 0, P_ESC);
    let Ok(mut w) = UiWindow::with_parent(
        d,
        &format!("{name} — Properties"),
        420,
        0,
        flags::DECORATED | flags::MODAL,
        owner.id(),
        ui,
    ) else {
        return false;
    };
    let mut changed = false;
    loop {
        w.render();
        owner.render();
        d.wait(&[], w.timeout());
        if d.closed() {
            return changed;
        }
        while let Some(m) = d.next_event() {
            if !w.handle(&m) {
                owner.handle(&m);
            }
        }
        w.tick();
        if w.close_requested {
            return changed;
        }
        for a in w.take_actions() {
            match a {
                Action::Clicked(P_CLOSE) | Action::Command(P_ESC) => return changed,
                Action::Clicked(P_APPLY) | Action::Submitted(P_NAME) => {
                    let mut mode = st.mode & 0o7000;
                    for k in 0..9 {
                        if w.ui.get::<CheckBox>(P_BITS + k).is_some_and(|c| c.checked) {
                            mode |= 0o400 >> k;
                        }
                    }
                    let mut msg = None;
                    if mode != st.mode & 0o7777 && st.mode & S_IFMT != S_IFLNK {
                        if let Err(e) = fs::chmod(path, mode) {
                            msg = Some(format!("Cannot change permissions: {e}"));
                        }
                    }
                    let new =
                        w.ui.get::<TextField>(P_NAME)
                            .map(|t| t.text())
                            .unwrap_or_default();
                    if !new.is_empty() && new != name && !new.contains('/') {
                        let dest = fs::join(fs::dirname(path), &new);
                        if fs::exists(&dest) {
                            msg = Some(format!("“{new}” already exists."));
                        } else if let Err(e) = fs::rename(path, &dest) {
                            msg = Some(format!("Cannot rename: {e}"));
                        }
                    }
                    changed = true;
                    match msg {
                        Some(m) => {
                            dialogs::message(d, &mut w, "Properties", &m, &["OK"]);
                        }
                        None => return true,
                    }
                }
                _ => {}
            }
        }
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let Ok(mut d) = Display::connect() else {
        eprintln!("files: no window server");
        return 1;
    };
    let places = places();
    let place_items: Vec<ListItem> = places
        .iter()
        .map(|(l, p)| {
            let c = match p.as_str() {
                TRASH => rgb(0x8c, 0x95, 0xa1),
                "/" | "/tmp" | "/mnt/host" => rgb(0x57, 0xab, 0x5a),
                _ => rgb(0x53, 0x9b, 0xf5),
            };
            ListItem::new(l).color(c)
        })
        .collect();
    let root = column([
        anon(toolbar(vec![
            node(BACK_BTN, Button::new("‹").flat()).tip("Back (Alt+Left)"),
            node(FWD_BTN, Button::new("›").flat()).tip("Forward (Alt+Right)"),
            node(UP_BTN, Button::new("Up").flat()).tip("Parent folder (Backspace)"),
            node(PATH, TextField::new("")).stretch(1),
            node(SEARCH, TextField::new("").placeholder("Search")).min_size(110, 0),
            node(VIEW_BTN, Button::new("List").flat()).tip("Icons or list (Ctrl+1, Ctrl+2)"),
        ])),
        anon(row([
            node(PLACES, ListView::new(place_items)).min_size(110, 0),
            node(ICONS, IconView::new(Vec::new()).multi().draggable()).stretch(1),
            node(LIST, ListView::new(Vec::new()).multi().draggable()).stretch(1),
        ]))
        .stretch(1),
        node(STATUS, StatusBar::new("")),
    ]);
    let mut ui = Ui::new(anon(root));
    let (ctrl, shift, alt) = (ui::mods::CTRL, ui::mods::SHIFT, ui::mods::ALT);
    for (code, m, cmd) in [
        (46, ctrl, C_COPY),
        (45, ctrl, C_CUT),
        (47, ctrl, C_PASTE),
        (60, 0, C_RENAME),
        (111, 0, C_TRASH),
        (111, shift, C_DELETE),
        (key::ENTER, alt, C_PROPS),
        (49, ctrl | shift, C_NEW_FOLDER),
        (35, ctrl, C_HIDDEN),
        (30, ctrl, C_SELECT_ALL),
        (63, 0, C_REFRESH),
        (key::BACKSPACE, 0, C_UP),
        (key::UP, alt, C_UP),
        (key::LEFT, alt, C_BACK),
        (key::RIGHT, alt, C_FWD),
        (38, ctrl, C_FOCUS_PATH),
        (33, ctrl, C_FOCUS_SEARCH),
        (2, ctrl, C_ICONS),
        (3, ctrl, C_LIST),
        (key::ESC, 0, C_ESC),
    ] {
        ui.add_shortcut(code, m, cmd);
    }
    let Ok(mut w) = UiWindow::new(
        &mut d,
        "Files",
        560,
        400,
        flags::DECORATED | flags::RESIZABLE,
        ui,
    ) else {
        return 1;
    };
    gui::apps::set_window_icon(&w.win, gui::apps::Icon::Files);
    w.win.set_size_limits(320, 220, 0, 0);
    let start = env::args()
        .get(1)
        .cloned()
        .or_else(|| env::var("HOME").map(String::from))
        .unwrap_or_else(|| String::from("/"));
    let mut f = Files {
        dir: String::new(),
        entries: Vec::new(),
        history: Vec::new(),
        hpos: 0,
        show_hidden: false,
        icons: true,
        places,
        open_with: Vec::new(),
    };
    f.set_view(&mut w, true);
    f.go(&mut w, &start);
    eprintln!("files: ready");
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
        // Text fields keep their own editing keys.
        let editing = matches!(w.ui.focus(), Some(PATH) | Some(SEARCH));
        for a in w.take_actions() {
            match a {
                Action::Command(
                    C_UP | C_RENAME | C_TRASH | C_DELETE | C_COPY | C_CUT | C_PASTE | C_ESC
                    | C_SELECT_ALL,
                ) if editing => {
                    if a == Action::Command(C_ESC) {
                        w.ui.set_focus(Some(if f.icons { ICONS } else { LIST }));
                    }
                }
                Action::Clicked(UP_BTN) | Action::Command(C_UP) => {
                    if !f.in_trash() && f.dir != "/" {
                        let p = String::from(fs::dirname(&f.dir));
                        f.go(&mut w, &p);
                    }
                }
                Action::Clicked(BACK_BTN) | Action::Command(C_BACK) => f.history_step(&mut w, -1),
                Action::Clicked(FWD_BTN) | Action::Command(C_FWD) => f.history_step(&mut w, 1),
                Action::Clicked(VIEW_BTN) => f.set_view(&mut w, !f.icons),
                Action::Command(C_ICONS) => f.set_view(&mut w, true),
                Action::Command(C_LIST) => f.set_view(&mut w, false),
                Action::Command(C_FOCUS_PATH) => w.ui.set_focus(Some(PATH)),
                Action::Command(C_FOCUS_SEARCH) => w.ui.set_focus(Some(SEARCH)),
                Action::Command(C_REFRESH) => f.reload(&mut w),
                Action::Command(C_HIDDEN) => {
                    f.show_hidden = !f.show_hidden;
                    f.reload(&mut w);
                }
                Action::Submitted(PATH) => {
                    let p =
                        w.ui.get::<TextField>(PATH)
                            .map(|t| t.text())
                            .unwrap_or_default();
                    f.go(&mut w, &p);
                    w.ui.set_focus(Some(if f.icons { ICONS } else { LIST }));
                }
                Action::Submitted(SEARCH) => {
                    let q =
                        w.ui.get::<TextField>(SEARCH)
                            .map(|t| t.text())
                            .unwrap_or_default();
                    f.search(&mut w, &q);
                }
                Action::Selected(PLACES, i) => {
                    if let Some((_, p)) = f.places.get(i).cloned() {
                        f.go(&mut w, &p);
                    }
                }
                Action::Activated(ICONS | LIST, i) => f.open(&mut w, i),
                Action::Command(C_OPEN) => {
                    let sel = f.selection(&w);
                    for i in sel {
                        f.open(&mut w, i);
                    }
                }
                Action::Command(c) if c > C_OPEN_WITH && c < C_OPEN_WITH + 16 => {
                    let app = f.open_with.get((c - C_OPEN_WITH) as usize).cloned();
                    let sel = f.selected(&w);
                    if let (Some(app), Some(e)) = (app, sel.first()) {
                        if let Err(err) = assoc::open_with(&app, &e.path) {
                            f.status(&mut w, &err);
                        }
                    }
                }
                Action::Selected(ICONS | LIST, _) => f.update_status(&mut w),
                Action::ContextMenu(id @ (ICONS | LIST), x, y) => f.context_menu(&mut w, id, x, y),
                Action::Command(C_COPY) => f.copy(&mut w, false),
                Action::Command(C_CUT) => f.copy(&mut w, true),
                Action::Command(C_PASTE) => f.paste(&mut d, &mut w),
                Action::Command(C_RENAME) => f.rename(&mut d, &mut w),
                Action::Command(C_TRASH) => f.trash(&mut d, &mut w, false),
                Action::Command(C_DELETE) => f.trash(&mut d, &mut w, true),
                Action::Command(C_RESTORE) => f.restore(&mut w),
                Action::Command(C_EMPTY) => {
                    if dialogs::message(
                        &mut d,
                        &mut w,
                        "Empty Trash",
                        "Delete everything in the Trash for good?",
                        &["Cancel", "Empty Trash"],
                    ) == Some(1)
                    {
                        match fileops::empty_trash() {
                            Ok(n) => f.status(&mut w, &format!("Deleted {n} item(s)")),
                            Err(e) => f.status(&mut w, &e),
                        }
                        f.reload(&mut w);
                    }
                }
                Action::Command(C_NEW_FOLDER) => f.new_item(&mut d, &mut w, true),
                Action::Command(C_NEW_FILE) => f.new_item(&mut d, &mut w, false),
                Action::Command(C_SELECT_ALL) => {
                    if let Some(v) = w.ui.get_mut::<IconView>(ICONS) {
                        v.marked.iter_mut().for_each(|m| *m = true);
                    }
                    if let Some(l) = w.ui.get_mut::<ListView>(LIST) {
                        l.marked.iter_mut().for_each(|m| *m = true);
                    }
                    f.update_status(&mut w);
                }
                Action::Command(C_TERMINAL) => {
                    if !f.in_trash() {
                        let cmd = format!("cd {} && exec sh", shell_quote(&f.dir));
                        let _ = gui::spawn("/bin/term", &["/bin/sh", "-c", &cmd]);
                    }
                }
                Action::Command(C_PROPS) => {
                    let target = f
                        .selected(&w)
                        .first()
                        .map(|e| e.path.clone())
                        .or_else(|| (!f.in_trash()).then(|| f.dir.clone()));
                    if let Some(p) = target {
                        if properties(&mut d, &mut w, &p) {
                            f.reload(&mut w);
                        }
                    }
                }
                Action::DragStart(ICONS | LIST) => {
                    let paths: Vec<String> = f.selected(&w).into_iter().map(|e| e.path).collect();
                    let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
                    w.start_drag(mime::URI_LIST, wsproto::uri_list(&refs).as_bytes());
                }
                Action::Dropped(_, m, data) if m == mime::URI_LIST => {
                    let paths = wsproto::parse_uri_list(&String::from_utf8_lossy(&data));
                    if f.in_trash() {
                        for p in &paths {
                            if let Err(e) = fileops::trash(p) {
                                f.status(&mut w, &e);
                            }
                        }
                        f.reload(&mut w);
                    } else {
                        f.transfer(&mut d, &mut w, paths, false);
                    }
                }
                _ => {}
            }
        }
        gui::reap_children();
    }
}
