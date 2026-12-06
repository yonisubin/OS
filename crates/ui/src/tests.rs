extern crate std;

use super::*;
use alloc::vec;
use gfx::Surface;

const NAME: Id = 1;
const OK: Id = 2;
const CHECK: Id = 3;
const LIST: Id = 4;
const COMBO: Id = 5;
const AREA: Id = 6;
const TABLE: Id = 7;
const TABS: Id = 8;
const SLIDER: Id = 9;

fn click(ui: &mut Ui, x: i32, y: i32) {
    ui.handle(Event::Move { x, y, buttons: 0 });
    ui.handle(Event::Down {
        x,
        y,
        button: button::LEFT,
        clicks: 1,
    });
    ui.handle(Event::Up {
        x,
        y,
        button: button::LEFT,
    });
}

fn center(ui: &Ui, id: Id) -> (i32, i32) {
    let r = ui.node(id).unwrap().rect;
    (r.x + r.w / 2, r.y + r.h / 2)
}

fn typ(ui: &mut Ui, s: &str) {
    for c in s.chars() {
        ui.handle(Event::Key {
            code: 0,
            ch: Some(c),
            mods: 0,
        });
    }
}

fn key(ui: &mut Ui, code: u16, mods: u8) {
    ui.handle(Event::Key {
        code,
        ch: None,
        mods,
    });
}

fn form() -> Ui {
    let mut ui = Ui::new(anon(
        column([
            node(NAME, TextField::new("").placeholder("Name")),
            node(CHECK, CheckBox::new("Remember", false)),
            node(COMBO, ComboBox::new(&["Red", "Green", "Blue"], 0)),
            node(SLIDER, Slider::new(0, 10, 5)),
            anon(Spacer).stretch(1),
            anon(row([
                anon(Spacer).stretch(1),
                node(OK, Button::new("OK").primary()),
            ])),
        ])
        .padding(8),
    ));
    ui.resize(300, 260);
    ui
}

#[test]
fn flex_layout_stretches_and_pads() {
    let ui = form();
    let name = ui.node(NAME).unwrap().rect;
    assert_eq!((name.x, name.y, name.w), (8, 8, 284));
    let ok = ui.node(OK).unwrap().rect;
    assert_eq!(ok.right(), 292, "button pushed right by the spacer");
    assert_eq!(
        ok.bottom(),
        252,
        "pushed to the bottom by the stretching spacer"
    );
}

#[test]
fn typing_focus_and_clicks() {
    let mut ui = form();
    let (x, y) = center(&ui, NAME);
    click(&mut ui, x, y);
    assert_eq!(ui.focus(), Some(NAME));
    typ(&mut ui, "Ada");
    key(&mut ui, 28, 0);
    let acts = ui.take_actions();
    assert!(acts.contains(&Action::Changed(NAME)));
    assert!(acts.contains(&Action::Submitted(NAME)));
    assert_eq!(ui.get::<TextField>(NAME).unwrap().text(), "Ada");
    // Tab goes to the check box; Space toggles it.
    key(&mut ui, 15, 0);
    assert_eq!(ui.focus(), Some(CHECK));
    ui.handle(Event::Key {
        code: 57,
        ch: Some(' '),
        mods: 0,
    });
    assert!(ui.get::<CheckBox>(CHECK).unwrap().checked);
    assert_eq!(ui.take_actions(), vec![Action::Toggled(CHECK, true)]);
    // Shift+Tab goes back.
    key(&mut ui, 15, mods::SHIFT);
    assert_eq!(ui.focus(), Some(NAME));
    // Clicking the button.
    let (x, y) = center(&ui, OK);
    click(&mut ui, x, y);
    assert_eq!(ui.take_actions(), vec![Action::Clicked(OK)]);
    // Press inside, release outside: no click.
    ui.handle(Event::Down {
        x,
        y,
        button: button::LEFT,
        clicks: 1,
    });
    ui.handle(Event::Move {
        x: 5,
        y: 5,
        buttons: button::LEFT,
    });
    ui.handle(Event::Up {
        x: 5,
        y: 5,
        button: button::LEFT,
    });
    assert!(ui.take_actions().is_empty());
}

