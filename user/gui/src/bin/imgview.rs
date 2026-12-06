//! imgview: shows PPM, PGM and BMP images, scaled to fit the window.
//!
//!   imgview [file]   (without a file: a generated test picture)
//!
//! Ctrl+O opens another picture through the file chooser.
#![no_std]
#![no_main]

extern crate alloc;

use abi::input::key;
use gfx::{rgb, Rect, Surface};
use gui::apps::{set_window_icon, Icon};
use gui::uiwin::UiWindow;
use gui::{flags, Display, Msg};
use ui::{anon, column, node, toolbar, Action, Button, ImageView, StatusBar, Ui};
use ulib::prelude::*;

/// A colourful generated picture for when no file is given.
fn sample() -> Surface {
    let (w, h) = (320u32, 200u32);
    let mut s = Surface::new(w, h, 0);
    for y in 0..h {
        for x in 0..w {
            let r = (x * 255 / w) as u8;
            let g = (y * 255 / h) as u8;
            let b = (255 - (x + y) * 255 / (w + h)) as u8;
            s.pixels[(y * w + x) as usize] = gfx::argb(255, r, g, b);
        }
    }
    let mut c = s.canvas();
    c.fill_round_rect(Rect::new(110, 70, 100, 60), 12, rgb(0xff, 0xff, 0xff));
    c.text_centered(
        gfx::font::SANS_LARGE,
        Rect::new(110, 70, 100, 60),
        "Rux32",
        rgb(0x25, 0x63, 0xeb),
    );
    s
}

const FIT: u32 = 1;
const ACTUAL: u32 = 2;
const ZOOM_IN: u32 = 3;
const ZOOM_OUT: u32 = 4;
const IMAGE: u32 = 10;
const STATUS: u32 = 11;
const OPEN: u32 = 5;
/// The O key (Ctrl+O opens a file).
const KEY_O: u16 = 24;

const STEPS: [u32; 9] = [10, 25, 50, 75, 100, 150, 200, 300, 400];

/// The zoom actually shown for `zoom` (None = fit) in an area.
fn shown(zoom: Option<u32>, img: &Surface, area: Rect) -> u32 {
    zoom.unwrap_or_else(|| {
        ((area.w * 100 / img.width.max(1) as i32).min(area.h * 100 / img.height.max(1) as i32))
            .clamp(1, 100) as u32
    })
}

fn update_status(ui: &mut Ui, label: &str, w: u32, h: u32) {
    let (zoom, area) = match ui.node(IMAGE) {
        Some(n) => (
            n.widget
                .as_ref()
                .as_any()
                .downcast_ref::<ImageView>()
                .and_then(|v| v.zoom),
            n.rect,
        ),
        None => return,
    };
    let pct = match ui.get::<ImageView>(IMAGE).and_then(|v| v.image.as_ref()) {
        Some(img) => shown(zoom, img, area),
        None => 100,
    };
    let fit = if zoom.is_none() { " (fit)" } else { "" };
    if let Some(s) = ui.get_mut::<StatusBar>(STATUS) {
        s.left = format!("{label}   {w}x{h}   {pct}%{fit}");
    }
}

/// Loads `p` into the window, or puts the error in the status line.
fn show_file(win: &mut UiWindow, p: &str, label: &mut String, iw: &mut u32, ih: &mut u32) {
    match fs::read(p)
        .map_err(|e| format!("{e}"))
        .and_then(|b| gfx::image::decode(&b))
    {
        Ok(img) => {
            (*iw, *ih) = (img.width, img.height);
            *label = String::from(fs::basename(p));
            win.win.set_title(&format!("{label} — Image Viewer"));
            if let Some(v) = win.ui.get_mut::<ImageView>(IMAGE) {
                v.image = Some(img);
                v.zoom = None;
            }
            gui::assoc::add_recent(p);
        }
        Err(e) => *label = format!("{p}: {e}"),
    }
    update_status(&mut win.ui, label, *iw, *ih);
}

