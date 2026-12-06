//! settings: the desktop's settings.
//!
//!   settings [PAGE]                      opens the window (on a page by name)
//!   settings -s SECTION KEY VALUE        sets a desktop setting and applies it
//!   settings -u SECTION KEY              back to the default
//!   settings -g SECTION KEY              prints a setting
//!
//! Pages: Appearance, Desktop, Mouse, Date & Time, Network, Users,
//! Default Applications and About. Changes apply at once: the user's
//! `~/.config/rux/desktop.conf` is saved and every window re-themes.
#![no_std]
#![no_main]

extern crate alloc;

use gui::apps::{set_window_icon, Icon};
use gui::config::{self, DESKTOP};
use gui::uiwin::UiWindow;
use gui::{dialogs, flags, Display, Msg};
use ui::config::{color_text, Appearance, ACCENTS, BACKDROPS};
use ui::{
    anon, column, node, row, Action, Button, CheckBox, ComboBox, Grid, GroupBox, Label, ListItem,
    ListView, RadioGroup, ScrollArea, Slider, Stack, Ui,
};
use ulib::prelude::*;

const PAGES: [&str; 8] = [
    "Appearance",
    "Desktop",
    "Mouse",
    "Date & Time",
    "Network",
    "Users",
    "Default Applications",
    "About",
];

// Widgets.
const NAV: u32 = 1;
const STACK: u32 = 2;
const THEME: u32 = 10;
const ACCENT: u32 = 11;
const DENSITY: u32 = 12;
const BACKGROUND: u32 = 20;
const ICONS: u32 = 21;
const CLOCK24: u32 = 22;
const SECONDS: u32 = 23;
const DOUBLE: u32 = 30;
const DOUBLE_LABEL: u32 = 31;
const TEST_AREA: u32 = 32;
const LEFT_HANDED: u32 = 33;
const NATURAL: u32 = 34;
const NOW: u32 = 40;
const SYNC: u32 = 41;
const SYNC_RESULT: u32 = 42;
const NET_LIST: u32 = 50;
const NET_REFRESH: u32 = 51;
const USER_LIST: u32 = 60;
const USER_ADD: u32 = 61;
const USER_REMOVE: u32 = 62;
const USER_PASSWORD: u32 = 63;
const TYPE_LIST: u32 = 70;
const TYPE_APP: u32 = 71;

const DENSITIES: [&str; 3] = ["normal", "compact", "comfortable"];
const THEMES: [&str; 3] = ["light", "dark", "contrast"];

fn label(text: &str) -> ui::Node {
    anon(Label::new(text))
}

fn muted(text: &str) -> ui::Node {
    let mut l = Label::new(text);
    l.muted = true;
    l.wrap = true;
    anon(l)
}

fn field(text: &str, w: ui::Node) -> ui::Node {
    anon(row([label(text), w.stretch(1)]).spacing(10))
}

fn page(title: &str, children: Vec<ui::Node>) -> ui::Node {
    let mut t = Label::new(title);
    t.font = gfx::font::SANS_LARGE;
    let mut all = vec![anon(t)];
    all.extend(children);
    anon(ScrollArea::new(anon(
        ui::Flex::new(true, all).spacing(12).padding(16),
    )))
}

/// Pictures that can be the desktop background.
fn pictures() -> Vec<String> {
    let home = String::from(env::var("HOME").unwrap_or("/"));
    let mut v = Vec::new();
    for dir in ["/usr/share/images", &fs::join(&home, "Pictures")] {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap_or_default()
            .into_iter()
            .filter(|e| ui::files::is_image(&e.name))
            .map(|e| fs::join(dir, &e.name))
            .collect();
        names.sort();
        v.extend(names);
    }
    v
}

