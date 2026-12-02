//! gallery: every widget of the `ui` toolkit on one window, for trying
//! them out and for the GUI tests.
#![no_std]
#![no_main]

extern crate alloc;

use gui::apps::{set_window_icon, Icon};
use gui::uiwin::UiWindow;
use gui::{dialogs, flags, Display};
use ui::{
    anon, column, node, row, Action, Button, CheckBox, Column, ComboBox, GroupBox, Label, ListItem,
    ListView, MenuBar, MenuItem, ProgressBar, RadioGroup, ScrollArea, Separator, Slider, SpinBox,
    Splitter, StatusBar, Switch, TableView, Tabs, TextArea, TextField, TreeItem, TreeView, Ui,
};
use ulib::prelude::*;

// Widget ids.
const NAME: u32 = 1;
const GREET: u32 = 2;
const CHECK: u32 = 3;
const SWITCH: u32 = 4;
const RADIO: u32 = 5;
const SLIDER: u32 = 6;
const PROGRESS: u32 = 7;
const SPIN: u32 = 8;
const COMBO: u32 = 9;
const LIST: u32 = 10;
const TREE: u32 = 11;
const TABLE: u32 = 12;
const TEXT: u32 = 13;
const STATUS: u32 = 14;
const DIALOG: u32 = 15;
const ASK: u32 = 16;
const TABS: u32 = 17;
const LIST_CTX: u32 = 18;

// Commands.
const QUIT: u32 = 100;
const ABOUT: u32 = 101;
const SHOW_DIALOG: u32 = 102;
const PAGE: u32 = 110;
const CTX_OPEN: u32 = 120;
const CTX_REMOVE: u32 = 121;

fn controls() -> ui::Node {
    let form = column([
        anon(
            row([
                node(NAME, TextField::new("").placeholder("Your name")).stretch(1),
                node(GREET, Button::new("Greet").primary()),
            ])
            .spacing(8),
        ),
        node(CHECK, CheckBox::new("Show line numbers", true)),
        anon(
            row([
                anon(Label::new("Notifications")),
                node(SWITCH, Switch::new(true)),
            ])
            .spacing(12),
        ),
        node(
            RADIO,
            RadioGroup::new(&["Light", "Dark", "High contrast"], 0),
        ),
    ])
    .spacing(10);
    let values = column([
        anon(
            row([
                anon(Label::new("Volume")),
                node(SLIDER, Slider::new(0, 100, 40)).stretch(1),
            ])
            .spacing(8),
        ),
        node(PROGRESS, ProgressBar::new(Some(40))),
        anon(
            row([
                anon(Label::new("Copies")),
                node(SPIN, SpinBox::new(1, 99, 2)),
                anon(Label::new("Paper")),
                node(COMBO, ComboBox::new(&["A4", "Letter", "Legal", "A5"], 0)),
            ])
            .spacing(8),
        ),
        anon(
            row([
                node(DIALOG, Button::new("Show dialog…")).tip("Opens a modal message box"),
                node(ASK, Button::new("Ask a question…")),
            ])
            .spacing(8),
        ),
    ])
    .spacing(10);
    anon(
        column([
            anon(GroupBox::new("Form", anon(form))),
            anon(GroupBox::new("Values", anon(values))),
        ])
        .spacing(10)
        .padding(10),
    )
}

fn lists() -> ui::Node {
    let items = [
        ("Documents", "folder"),
        ("hills.ppm", "image, 180 KiB"),
        ("notes.txt", "text, 2 KiB"),
        ("init", "program"),
        ("README", "text, 9 KiB"),
    ];
    let list = ListView::new(
        items
            .iter()
            .map(|(n, d)| ListItem::new(n).detail(d))
            .collect(),
    )
    .multi();
    let tree = TreeView::new(vec![TreeItem::new("/").with(vec![
        TreeItem::new("bin").with(vec![TreeItem::new("sh"), TreeItem::new("term")]),
        TreeItem::new("etc").with(vec![TreeItem::new("passwd"), TreeItem::new("inittab")]),
        TreeItem::new("home").with(vec![TreeItem::new("user")]),
    ])]);
    anon(Splitter::new(
        false,
        node(TREE, tree),
        node(LIST, list),
        170,
    ))
}

