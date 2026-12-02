//! The installed graphical applications and their icons.

use gfx::font::{MONO, SANS_BOLD};
use gfx::{rgb, Canvas, Rect};

pub struct App {
    pub name: &'static str,
    pub path: &'static str,
    pub icon: Icon,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Terminal,
    Files,
    Editor,
    Monitor,
    Viewer,
    Life,
    About,
    Gallery,
}

pub const APPS: &[App] = &[
    App {
        name: "Terminal",
        path: "/bin/term",
        icon: Icon::Terminal,
    },
    App {
        name: "Files",
        path: "/bin/files",
        icon: Icon::Files,
    },
    App {
        name: "Text Editor",
        path: "/bin/textpad",
        icon: Icon::Editor,
    },
    App {
        name: "System Monitor",
        path: "/bin/sysmon",
        icon: Icon::Monitor,
    },
    App {
        name: "Image Viewer",
        path: "/bin/imgview",
        icon: Icon::Viewer,
    },
    App {
        name: "Life",
        path: "/bin/life",
        icon: Icon::Life,
    },
    App {
        name: "Widget Gallery",
        path: "/bin/gallery",
        icon: Icon::Gallery,
    },
    App {
        name: "About Rux32",
        path: "/bin/about",
        icon: Icon::About,
    },
];

/// The applications present on this system.
pub fn installed() -> alloc::vec::Vec<&'static App> {
    APPS.iter().filter(|a| ulib::fs::exists(a.path)).collect()
}

/// Draws an icon filling `r` (best at 24–48 px squares).
pub fn draw_icon(c: &mut Canvas, icon: Icon, r: Rect) {
    let s = r.w.min(r.h);
    let r = Rect::new(r.x, r.y, s, s);
    let rad = (s / 5).max(2);
    let u = |v: i32| v * s / 48; // design grid of 48
    match icon {
        Icon::Terminal => {
            c.fill_round_rect(r, rad, rgb(0x1f, 0x29, 0x37));
            c.fill_rect(
                Rect::new(r.x, r.y + u(4), s, u(4)).inset(0),
                rgb(0x37, 0x41, 0x51),
            );
            c.text(
                MONO,
                r.x + u(8),
                r.y + s / 2 - 6,
                ">_",
                rgb(0x6e, 0xe7, 0x9a),
            );
        }
        Icon::Files => {
            c.fill_round_rect(
                Rect::new(r.x + u(4), r.y + u(8), u(18), u(10)),
                u(3),
                rgb(0xe0, 0xa1, 0x1b),
            );
            c.fill_round_rect(
                Rect::new(r.x + u(4), r.y + u(13), u(40), u(29)),
                u(4),
                rgb(0xf5, 0xbd, 0x2e),
            );
            c.fill_rect(
                Rect::new(r.x + u(4), r.y + u(18), u(40), u(2)),
                rgb(0xe0, 0xa1, 0x1b),
            );
        }
        Icon::Editor => {
            c.fill_round_rect(
                Rect::new(r.x + u(9), r.y + u(4), u(30), u(40)),
                u(3),
                rgb(0xff, 0xff, 0xff),
            );
            c.stroke_rect(
                Rect::new(r.x + u(9), r.y + u(4), u(30), u(40)),
                rgb(0xb8, 0xc0, 0xcc),
            );
            for i in 0..5 {
                let w = if i == 4 { u(12) } else { u(20) };
                c.fill_rect(
                    Rect::new(r.x + u(14), r.y + u(12) + i * u(6), w, u(2).max(1)),
                    rgb(0x60, 0x7d, 0xb8),
                );
            }
        }
        Icon::Monitor => {
            c.fill_round_rect(r, rad, rgb(0x0f, 0x3d, 0x2e));
            let bars = [14, 24, 18, 32, 26];
            for (i, h) in bars.iter().enumerate() {
                let bx = r.x + u(7) + i as i32 * u(7);
                c.fill_rect(
                    Rect::new(bx, r.y + u(42) - u(*h), u(5), u(*h)),
                    rgb(0x34, 0xd3, 0x99),
                );
            }
        }
        Icon::Viewer => {
            c.fill_round_rect(r, rad, rgb(0x7d, 0xc4, 0xf5));
            c.fill_round_rect(
                Rect::new(r.x + u(30), r.y + u(8), u(10), u(10)),
                u(5),
                rgb(0xfd, 0xe0, 0x47),
            );
            for i in 0..u(20) {
                c.fill_rect(
                    Rect::new(r.x + u(4) + i, r.y + u(40) - i, u(40) - 2 * i, 1),
                    rgb(0x2f, 0x85, 0x5a),
                );
            }
            c.fill_rect(
                Rect::new(r.x + u(2), r.y + u(40), u(44), u(4)),
                rgb(0x2f, 0x85, 0x5a),
            );
        }
        Icon::Life => {
            c.fill_round_rect(r, rad, rgb(0x31, 0x2e, 0x81));
            let cells = [(1, 0), (2, 1), (0, 2), (1, 2), (2, 2)];
            for (cx, cy) in cells {
                c.fill_round_rect(
                    Rect::new(
                        r.x + u(10) + cx * u(10),
                        r.y + u(10) + cy * u(10),
                        u(8),
                        u(8),
                    ),
                    u(2),
                    rgb(0xa5, 0xb4, 0xfc),
                );
            }
        }
        Icon::About => {
            c.fill_round_rect(r, s / 2, rgb(0x25, 0x63, 0xeb));
            c.text_centered(SANS_BOLD, r, "i", rgb(0xff, 0xff, 0xff));
        }
        Icon::Gallery => {
            c.fill_round_rect(r, rad, rgb(0x6d, 0x28, 0xd9));
            // A switch, a slider and a button.
            let white = rgb(0xff, 0xff, 0xff);
            c.fill_round_rect(
                Rect::new(r.x + u(8), r.y + u(9), u(18), u(10)),
                u(5),
                rgb(0x34, 0xd3, 0x99),
            );
            c.fill_round_rect(Rect::new(r.x + u(17), r.y + u(10), u(8), u(8)), u(4), white);
            c.fill_rect(
                Rect::new(r.x + u(8), r.y + u(25), u(32), u(2).max(1)),
                rgb(0xc4, 0xb5, 0xfd),
            );
            c.fill_round_rect(Rect::new(r.x + u(24), r.y + u(22), u(8), u(8)), u(4), white);
            c.fill_round_rect(
                Rect::new(r.x + u(8), r.y + u(33), u(32), u(9)),
                u(3),
                rgb(0xa7, 0x8b, 0xfa),
            );
        }
    }
}