#[test]
fn clipboard_requests_and_paste() {
    let mut ui = form();
    let (x, y) = center(&ui, NAME);
    click(&mut ui, x, y);
    typ(&mut ui, "hello");
    key(&mut ui, 30, mods::CTRL); // select all
    key(&mut ui, 46, mods::CTRL); // copy
    key(&mut ui, 47, mods::CTRL); // paste request
    let acts = ui.take_actions();
    assert!(acts.contains(&Action::Copy("hello".into())));
    assert!(acts.contains(&Action::PasteRequest(NAME)));
    ui.paste(NAME, "bye");
    assert_eq!(ui.get::<TextField>(NAME).unwrap().text(), "bye");
    ui.get_mut::<TextField>(NAME).unwrap().set_text("set");
    assert_eq!(ui.get::<TextField>(NAME).unwrap().text(), "set");
}

#[test]
fn combo_popup_choose_by_mouse_and_keys() {
    let mut ui = form();
    let (x, y) = center(&ui, COMBO);
    click(&mut ui, x, y);
    assert!(ui.popup_open());
    // The pop-up opens below the combo box; items are row_h + 4 tall.
    let r = ui.node(COMBO).unwrap().rect;
    let item_h = ui.theme.row_h + 4;
    let y2 = r.bottom() + 4 + 2 * item_h + item_h / 2;
    ui.handle(Event::Move {
        x,
        y: y2,
        buttons: 0,
    });
    ui.handle(Event::Down {
        x,
        y: y2,
        button: button::LEFT,
        clicks: 1,
    });
    ui.handle(Event::Up {
        x,
        y: y2,
        button: button::LEFT,
    });
    assert!(!ui.popup_open());
    assert_eq!(ui.get::<ComboBox>(COMBO).unwrap().value(), "Blue");
    assert_eq!(ui.take_actions(), vec![Action::Selected(COMBO, 2)]);
    // Keyboard: open, Up, Enter.
    ui.set_focus(Some(COMBO));
    key(&mut ui, 57, 0);
    key(&mut ui, 103, 0);
    key(&mut ui, 28, 0);
    assert_eq!(ui.get::<ComboBox>(COMBO).unwrap().selected, 1);
    // Esc and clicking outside close without choosing.
    key(&mut ui, 57, 0);
    key(&mut ui, 1, 0);
    assert!(!ui.popup_open());
    click(&mut ui, x, y);
    ui.handle(Event::Down {
        x: 1,
        y: 1,
        button: button::LEFT,
        clicks: 1,
    });
    assert!(!ui.popup_open());
    assert_eq!(ui.get::<ComboBox>(COMBO).unwrap().selected, 1);
}

#[test]
fn slider_drag_and_keys() {
    let mut ui = form();
    let r = ui.node(SLIDER).unwrap().rect;
    ui.handle(Event::Down {
        x: r.x + 8,
        y: r.y + 5,
        button: button::LEFT,
        clicks: 1,
    });
    assert_eq!(ui.get::<Slider>(SLIDER).unwrap().value, 0);
    ui.handle(Event::Move {
        x: r.right(),
        y: r.y + 5,
        buttons: button::LEFT,
    });
    assert_eq!(ui.get::<Slider>(SLIDER).unwrap().value, 10);
    ui.handle(Event::Up {
        x: r.right(),
        y: r.y,
        button: button::LEFT,
    });
    key(&mut ui, 105, 0);
    assert_eq!(ui.get::<Slider>(SLIDER).unwrap().value, 9);
}