#[no_mangle]
pub fn main() -> i32 {
    let Ok(mut d) = Display::connect() else {
        eprintln!("imgview: no window server");
        return 1;
    };
    let path = env::args().get(1).cloned();
    let (img, label) = match &path {
        Some(p) => match fs::read(p)
            .map_err(|e| format!("{e}"))
            .and_then(|b| gfx::image::decode(&b))
        {
            Ok(i) => (i, String::from(fs::basename(p))),
            Err(e) => {
                eprintln!("imgview: {p}: {e}");
                (sample(), format!("{p}: {e}"))
            }
        },
        None => (sample(), String::from("sample picture")),
    };
    let (mut iw, mut ih) = (img.width, img.height);
    let mut label = label;
    let mut view = ImageView::new(Some(img));
    view.background = Some(rgb(0x2a, 0x2f, 0x37));
    let root = column([
        anon(toolbar(vec![
            node(OPEN, Button::new("Open…").flat().command(OPEN)).tip("Open a picture (Ctrl+O)"),
            node(FIT, Button::new("Fit").flat().command(FIT)).tip("Fit to window (F)"),
            node(ACTUAL, Button::new("100%").flat().command(ACTUAL)).tip("Actual size (1)"),
            node(ZOOM_OUT, Button::new("−").flat().command(ZOOM_OUT)).tip("Zoom out (-)"),
            node(ZOOM_IN, Button::new("+").flat().command(ZOOM_IN)).tip("Zoom in (+)"),
        ])),
        node(IMAGE, view).stretch(1),
        node(STATUS, StatusBar::new("")),
    ]);
    let mut ui = Ui::new(anon(root));
    ui.add_shortcut(33, 0, FIT); // F
    ui.add_shortcut(KEY_O, ui::mods::CTRL, OPEN);
    ui.add_shortcut(key::N1, 0, ACTUAL);
    ui.add_shortcut(key::EQUAL, 0, ZOOM_IN);
    ui.add_shortcut(key::EQUAL, ui::mods::SHIFT, ZOOM_IN);
    ui.add_shortcut(key::MINUS, 0, ZOOM_OUT);
    let maxw = d.width - 80;
    let maxh = d.height - 140;
    let w = iw.clamp(280, maxw);
    let h = (ih + 64).clamp(180, maxh);
    let title = format!("{} — Image Viewer", label);
    let Ok(mut win) = UiWindow::new(
        &mut d,
        &title,
        w,
        h,
        flags::DECORATED | flags::RESIZABLE,
        ui,
    ) else {
        return 1;
    };
    set_window_icon(&win.win, Icon::Viewer);
    win.win.set_size_limits(240, 160, 0, 0);
    update_status(&mut win.ui, &label, iw, ih);
    let mut last = (0, 0);
    loop {
        // Keep the status line in step with the window size.
        let size = (win.win.width, win.win.height);
        if size != last {
            last = size;
            update_status(&mut win.ui, &label, iw, ih);
        }
        win.render();
        d.wait(&[], win.timeout());
        if d.closed() {
            return 0;
        }
        while let Some(m) = d.next_event() {
            if let Msg::Key {
                code: key::ESC,
                state: 1,
                ..
            } = m
            {
                return 0;
            }
            win.handle(&m);
        }
        win.tick();
        if win.close_requested {
            return 0;
        }
        for a in win.take_actions() {
            let cmd = match a {
                Action::Dropped(_, m, data) if m == gui::mime::URI_LIST => {
                    // Show the first dropped file.
                    let paths = wsproto::parse_uri_list(&String::from_utf8_lossy(&data));
                    let Some(p) = paths.first() else { continue };
                    show_file(&mut win, p, &mut label, &mut iw, &mut ih);
                    continue;
                }
                Action::Clicked(OPEN) | Action::Command(OPEN) => {
                    let start = path
                        .as_deref()
                        .map(String::from)
                        .unwrap_or_else(|| String::from(env::var("HOME").unwrap_or("/")));
                    if let Some(p) = gui::filechooser::open_file(
                        &mut d,
                        &mut win,
                        "Open Picture",
                        &start,
                        &[("Pictures", &["ppm", "pgm", "bmp", "png"])],
                    ) {
                        show_file(&mut win, &p, &mut label, &mut iw, &mut ih);
                    }
                    continue;
                }
                Action::Clicked(c) | Action::Command(c) => c,
                _ => continue,
            };
            let area = win.ui.node(IMAGE).map_or(Rect::new(0, 0, 1, 1), |n| n.rect);
            let Some(v) = win.ui.get_mut::<ImageView>(IMAGE) else {
                continue;
            };
            let cur = v.image.as_ref().map_or(100, |i| shown(v.zoom, i, area));
            v.zoom = match cmd {
                FIT => None,
                ACTUAL => Some(100),
                ZOOM_IN => Some(STEPS.iter().copied().find(|&z| z > cur).unwrap_or(400)),
                ZOOM_OUT => Some(STEPS.iter().rev().copied().find(|&z| z < cur).unwrap_or(10)),
                _ => v.zoom,
            };
            update_status(&mut win.ui, &label, iw, ih);
        }
    }
}