fn appearance_page(a: &Appearance) -> ui::Node {
    let theme = THEMES.iter().position(|t| *t == a.theme).unwrap_or(0);
    let mut accents: Vec<&str> = vec!["Theme default"];
    accents.extend(ACCENTS.iter().map(|(n, _)| *n));
    let accent = a
        .accent
        .and_then(|c| ACCENTS.iter().position(|(_, x)| *x == c))
        .map_or(0, |i| i + 1);
    let density = DENSITIES.iter().position(|d| *d == a.density).unwrap_or(0);
    page(
        "Appearance",
        vec![
            anon(GroupBox::new(
                "Style",
                node(THEME, RadioGroup::new(&["Light", "Dark", "High contrast"], theme)),
            )),
            field("Accent colour", node(ACCENT, ComboBox::new(&accents, accent))),
            field(
                "Control size",
                node(
                    DENSITY,
                    ComboBox::new(&["Normal", "Compact", "Comfortable"], density),
                ),
            ),
            muted("Windows change as soon as you choose. Programs that draw their own colours, such as the terminal, keep them."),
        ],
    )
}

fn background_choices() -> (Vec<String>, Vec<String>) {
    // (labels, values): values are "backdrop:N" or a picture path.
    let mut labels = Vec::new();
    let mut values = Vec::new();
    for (i, (n, _, _)) in BACKDROPS.iter().enumerate() {
        labels.push(format!("{n} (colour)"));
        values.push(format!("backdrop:{i}"));
    }
    for p in pictures() {
        labels.push(String::from(fs::basename(&p)));
        values.push(p);
    }
    (labels, values)
}

fn desktop_page(a: &Appearance) -> ui::Node {
    let (labels, values) = background_choices();
    let cur = if a.wallpaper.is_empty() {
        BACKDROPS
            .iter()
            .position(|(_, t, b)| (*t, *b) == a.backdrop)
            .unwrap_or(0)
    } else {
        values.iter().position(|v| *v == a.wallpaper).unwrap_or(0)
    };
    let refs: Vec<&str> = labels.iter().map(|s| s.as_str()).collect();
    page(
        "Desktop",
        vec![
            field("Background", node(BACKGROUND, ComboBox::new(&refs, cur))),
            node(
                ICONS,
                CheckBox::new("Show icons on the desktop", a.show_icons),
            ),
            anon(GroupBox::new(
                "Clock",
                anon(
                    column([
                        node(CLOCK24, CheckBox::new("24-hour clock", a.clock_24h)),
                        node(SECONDS, CheckBox::new("Show seconds", a.clock_seconds)),
                    ])
                    .spacing(6),
                ),
            )),
        ],
    )
}

fn mouse_page(a: &Appearance) -> ui::Node {
    page(
        "Mouse",
        vec![
            field(
                "Double-click speed",
                node(DOUBLE, Slider::new(150, 1000, a.double_click_ms as i32)),
            ),
            node(DOUBLE_LABEL, Label::new(&double_text(a.double_click_ms))),
            node(
                TEST_AREA,
                ListView::new(vec![ListItem::new("Double-click here to test")]),
            )
            .min_size(0, 30),
            node(
                LEFT_HANDED,
                CheckBox::new("Left-handed (swap the buttons)", a.left_handed),
            ),
            node(
                NATURAL,
                CheckBox::new(
                    "Natural scrolling (content follows the wheel)",
                    a.natural_scroll,
                ),
            ),
        ],
    )
}

fn double_text(ms: u32) -> String {
    format!("Two clicks within {ms} ms make a double click.")
}

fn now_text() -> String {
    let (y, mo, d, h, mi, s, _) = ulib::time::civil(ulib::time::now());
    let a = config::appearance();
    format!("{y:04}-{mo:02}-{d:02}   {}", a.clock(h, mi, s))
}

fn time_page() -> ui::Node {
    let mut now = Label::new(&now_text());
    now.font = gfx::font::SANS_BOLD;
    page(
        "Date & Time",
        vec![
            node(NOW, now),
            muted("The clock is kept in UTC."),
            anon(
                row([
                    node(SYNC, Button::new("Synchronize with the network")),
                    node(SYNC_RESULT, Label::new("")).stretch(1),
                ])
                .spacing(10),
            ),
        ],
    )
}

fn net_lines() -> Vec<ListItem> {
    let (_, out) = gui::run_capture("ifconfig", &[]);
    let mut v: Vec<ListItem> = out
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(ListItem::new)
        .collect();
    if v.is_empty() {
        v.push(ListItem::new("No network interfaces."));
    }
    v
}