/// An icon as an ARGB image of `size`² pixels (window icons, image views).
pub fn icon_surface(icon: Icon, size: u32) -> gfx::Surface {
    // Drawing on black and on white gives each pixel's coverage: a pixel
    // covered with alpha `a` differs by `255 - a` between the two.
    let r = Rect::new(0, 0, size as i32, size as i32);
    let mut black = gfx::Surface::new(size, size, 0);
    draw_icon(&mut black.canvas(), icon, r);
    let mut white = gfx::Surface::new(size, size, 0x00ff_ffff);
    draw_icon(&mut white.canvas(), icon, r);
    for (b, w) in black.pixels.iter_mut().zip(&white.pixels) {
        let ch = |c: u32, sh: u32| (c >> sh) & 0xff;
        let diff = (0..3)
            .map(|i| ch(*w, i * 8) - ch(*b, i * 8).min(ch(*w, i * 8)))
            .max()
            .unwrap_or(0);
        let a = 255 - diff.min(255);
        if a == 0 {
            *b = 0;
            continue;
        }
        // Un-premultiply the colour drawn over black.
        let un = |sh: u32| (ch(*b, sh) * 255 / a).min(255);
        *b = a << 24 | un(16) << 16 | un(8) << 8 | un(0);
    }
    black
}

/// Sets a window's icon to one of the application icons.
pub fn set_window_icon(w: &crate::Window, icon: Icon) {
    let s = icon_surface(icon, wsproto::ICON_MAX);
    w.set_icon(wsproto::ICON_MAX, &s.pixels);
}
