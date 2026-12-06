//! session: lock the screen, log out, restart or shut down.
//!
//!   session                 asks which, in a dialog
//!   session lock|logout|restart|shutdown
//!
//! Locking (also Super+L) asks for the session user's password to get
//! back in. Logging out ends the window server and every program in the
//! session; init then starts a new one.
#![no_std]
#![no_main]

extern crate alloc;

use gui::apps::{set_window_icon, Icon};
use gui::uiwin::UiWindow;
use gui::{flags, Display, Msg};
use ui::{anon, column, node, row, Action, Button, Label, Spacer, Ui};
use ulib::prelude::*;

const LOCK: u32 = 1;
const LOGOUT: u32 = 2;
const RESTART: u32 = 3;
const SHUTDOWN: u32 = 4;
const CANCEL: u32 = 5;

fn act(d: &mut Display, what: &str) -> i32 {
    match what {
        "lock" => {
            let _ = d.send(&Msg::Lock);
            0
        }
        "logout" => {
            let _ = d.send(&Msg::Logout);
            0
        }
        "restart" | "reboot" => {
            let _ = d.send(&Msg::Logout);
            ulib::process::run("reboot", &["reboot"]).map_or(1, |c| c)
        }
        "shutdown" | "poweroff" => {
            let _ = d.send(&Msg::Logout);
            ulib::process::run("poweroff", &["poweroff"]).map_or(1, |c| c)
        }
        _ => {
            eprintln!("usage: session [lock|logout|restart|shutdown]");
            2
        }
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let Ok(mut d) = Display::connect() else {
        eprintln!("session: no window server");
        return 1;
    };
    if let Some(what) = env::args().get(1) {
        return act(&mut d, what);
    }
    let mut title = Label::new("End the session?");
    title.font = gfx::font::SANS_BOLD;
    let root = column([
        anon(title),
        anon(Label::new("Unsaved work in open windows will be lost.")),
        anon(
            row([
                node(LOCK, Button::new("Lock")),
                node(LOGOUT, Button::new("Log Out")),
                node(RESTART, Button::new("Restart")),
                node(SHUTDOWN, Button::new("Shut Down").primary()),
            ])
            .spacing(8),
        ),
        anon(row([anon(Spacer), node(CANCEL, Button::new("Cancel"))])),
    ])
    .spacing(12)
    .padding(16);
    let mut ui = Ui::new(anon(root));
    ui.add_shortcut(abi::input::key::ESC, 0, CANCEL);
    ui.set_focus(Some(CANCEL));
    let Ok(mut w) = UiWindow::new(&mut d, "Session", 0, 0, flags::DECORATED, ui) else {
        return 1;
    };
    set_window_icon(&w.win, Icon::Settings);
    println!("session: ready");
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
            let what = match a {
                Action::Clicked(LOCK) => "lock",
                Action::Clicked(LOGOUT) => "logout",
                Action::Clicked(RESTART) => "restart",
                Action::Clicked(SHUTDOWN) => "shutdown",
                Action::Clicked(CANCEL) | Action::Command(CANCEL) => return 0,
                _ => continue,
            };
            return act(&mut d, what);
        }
    }
}