fn network_page() -> ui::Node {
    page(
        "Network",
        vec![
            node(NET_LIST, ListView::new(net_lines())).min_size(0, 220),
            anon(row([node(NET_REFRESH, Button::new("Refresh"))])),
            muted("Use ifconfig, ip, route and dhcpc in a terminal to change the network."),
        ],
    )
}

fn user_items() -> Vec<ListItem> {
    let text = fs::read("/etc/passwd").unwrap_or_default();
    String::from_utf8_lossy(&text)
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            let uid: u32 = f.get(2)?.parse().ok()?;
            (uid == 0 || uid >= 1000).then(|| {
                ListItem::new(f[0]).detail(&format!("uid {uid}, {}", f.get(5).unwrap_or(&"")))
            })
        })
        .collect()
}

fn users_page() -> ui::Node {
    page(
        "Users",
        vec![
            node(USER_LIST, ListView::new(user_items())).min_size(0, 160),
            anon(
                row([
                    node(USER_ADD, Button::new("Add…")),
                    node(USER_PASSWORD, Button::new("Set Password…")),
                    node(USER_REMOVE, Button::new("Remove")),
                ])
                .spacing(8),
            ),
            muted("Adding and removing accounts needs administrator (root) rights."),
        ],
    )
}

/// Every file type some application opens, with the apps for it.
fn known_types() -> Vec<(String, Vec<gui::apps::App>)> {
    let apps = gui::apps::installed();
    let mut types: Vec<String> = apps.iter().flat_map(|a| a.types.clone()).collect();
    types.sort();
    types.dedup();
    types
        .into_iter()
        .map(|t| {
            let list = apps
                .iter()
                .filter(|a| a.types.contains(&t))
                .cloned()
                .collect();
            (t, list)
        })
        .collect()
}

fn type_items(types: &[(String, Vec<gui::apps::App>)]) -> Vec<ListItem> {
    let defaults = gui::assoc::defaults();
    types
        .iter()
        .map(|(t, apps)| {
            let chosen = defaults
                .iter()
                .find(|(k, _)| k == t)
                .and_then(|(_, id)| apps.iter().find(|a| a.id == *id))
                .or(apps.first())
                .map_or("", |a| a.name.as_str());
            ListItem::new(t).detail(chosen)
        })
        .collect()
}

fn defaults_page(types: &[(String, Vec<gui::apps::App>)]) -> ui::Node {
    page(
        "Default Applications",
        vec![
            node(TYPE_LIST, ListView::new(type_items(types))).min_size(0, 200),
            field("Open with", node(TYPE_APP, ComboBox::new(&["—"], 0))),
            muted("The open command and double clicks in Files use these."),
        ],
    )
}

fn about_page() -> ui::Node {
    let mut cells = Vec::new();
    for (k, v) in gui::system_info() {
        let mut l = Label::new(k);
        l.muted = true;
        cells.push(anon(l));
        cells.push(label(&v));
    }
    page(
        "About",
        vec![
            label("Rux32, a UNIX-like operating system for 32-bit RISC-V, written in Rust."),
            anon(Grid::new(2, cells)),
        ],
    )
}

struct App {
    types: Vec<(String, Vec<gui::apps::App>)>,
    backgrounds: Vec<String>,
}

impl App {
    fn set(&self, d: &mut Display, w: &mut UiWindow, section: &str, key: &str, value: &str) {
        if let Err(e) = config::set(DESKTOP, section, key, value) {
            dialogs::message(d, w, "Settings", &format!("Cannot save: {e}"), &["OK"]);
            return;
        }
        config::changed(d);
    }

    fn unset(&self, d: &mut Display, key: (&str, &str)) {
        let _ = config::unset(DESKTOP, key.0, key.1);
        config::changed(d);
    }

    fn selected_type(&self, w: &UiWindow) -> Option<usize> {
        w.ui.get::<ListView>(TYPE_LIST).and_then(|l| l.selected)
    }