#[test]
fn shortcuts_and_context_menu_commands() {
    let mut ui = form();
    ui.add_shortcut(31, mods::CTRL, 77);
    ui.set_focus(Some(NAME));
    key(&mut ui, 31, mods::CTRL);
    assert_eq!(ui.take_actions(), vec![Action::Command(77)]);
    ui.context_menu(
        0,
        vec![
            MenuItem::new("Copy", 10),
            MenuItem::separator(),
            MenuItem::new("Paste", 11),
        ],
        50,
        50,
    );
    assert!(ui.popup_open());
    key(&mut ui, 108, 0);
    key(&mut ui, 108, 0);
    key(&mut ui, 28, 0);
    assert_eq!(
        ui.take_actions(),
        vec![Action::Command(11)],
        "the separator is skipped"
    );
}

#[test]
fn list_selection_multi_and_activation() {
    let items = (0..50)
        .map(|i| ListItem::new(&alloc::format!("item {i}")))
        .collect();
    let mut ui = Ui::new(node(LIST, ListView::new(items).multi()));
    ui.resize(200, 220);
    let rh = ui.theme.row_h;
    click(&mut ui, 50, rh * 2 + 3);
    assert_eq!(ui.get::<ListView>(LIST).unwrap().selected, Some(2));
    ui.handle(Event::Down {
        x: 50,
        y: rh * 5 + 3,
        button: button::LEFT,
        clicks: 1,
    });
    let _ = ui.take_actions();
    ui.handle(Event::Up {
        x: 50,
        y: rh * 5 + 3,
        button: button::LEFT,
    });
    // Shift+Down extends from the anchor.
    key(&mut ui, 108, mods::SHIFT);
    assert_eq!(ui.get::<ListView>(LIST).unwrap().selection(), vec![5, 6]);
    // Type-ahead and scrolling into view.
    ui.handle(Event::Key {
        code: 0,
        ch: Some('i'),
        mods: 0,
    });
    key(&mut ui, 107, 0);
    let l = ui.get::<ListView>(LIST).unwrap();
    assert_eq!(l.selected, Some(49));
    key(&mut ui, 28, 0);
    assert!(ui.take_actions().contains(&Action::Activated(LIST, 49)));
    // Double click activates.
    ui.set_time(1000);
    ui.handle(Event::Down {
        x: 50,
        y: 3,
        button: button::LEFT,
        clicks: 1,
    });
    ui.handle(Event::Up {
        x: 50,
        y: 3,
        button: button::LEFT,
    });
    ui.set_time(1100);
    ui.handle(Event::Down {
        x: 50,
        y: 3,
        button: button::LEFT,
        clicks: 1,
    });
    assert!(ui
        .take_actions()
        .iter()
        .any(|a| matches!(a, Action::Activated(LIST, _))));
}

#[test]
fn table_sorts_by_header_and_keeps_selection() {
    let mut t = TableView::new(vec![
        Column::new("Name", 100),
        Column::new("Size", 60).numeric(),
    ]);
    t.set_rows(
        vec![
            vec!["b".into(), "10".into()],
            vec!["a".into(), "9".into()],
            vec!["c".into(), "100".into()],
        ],
        vec![1, 2, 3],
    );
    let mut ui = Ui::new(node(TABLE, t));
    ui.resize(200, 150);
    // Select row 0 ("b"), then sort by Size by clicking its header.
    click(&mut ui, 20, 24 + 5);
    assert_eq!(ui.get::<TableView>(TABLE).unwrap().selected_data(), Some(1));
    click(&mut ui, 130, 10);
    let t = ui.get::<TableView>(TABLE).unwrap();
    let col: alloc::vec::Vec<&str> = t.rows.iter().map(|r| r[1].as_str()).collect();
    assert_eq!(col, ["9", "10", "100"], "numeric sort");
    assert_eq!(t.selected_data(), Some(1), "selection follows the row");
    click(&mut ui, 130, 10);
    let t = ui.get::<TableView>(TABLE).unwrap();
    assert_eq!(t.rows[0][1], "100", "second click sorts descending");
}

