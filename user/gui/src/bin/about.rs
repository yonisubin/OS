//! about: information about Rux32 and this machine.
#![no_std]
#![no_main]

extern crate alloc;

use gui::apps::{icon_surface, set_window_icon, Icon};
use gui::uiwin::UiWindow;
use gui::{flags, Display};
use ui::{anon, column, node, row, Action, Button, Grid, ImageView, Label, Separator, Spacer, Ui};
use ulib::prelude::*;

const CLOSE: u32 = 1;

fn info() -> Vec<(&'static str, String)> {
    let mut v = Vec::new();
    if let Ok(u) = sys::uname() {
        let s = |b: &[u8]| {
            String::from_utf8_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())])
                .into_owned()
        };
        v.push(("System", format!("{} {}", s(&u.sysname), s(&u.release))));
        v.push(("Machine", s(&u.machine)));
    }
    if let Ok(i) = sys::sysinfo() {
        let mb = |x: u32| (x as u64 * i.mem_unit as u64) >> 20;
        v.push((
            "Memory",
            format!("{} MiB free of {} MiB", mb(i.freeram), mb(i.totalram)),
        ));
        v.push((
            "Uptime",
            format!(
                "{}:{:02}:{:02}",
                i.uptime / 3600,
                i.uptime / 60 % 60,
                i.uptime % 60
            ),
        ));
        v.push(("Processes", format!("{}", i.procs)));
    }
    if let Ok(fb) = ulib::fb::Framebuffer::open() {
        v.push(("Display", format!("{}x{}, 32-bit", fb.width(), fb.height())));
    }
    v
}

#[no_mangle]
pub fn main() -> i32 {
    let Ok(mut d) = Display::connect() else {
        eprintln!("about: no window server");
        return 1;
    };
    let mut cells = Vec::new();
    for (k, v) in info() {
        cells.push(anon(Label::new(k).bold()));
        cells.push(anon(Label::new(&v)));
    }
    let root = column([
        anon(
            row([
                anon(ImageView::new(Some(icon_surface(Icon::About, 48)))),
                anon(
                    column([
                        anon(Label::new("Rux32").heading()),
                        anon(Label::new("A UNIX-like OS for 32-bit RISC-V, in Rust").muted()),
                    ])
                    .spacing(4),
                ),
            ])
            .spacing(16),
        ),
        anon(Separator::horizontal()),
        anon(Grid::new(2, cells)),
        anon(Spacer).stretch(1),
        anon(row([
            anon(Spacer).stretch(1),
            node(CLOSE, Button::new("Close").primary()),
        ])),
    ])
    .spacing(12)
    .padding(20);
    let mut ui = Ui::new(anon(root));
    ui.set_focus(Some(CLOSE));
    ui.add_shortcut(abi::input::key::ESC, 0, CLOSE);
    let Ok(mut w) = UiWindow::new(&mut d, "About Rux32", 400, 0, flags::DECORATED, ui) else {
        return 1;
    };
    set_window_icon(&w.win, Icon::About);
    gui::uiwin::run(&mut d, &mut w, |_, a| {
        !matches!(a, Action::Clicked(CLOSE) | Action::Command(CLOSE))
    });
    0
}