    fn show_type(&self, w: &mut UiWindow) {
        let Some(i) = self.selected_type(w) else {
            return;
        };
        let (t, apps) = &self.types[i];
        let defaults = gui::assoc::defaults();
        let cur = defaults
            .iter()
            .find(|(k, _)| k == t)
            .and_then(|(_, id)| apps.iter().position(|a| a.id == *id))
            .unwrap_or(0);
        if let Some(c) = w.ui.get_mut::<ComboBox>(TYPE_APP) {
            c.options = apps.iter().map(|a| a.name.clone()).collect();
            c.selected = cur;
        }
        w.ui.relayout();
    }

    fn selected_user(&self, w: &UiWindow) -> Option<String> {
        let l = w.ui.get::<ListView>(USER_LIST)?;
        l.selected
            .and_then(|i| l.items.get(i))
            .map(|it| it.text.clone())
    }

    fn reload_users(&self, w: &mut UiWindow) {
        if let Some(l) = w.ui.get_mut::<ListView>(USER_LIST) {
            l.set_items(user_items());
        }
    }

    fn add_user(&self, d: &mut Display, w: &mut UiWindow) {
        let Some(name) = dialogs::input(d, w, "Add User", "Name of the new account:", "") else {
            return;
        };
        let name = String::from(name.trim());
        if name.is_empty() {
            return;
        }
        let (code, out) = gui::run_capture("useradd", &["-m", &name]);
        if code != 0 {
            dialogs::message(d, w, "Add User", out.trim(), &["OK"]);
            return;
        }
        self.reload_users(w);
        self.set_password(d, w, &name);
    }

    fn set_password(&self, d: &mut Display, w: &mut UiWindow, name: &str) {
        let Some(p1) =
            dialogs::password(d, w, "Set Password", &format!("New password for {name}:"))
        else {
            return;
        };
        let Some(p2) = dialogs::password(d, w, "Set Password", "The same password again:") else {
            return;
        };
        let msg = if p1 != p2 {
            String::from("The passwords do not match.")
        } else {
            match apps::users::set_password(name, &p1) {
                Ok(()) => format!("The password of {name} was changed."),
                Err(e) => e,
            }
        };
        dialogs::message(d, w, "Set Password", &msg, &["OK"]);
    }

    fn remove_user(&self, d: &mut Display, w: &mut UiWindow, name: &str) {
        if name == "root" {
            dialogs::message(
                d,
                w,
                "Remove User",
                "The root account cannot be removed.",
                &["OK"],
            );
            return;
        }
        let q = format!("Remove the account {name}? Its home folder is kept.");
        if dialogs::message(d, w, "Remove User", &q, &["Cancel", "Remove"]) != Some(1) {
            return;
        }
        let (code, out) = gui::run_capture("userdel", &[name]);
        if code != 0 {
            dialogs::message(d, w, "Remove User", out.trim(), &["OK"]);
        }
        self.reload_users(w);
    }