#[test]
fn tabs_switch_pages_and_text_area_edits() {
    let tabs = Tabs::new(vec![
        ("One", node(AREA, TextArea::new("first\nsecond"))),
        ("Two", anon(Label::new("page two"))),
    ]);
    let mut ui = Ui::new(node(TABS, tabs));
    ui.resize(300, 200);
    assert!(ui.node(AREA).unwrap().visible);
    click(&mut ui, 80, 15);
    assert_eq!(ui.get::<Tabs>(TABS).unwrap().current(), 1);
    assert!(!ui.node(AREA).unwrap().visible);
    click(&mut ui, 20, 15);
    let r = ui.node(AREA).unwrap().rect;
    // Click at the end of line 2 and type.
    click(&mut ui, r.x + 200, r.y + 2 + 16 + 8);
    typ(&mut ui, "!");
    assert_eq!(ui.get::<TextArea>(AREA).unwrap().text(), "first\nsecond!");
    // Triple click selects the line.
    for _ in 0..3 {
        ui.handle(Event::Down {
            x: r.x + 20,
            y: r.y + 10,
            button: button::LEFT,
            clicks: 1,
        });
        ui.handle(Event::Up {
            x: r.x + 20,
            y: r.y + 10,
            button: button::LEFT,
        });
    }
    assert_eq!(
        ui.get::<TextArea>(AREA).unwrap().buf.selected_text(),
        "first\n"
    );
}

#[test]
fn painting_is_deterministic_and_themed() {
    let render = |theme: Theme| {
        let mut ui = form();
        ui.set_theme(theme);
        let mut s = Surface::new(300, 260, 0);
        let rects = ui.paint(&mut s.canvas());
        assert!(!rects.is_empty());
        assert!(!ui.dirty(), "everything was painted");
        s
    };
    let a = render(Theme::light());
    let b = render(Theme::light());
    assert!(a.pixels == b.pixels);
    let d = render(Theme::dark());
    assert!(a.pixels != d.pixels);
    assert_eq!(a.pixels[0], Theme::light().window);
    assert_eq!(d.pixels[0], Theme::dark().window);
    // The primary button is drawn in the accent colour.
    let mut ui = form();
    let mut s = Surface::new(300, 260, 0);
    ui.paint(&mut s.canvas());
    let (x, y) = center(&ui, OK);
    let p = s.pixels[(y as usize - 8) * 300 + x as usize - 18];
    assert_eq!(p, Theme::light().accent);
}

#[test]
fn damage_is_limited_to_changed_widgets() {
    let mut ui = form();
    let mut s = Surface::new(300, 260, 0);
    ui.paint(&mut s.canvas());
    ui.set_focus(Some(NAME));
    let _ = ui.paint(&mut s.canvas());
    typ(&mut ui, "x");
    let rects = ui.paint(&mut s.canvas());
    let field = ui.node(NAME).unwrap().rect;
    assert!(
        rects.iter().all(|r| r.overlaps(&field.inset(-4))),
        "{rects:?}"
    );
    assert!(rects.iter().map(|r| r.w * r.h).sum::<i32>() < 300 * 260 / 3);
}

#[test]
fn tooltips_after_hovering() {
    let mut ui = Ui::new(anon(column([node(OK, Button::new("Go")).tip("Start it")])));
    ui.resize(200, 100);
    ui.set_time(0);
    let (x, y) = center(&ui, OK);
    ui.handle(Event::Move { x, y, buttons: 0 });
    assert!(ui.wants_tick());
    ui.tick(300);
    assert!(ui.wants_tick());
    ui.tick(900);
    assert!(!ui.wants_tick(), "tooltip shown");
    let mut s = Surface::new(200, 100, 0);
    ui.paint(&mut s.canvas());
    assert!(s.pixels.contains(&Theme::light().tooltip));
}

