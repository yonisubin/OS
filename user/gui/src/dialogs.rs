//! Standard modal dialogs, run in a nested event loop. The owner window
//! keeps being redrawn while the dialog is open; wsd blocks its input.

use crate::uiwin::UiWindow;
use crate::{flags, Display};
use alloc::string::String;
use alloc::vec::Vec;
use ui::{anon, column, node, Action, Button, Label, Spacer, TextField, Ui};

const BUTTON_BASE: u32 = 100;
const INPUT: u32 = 2;

/// Runs `dlg` until it is closed or `done` returns `Some`.
fn run_modal<T>(
    d: &mut Display,
    owner: &mut UiWindow,
    dlg: &mut UiWindow,
    mut done: impl FnMut(&mut UiWindow, Action) -> Option<T>,
) -> Option<T> {
    loop {
        dlg.render();
        owner.render();
        let t = match (dlg.timeout(), owner.timeout()) {
            (a, b) if a < 0 => b,
            (a, b) if b < 0 => a,
            (a, b) => a.min(b),
        };
        d.wait(&[], t);
        if d.closed() {
            return None;
        }
        while let Some(m) = d.next_event() {
            if !dlg.handle(&m) {
                owner.handle(&m);
            }
        }
        dlg.tick();
        if dlg.close_requested {
            return None;
        }
        for a in dlg.take_actions() {
            if let Some(r) = done(dlg, a) {
                return Some(r);
            }
        }
        // The owner's own actions wait until the dialog is gone.
    }
}

fn button_row(buttons: &[&str]) -> ui::Node {
    let mut items: Vec<ui::Node> = alloc::vec![anon(Spacer).stretch(1)];
    for (i, b) in buttons.iter().enumerate() {
        let mut btn = Button::new(b);
        if i == buttons.len() - 1 {
            btn = btn.primary();
        }
        items.push(node(BUTTON_BASE + i as u32, btn).min_size(80, 0));
    }
    anon(ui::Flex::new(false, items).spacing(8))
}

/// Shows a message with buttons; returns the index of the button pressed
/// (the last one is the default), or None if the dialog was closed.
pub fn message(
    d: &mut Display,
    owner: &mut UiWindow,
    title: &str,
    text: &str,
    buttons: &[&str],
) -> Option<usize> {
    let root = column([
        anon(Label::new(text).wrapped()).stretch(1),
        button_row(buttons),
    ])
    .spacing(16)
    .padding(16);
    let mut ui = Ui::new(anon(root));
    let default = BUTTON_BASE + buttons.len().saturating_sub(1) as u32;
    ui.set_focus(Some(default));
    ui.add_shortcut(abi::input::key::ESC, 0, BUTTON_BASE + 999);
    let mut dlg = UiWindow::with_parent(
        d,
        title,
        360,
        0,
        flags::DECORATED | flags::MODAL,
        owner.id(),
        ui,
    )
    .ok()?;
    let r = run_modal(d, owner, &mut dlg, |_, a| match a {
        Action::Clicked(id) if id >= BUTTON_BASE => Some(Some((id - BUTTON_BASE) as usize)),
        Action::Command(c) if c == BUTTON_BASE + 999 => Some(None),
        _ => None,
    });
    r.flatten()
}

/// Asks for a line of text; returns it, or None if cancelled.
pub fn input(
    d: &mut Display,
    owner: &mut UiWindow,
    title: &str,
    prompt: &str,
    initial: &str,
) -> Option<String> {
    ask(d, owner, title, prompt, TextField::new(initial))
}

/// Asks for a password (the text is hidden); None if cancelled.
pub fn password(
    d: &mut Display,
    owner: &mut UiWindow,
    title: &str,
    prompt: &str,
) -> Option<String> {
    ask(d, owner, title, prompt, TextField::new("").password())
}

fn ask(
    d: &mut Display,
    owner: &mut UiWindow,
    title: &str,
    prompt: &str,
    field: TextField,
) -> Option<String> {
    let root = column([
        anon(Label::new(prompt)),
        node(INPUT, field),
        button_row(&["Cancel", "OK"]),
    ])
    .spacing(10)
    .padding(16);
    let mut ui = Ui::new(anon(root));
    ui.set_focus(Some(INPUT));
    ui.add_shortcut(abi::input::key::ESC, 0, BUTTON_BASE + 999);
    let mut dlg = UiWindow::with_parent(
        d,
        title,
        360,
        0,
        flags::DECORATED | flags::MODAL,
        owner.id(),
        ui,
    )
    .ok()?;
    let r = run_modal(d, owner, &mut dlg, |w, a| match a {
        Action::Submitted(INPUT) | Action::Clicked(101) => Some(Some(
            w.ui.get::<TextField>(INPUT)
                .map(|t| t.text())
                .unwrap_or_default(),
        )),
        Action::Clicked(100) => Some(None),
        Action::Command(c) if c == BUTTON_BASE + 999 => Some(None),
        _ => None,
    });
    r.flatten()
}
