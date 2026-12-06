//! Window decoration colours, derived from the desktop settings (theme and
//! accent colour), for the window server.

use gfx::{rgb, Color};
use ui::config::{mix, Appearance};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Deco {
    pub active_top: Color,
    pub active_bottom: Color,
    pub inactive_top: Color,
    pub inactive_bottom: Color,
    pub text_active: Color,
    pub text_inactive: Color,
    pub border: Color,
    pub border_focused: Color,
    /// Background of a hovered title button (not Close).
    pub button_hot: Color,
    pub window_bg: Color,
}

impl Deco {
    pub fn from_appearance(a: &Appearance) -> Deco {
        let t = a.theme();
        let white = rgb(0xff, 0xff, 0xff);
        let black = rgb(0, 0, 0);
        if t.name == "contrast" {
            return Deco {
                active_top: black,
                active_bottom: black,
                inactive_top: black,
                inactive_bottom: black,
                text_active: t.accent,
                text_inactive: white,
                border: white,
                border_focused: t.accent,
                button_hot: rgb(0x40, 0x40, 0x40),
                window_bg: black,
            };
        }
        let (inactive_top, inactive_bottom, text_inactive) = if t.dark {
            (
                rgb(0x3a, 0x40, 0x49),
                rgb(0x30, 0x35, 0x3d),
                rgb(0xb8, 0xbe, 0xc6),
            )
        } else {
            (
                rgb(0xd5, 0xda, 0xe1),
                rgb(0xc3, 0xc9, 0xd2),
                rgb(0x3a, 0x40, 0x48),
            )
        };
        Deco {
            active_top: mix(t.accent, white, 25),
            active_bottom: mix(t.accent, black, 30),
            inactive_top,
            inactive_bottom,
            text_active: t.on_accent,
            text_inactive,
            border: t.border,
            border_focused: t.border_strong,
            button_hot: mix(t.accent, white, 70),
            window_bg: t.window,
        }
    }
}

impl Default for Deco {
    fn default() -> Deco {
        Deco::from_appearance(&Appearance::default())
    }
}