#[test]
fn splitter_and_scroll_area() {
    let long = (0..100)
        .map(|i| anon(Label::new(&alloc::format!("line {i}"))))
        .collect();
    let scroll = ScrollArea::new(anon(Flex::new(true, long).spacing(0)));
    let mut ui = Ui::new(anon(Splitter::new(
        false,
        node(1, Label::new("left")),
        node(2, scroll),
        80,
    )));
    ui.resize(300, 200);
    assert_eq!(ui.node(1).unwrap().rect.w, 80);
    ui.handle(Event::Wheel {
        x: 200,
        y: 100,
        delta: -2,
    });
    let sa = ui.get::<ScrollArea>(2).unwrap();
    assert!(sa.y > 0);
    // Drag the divider.
    ui.handle(Event::Move {
        x: 82,
        y: 50,
        buttons: 0,
    });
    assert_eq!(ui.cursor(), cursor::RESIZE_H);
    ui.handle(Event::Down {
        x: 82,
        y: 50,
        button: button::LEFT,
        clicks: 1,
    });
    ui.handle(Event::Move {
        x: 152,
        y: 50,
        buttons: button::LEFT,
    });
    ui.handle(Event::Up {
        x: 152,
        y: 50,
        button: button::LEFT,
    });
    assert_eq!(ui.node(1).unwrap().rect.w, 150);
}

#[test]
fn mouse_selection_middle_click_and_drops() {
    let mut ui = form();
    let r = ui.node(NAME).unwrap().rect;
    let (cx, cy) = center(&ui, NAME);
    click(&mut ui, cx, cy);
    typ(&mut ui, "hello world");
    ui.take_actions();
    // Drag across the text: the selection becomes the primary selection.
    ui.set_time(10_000);
    ui.handle(Event::Move {
        x: r.x + 7,
        y: cy,
        buttons: 0,
    });
    ui.handle(Event::Down {
        x: r.x + 7,
        y: cy,
        button: button::LEFT,
        clicks: 1,
    });
    ui.handle(Event::Move {
        x: r.right() - 4,
        y: cy,
        buttons: button::LEFT,
    });
    ui.handle(Event::Up {
        x: r.right() - 4,
        y: cy,
        button: button::LEFT,
    });
    let acts = ui.take_actions();
    assert!(
        acts.contains(&Action::Selection(String::from("hello world"))),
        "{acts:?}"
    );
    // Middle click asks for the primary selection.
    ui.set_time(20_000);
    ui.handle(Event::Down {
        x: r.x + 7,
        y: cy,
        button: button::MIDDLE,
        clicks: 1,
    });
    ui.handle(Event::Up {
        x: r.x + 7,
        y: cy,
        button: button::MIDDLE,
    });
    assert!(ui.take_actions().contains(&Action::PastePrimary(NAME)));
    ui.paste(NAME, ">");
    assert_eq!(ui.get::<TextField>(NAME).unwrap().text(), ">hello world");
    // Dropped text goes into the field under the pointer.
    ui.drop_at(r.right() - 4, cy, mime::TEXT, b"!");
    assert_eq!(ui.get::<TextField>(NAME).unwrap().text(), ">hello world!");
    // Dropped files become their paths.
    ui.get_mut::<TextField>(NAME).unwrap().set_text("");
    ui.drop_at(cx, cy, mime::URI_LIST, b"file:///a\r\nfile:///b c\r\n");
    assert_eq!(ui.get::<TextField>(NAME).unwrap().text(), "/a /b c");
    // Elsewhere the program gets the data.
    ui.take_actions();
    let (bx, by) = center(&ui, OK);
    ui.drop_at(bx, by, mime::URI_LIST, b"file:///x\r\n");
    assert_eq!(
        ui.take_actions(),
        vec![Action::Dropped(
            OK,
            String::from(mime::URI_LIST),
            b"file:///x\r\n".to_vec()
        )]
    );
}