fn table() -> ui::Node {
    let mut t = TableView::new(vec![
        Column::new("Process", 140),
        Column::new("PID", 60).numeric(),
        Column::new("Memory (KiB)", 110).numeric(),
        Column::new("State", 80),
    ]);
    let rows = [
        ("init", 1, 412, "sleeping"),
        ("wsd", 7, 5120, "running"),
        ("desktop", 9, 2304, "sleeping"),
        ("term", 12, 1536, "sleeping"),
        ("sh", 13, 640, "sleeping"),
        ("gallery", 21, 1880, "running"),
    ];
    t.set_rows(
        rows.iter()
            .map(|(n, p, m, s)| {
                vec![
                    String::from(*n),
                    format!("{p}"),
                    format!("{m}"),
                    String::from(*s),
                ]
            })
            .collect(),
        rows.iter().map(|r| r.1 as u64).collect(),
    );
    node(TABLE, t)
}

fn text() -> ui::Node {
    let mut t = TextArea::new(
        "Rux32 widget gallery\n\nSelect text with the mouse or Shift+arrows.\nCtrl+Z undoes, Ctrl+Y redoes.\nDouble-click selects a word, triple-click a line.\n",
    );
    t.line_numbers = true;
    node(TEXT, t)
}

#[no_mangle]
pub fn main() -> i32 {
    let Ok(mut d) = Display::connect() else {
        eprintln!("gallery: no window server");
        return 1;
    };
    let menu = MenuBar::new(vec![
        (
            "File",
            vec![
                MenuItem::new("Show dialog…", SHOW_DIALOG).key("Ctrl+D"),
                MenuItem::separator(),
                MenuItem::new("Quit", QUIT).key("Ctrl+Q"),
            ],
        ),
        (
            "View",
            vec![
                MenuItem::new("Controls", PAGE).key("Alt+1"),
                MenuItem::new("Lists", PAGE + 1).key("Alt+2"),
                MenuItem::new("Table", PAGE + 2).key("Alt+3"),
                MenuItem::new("Text", PAGE + 3).key("Alt+4"),
            ],
        ),
        ("Help", vec![MenuItem::new("About the gallery", ABOUT)]),
    ]);
    let tabs = Tabs::new(vec![
        ("Controls", anon(ScrollArea::new(controls()))),
        ("Lists", lists()),
        ("Table", table()),
        ("Text", text()),
    ]);
    let root = column([
        anon(menu),
        node(TABS, tabs).stretch(1),
        anon(Separator::horizontal()),
        node(STATUS, StatusBar::new("Ready")),
    ]);
    let mut ui = Ui::new(anon(root));
    ui.add_shortcut(abi::input::key::Q, ui::mods::CTRL, QUIT);
    ui.add_shortcut(32, ui::mods::CTRL, SHOW_DIALOG); // Ctrl+D
    ui.set_focus(Some(NAME));
    for i in 0..4 {
        ui.add_shortcut(abi::input::key::N1 + i as u16, ui::mods::ALT, PAGE + i);
    }
    let Ok(mut w) = UiWindow::new(
        &mut d,
        "Widget Gallery",
        520,
        380,
        flags::DECORATED | flags::RESIZABLE,
        ui,
    ) else {
        return 1;
    };
    w.win.set_size_limits(360, 300, 0, 0);
    set_window_icon(&w.win, Icon::Gallery);
    println!("gallery: ready");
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
            let status = match a {
                Action::Command(QUIT) => return 0,
                Action::Command(c) if (PAGE..PAGE + 4).contains(&c) => {
                    if let Some(t) = w.ui.get_mut::<Tabs>(TABS) {
                        t.show((c - PAGE) as usize);
                    }
                    continue;
                }
                Action::Clicked(GREET) | Action::Submitted(NAME) => {
                    let name =
                        w.ui.get::<TextField>(NAME)
                            .map(|t| t.text())
                            .unwrap_or_default();
                    let name = if name.is_empty() {
                        String::from("stranger")
                    } else {
                        name
                    };
                    // Also printed on the console, for the tests.
                    println!("gallery: hello, {name}");
                    format!("Hello, {name}!")
                }
                Action::Toggled(id, on) => format!(
                    "{} {}",
                    if id == CHECK {
                        "Line numbers"
                    } else {
                        "Notifications"
                    },
                    if on { "on" } else { "off" }
                ),
                Action::Selected(RADIO, i) => {
                    format!("Theme {}", ["light", "dark", "high contrast"][i])
                }
                Action::Selected(COMBO, _) => {
                    let v =
                        w.ui.get::<ComboBox>(COMBO)
                            .map(|c| String::from(c.value()))
                            .unwrap_or_default();
                    format!("Paper: {v}")
                }
                Action::Selected(LIST, i) | Action::Activated(LIST, i) => format!("List row {i}"),
                Action::Selected(TABLE, _) | Action::Activated(TABLE, _) => {
                    format!(
                        "PID {}",
                        w.ui.get::<TableView>(TABLE)
                            .and_then(|t| t.selected_data())
                            .unwrap_or(0)
                    )
                }
                Action::Selected(TREE, _) => {
                    let p = w.ui.get::<TreeView>(TREE).and_then(|t| t.selected_path());
                    format!("Tree path {:?}", p.unwrap_or_default())
                }
                Action::Changed(SLIDER) => {
                    let v = w.ui.get::<Slider>(SLIDER).map_or(0, |s| s.value);
                    if let Some(p) = w.ui.get_mut::<ProgressBar>(PROGRESS) {
                        p.value = Some(v as u32);
                    }
                    format!("Volume {v}%")
                }
                Action::Changed(SPIN) => format!(
                    "Copies: {}",
                    w.ui.get::<SpinBox>(SPIN).map_or(0, |s| s.value)
                ),
                Action::Changed(TEXT) => {
                    let n = w.ui.get::<TextArea>(TEXT).map_or(0, |t| t.text().len());
                    format!("{n} characters")
                }
                Action::ContextMenu(LIST, x, y) => {
                    w.ui.context_menu(
                        LIST_CTX,
                        vec![
                            MenuItem::new("Open", CTX_OPEN),
                            MenuItem::separator(),
                            MenuItem::new("Remove", CTX_REMOVE),
                        ],
                        x,
                        y,
                    );
                    continue;
                }
                Action::Command(CTX_OPEN) => String::from("Open chosen"),
                Action::Command(CTX_REMOVE) => String::from("Remove chosen"),
                Action::Clicked(DIALOG) | Action::Command(SHOW_DIALOG) => {
                    let s = match dialogs::message(
                        &mut d,
                        &mut w,
                        "Save changes?",
                        "The document has unsaved changes. Save them before closing?",
                        &["Discard", "Cancel", "Save"],
                    ) {
                        Some(i) => format!("Dialog answer: {}", ["Discard", "Cancel", "Save"][i]),
                        None => String::from("Dialog closed"),
                    };
                    println!("gallery: {s}");
                    s
                }
                Action::Clicked(ASK) => match dialogs::input(
                    &mut d,
                    &mut w,
                    "Question",
                    "What is your favourite colour?",
                    "blue",
                ) {
                    Some(s) => format!("You said: {s}"),
                    None => String::from("No answer"),
                },
                Action::Command(ABOUT) => {
                    dialogs::message(
                        &mut d,
                        &mut w,
                        "About",
                        "The widget gallery shows the controls of the Rux32 toolkit (crates/ui).",
                        &["OK"],
                    );
                    continue;
                }
                _ => continue,
            };
            if let Some(s) = w.ui.get_mut::<StatusBar>(STATUS) {
                s.left = status;
            }
        }
    }
}