    fn action(&mut self, d: &mut Display, w: &mut UiWindow, a: Action) {
        match a {
            Action::Selected(NAV, i) => {
                if let Some(s) = w.ui.get_mut::<Stack>(STACK) {
                    s.show(i);
                }
                w.ui.relayout();
            }
            Action::Selected(THEME, i) => self.set(d, w, "appearance", "theme", THEMES[i]),
            Action::Selected(ACCENT, 0) => self.unset(d, ("appearance", "accent")),
            Action::Selected(ACCENT, i) => {
                let c = color_text(ACCENTS[i - 1].1);
                self.set(d, w, "appearance", "accent", &c)
            }
            Action::Selected(DENSITY, i) => self.set(d, w, "appearance", "density", DENSITIES[i]),
            Action::Selected(BACKGROUND, i) => {
                let v = self.backgrounds[i].clone();
                if let Some(n) = v.strip_prefix("backdrop:") {
                    let (_, t, b) = BACKDROPS[n.parse::<usize>().unwrap_or(0)];
                    let _ = config::unset(DESKTOP, "appearance", "wallpaper");
                    let bd = format!("{} {}", color_text(t), color_text(b));
                    self.set(d, w, "appearance", "backdrop", &bd);
                } else {
                    self.set(d, w, "appearance", "wallpaper", &v);
                }
            }
            Action::Toggled(ICONS, on) => self.set(d, w, "desktop", "icons", yes(on)),
            Action::Toggled(CLOCK24, on) => self.set(d, w, "clock", "24h", yes(on)),
            Action::Toggled(SECONDS, on) => self.set(d, w, "clock", "seconds", yes(on)),
            Action::Toggled(LEFT_HANDED, on) => self.set(d, w, "mouse", "left_handed", yes(on)),
            Action::Toggled(NATURAL, on) => self.set(d, w, "mouse", "natural_scroll", yes(on)),
            Action::Changed(DOUBLE) => {
                let v = w.ui.get::<Slider>(DOUBLE).map_or(400, |s| s.value) as u32;
                if let Some(l) = w.ui.get_mut::<Label>(DOUBLE_LABEL) {
                    l.text = double_text(v);
                }
                self.set(d, w, "mouse", "double_click_ms", &format!("{v}"));
            }
            Action::Activated(TEST_AREA, _) => {
                if let Some(l) = w.ui.get_mut::<ListView>(TEST_AREA) {
                    l.set_items(vec![ListItem::new("Double click detected!")]);
                }
            }
            Action::Clicked(SYNC) => {
                if let Some(l) = w.ui.get_mut::<Label>(SYNC_RESULT) {
                    l.text = String::from("Asking the time server…");
                }
                w.render();
                let (code, out) = gui::run_capture("ntpdate", &[]);
                let first = out.lines().last().unwrap_or("").trim();
                let text = if code == 0 {
                    format!("Done. {first}")
                } else {
                    format!("Failed: {first}")
                };
                if let Some(l) = w.ui.get_mut::<Label>(SYNC_RESULT) {
                    l.text = text;
                }
            }
            Action::Clicked(NET_REFRESH) => {
                if let Some(l) = w.ui.get_mut::<ListView>(NET_LIST) {
                    l.set_items(net_lines());
                }
            }
            Action::Clicked(USER_ADD) => self.add_user(d, w),
            Action::Clicked(USER_PASSWORD) => match self.selected_user(w) {
                Some(n) => self.set_password(d, w, &n),
                None => {
                    dialogs::message(d, w, "Set Password", "Choose an account first.", &["OK"]);
                }
            },
            Action::Clicked(USER_REMOVE) => {
                if let Some(n) = self.selected_user(w) {
                    self.remove_user(d, w, &n);
                }
            }
            Action::Selected(TYPE_LIST, _) => self.show_type(w),
            Action::Selected(TYPE_APP, i) => {
                if let Some(t) = self.selected_type(w) {
                    let (ty, apps) = &self.types[t];
                    if let Some(app) = apps.get(i) {
                        let _ = gui::assoc::set_default(ty, &app.id);
                    }
                    let items = type_items(&self.types);
                    if let Some(l) = w.ui.get_mut::<ListView>(TYPE_LIST) {
                        let sel = l.selected;
                        l.set_items(items);
                        l.select(sel);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Shows the current settings in the controls (they may have been changed
/// elsewhere, e.g. with `settings -s`).
fn sync_controls(w: &mut UiWindow) {
    let a = config::appearance();
    if let Some(r) = w.ui.get_mut::<RadioGroup>(THEME) {
        r.selected = THEMES.iter().position(|t| *t == a.theme).unwrap_or(0);
    }
    if let Some(c) = w.ui.get_mut::<ComboBox>(ACCENT) {
        c.selected = a
            .accent
            .and_then(|c| ACCENTS.iter().position(|(_, x)| *x == c))
            .map_or(0, |i| i + 1);
    }
    if let Some(c) = w.ui.get_mut::<ComboBox>(DENSITY) {
        c.selected = DENSITIES.iter().position(|d| *d == a.density).unwrap_or(0);
    }
    for (id, on) in [
        (ICONS, a.show_icons),
        (CLOCK24, a.clock_24h),
        (SECONDS, a.clock_seconds),
        (LEFT_HANDED, a.left_handed),
        (NATURAL, a.natural_scroll),
    ] {
        if let Some(c) = w.ui.get_mut::<CheckBox>(id) {
            c.checked = on;
        }
    }
    if let Some(s) = w.ui.get_mut::<Slider>(DOUBLE) {
        s.value = a.double_click_ms as i32;
    }
    if let Some(l) = w.ui.get_mut::<Label>(DOUBLE_LABEL) {
        l.text = double_text(a.double_click_ms);
    }
}

fn yes(on: bool) -> &'static str {
    if on {
        "yes"
    } else {
        "no"
    }
}

/// `settings -s/-u/-g ...` from the shell.
fn command_line(args: &[String]) -> i32 {
    let a: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    match a.as_slice() {
        ["-g", sec, key] => match config::load(DESKTOP).get(sec, key) {
            Some(v) => {
                println!("{v}");
                0
            }
            None => 1,
        },
        [flag @ ("-s" | "-u"), sec, key, rest @ ..] => {
            let r = if *flag == "-s" {
                if rest.is_empty() {
                    eprintln!("settings: -s needs a value");
                    return 2;
                }
                config::set(DESKTOP, sec, key, &rest.join(" "))
            } else {
                config::unset(DESKTOP, sec, key)
            };
            if let Err(e) = r {
                eprintln!("settings: {e}");
                return 1;
            }
            if let Ok(mut d) = Display::connect() {
                config::changed(&mut d);
            }
            0
        }
        _ => {
            eprintln!(
                "usage: settings [PAGE] | -s SECTION KEY VALUE | -u SECTION KEY | -g SECTION KEY"
            );
            2
        }
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    if args.get(1).is_some_and(|a| a.starts_with('-')) {
        return command_line(&args[1..]);
    }
    let start = args
        .get(1)
        .and_then(|p| {
            PAGES
                .iter()
                .position(|n| n.to_ascii_lowercase().starts_with(&p.to_ascii_lowercase()))
        })
        .unwrap_or(0);
    let Ok(mut d) = Display::connect() else {
        eprintln!("settings: no window server");
        return 1;
    };
    let a = config::appearance();
    let types = known_types();
    let (_, backgrounds) = background_choices();
    let mut stack = Stack::new(vec![
        appearance_page(&a),
        desktop_page(&a),
        mouse_page(&a),
        time_page(),
        network_page(),
        users_page(),
        defaults_page(&types),
        about_page(),
    ]);
    stack.show(start);
    let mut nav = ListView::new(PAGES.iter().map(|p| ListItem::new(p)).collect());
    nav.select(Some(start));
    let root = row([
        node(NAV, nav).min_size(170, 0),
        node(STACK, stack).stretch(1),
    ]);
    let mut ui = Ui::new(anon(root));
    ui.set_focus(Some(NAV));
    let Ok(mut w) = UiWindow::new(
        &mut d,
        "Settings",
        600,
        420,
        flags::DECORATED | flags::RESIZABLE,
        ui,
    ) else {
        return 1;
    };
    set_window_icon(&w.win, Icon::Settings);
    w.win.set_size_limits(480, 320, 0, 0);
    let mut app = App { types, backgrounds };
    println!("settings: ready");
    let mut last_clock = String::new();
    loop {
        w.render();
        d.wait(&[], w.timeout().min(1000));
        if d.closed() {
            return 0;
        }
        while let Some(m) = d.next_event() {
            if let Msg::Key {
                code: abi::input::key::ESC,
                state: 1,
                ..
            } = m
            {
                return 0;
            }
            if let Msg::ConfigChanged = m {
                sync_controls(&mut w);
            }
            w.handle(&m);
        }
        w.tick();
        if w.close_requested {
            return 0;
        }
        let now = now_text();
        if now != last_clock {
            last_clock = now.clone();
            if let Some(l) = w.ui.get_mut::<Label>(NOW) {
                l.text = now;
            }
        }
        for a in w.take_actions() {
            app.action(&mut d, &mut w, a);
        }
    }
}