#[test]
fn list_rows_start_drags() {
    let items = ["a", "b", "c"].iter().map(|s| ListItem::new(s)).collect();
    let mut ui = Ui::new(node(LIST, ListView::new(items).multi().draggable()));
    ui.resize(200, 120);
    let r = ui.node(LIST).unwrap().rect;
    let y = r.y + 30; // second row
    ui.handle(Event::Down {
        x: r.x + 20,
        y,
        button: button::LEFT,
        clicks: 1,
    });
    ui.handle(Event::Move {
        x: r.x + 22,
        y: y + 2,
        buttons: button::LEFT,
    });
    assert!(!ui.take_actions().contains(&Action::DragStart(LIST)));
    ui.handle(Event::Move {
        x: r.x + 60,
        y: y + 30,
        buttons: button::LEFT,
    });
    ui.handle(Event::Up {
        x: r.x + 60,
        y: y + 30,
        button: button::LEFT,
    });
    let acts = ui.take_actions();
    assert!(acts.contains(&Action::DragStart(LIST)), "{acts:?}");
    assert_eq!(ui.get::<ListView>(LIST).unwrap().selection(), vec![1]);
}

#[test]
fn icon_view_grid_selection_and_rubber_band() {
    const ICONS: Id = 20;
    let items = (0..10)
        .map(|i| ListItem::new(&std::format!("file {i}")))
        .collect();
    let mut ui = Ui::new(node(ICONS, IconView::new(items).multi()));
    ui.resize(4 + 3 * 92 + 12 + 4, 400);
    let v = |ui: &Ui| ui.get::<IconView>(ICONS).unwrap().selection();
    // Three columns: item 4 is in the second row, second column.
    let c4 = ui.get::<IconView>(ICONS).unwrap().cell(4);
    click(&mut ui, c4.x + 40, c4.y + 30);
    assert_eq!(v(&ui), vec![4]);
    assert!(ui.take_actions().contains(&Action::Selected(ICONS, 4)));
    // Ctrl+click adds; arrows move in two dimensions.
    let c0 = ui.get::<IconView>(ICONS).unwrap().cell(0);
    ui.set_mods(mods::CTRL);
    click(&mut ui, c0.x + 40, c0.y + 30);
    ui.set_mods(0);
    assert_eq!(v(&ui), vec![0, 4]);
    key(&mut ui, 108, 0); // down: 0 -> 3
    assert_eq!(v(&ui), vec![3]);
    key(&mut ui, 106, 0); // right: 3 -> 4
    assert_eq!(v(&ui), vec![4]);
    // Rubber band over the first row selects items 0..3.
    let (x0, y0) = (c0.x + 2, c0.y + 2);
    let r = ui.node(ICONS).unwrap().rect;
    let x1 = r.x + 4 + 3 * 92 - 4;
    // Start in empty space below the last row.
    let last = ui.get::<IconView>(ICONS).unwrap().cell(9);
    let ey = last.bottom() + 10;
    ui.handle(Event::Move {
        x: x0,
        y: ey,
        buttons: 0,
    });
    ui.handle(Event::Down {
        x: x0,
        y: ey,
        button: button::LEFT,
        clicks: 1,
    });
    assert!(v(&ui).is_empty());
    ui.handle(Event::Move {
        x: x1,
        y: y0 + 84 + 50,
        buttons: 1,
    });
    ui.handle(Event::Up {
        x: x1,
        y: y0 + 84 + 50,
        button: button::LEFT,
    });
    // Rows 1..3 (items 3..9) are under the band; row 0 is above it.
    assert_eq!(v(&ui), vec![3, 4, 5, 6, 7, 8, 9]);
    // Double click activates.
    let _ = ui.take_actions();
    click(&mut ui, c0.x + 40, c0.y + 30);
    click(&mut ui, c0.x + 40, c0.y + 30);
    assert!(ui.take_actions().contains(&Action::Activated(ICONS, 0)));
}
