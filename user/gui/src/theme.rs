//! Colours and metrics shared by the window server and the apps.

use gfx::{rgb, Color};

pub const DESKTOP_TOP: Color = rgb(0x1d, 0x3b, 0x6e);
pub const DESKTOP_BOTTOM: Color = rgb(0x0b, 0x15, 0x2b);

pub const WINDOW_BG: Color = rgb(0xf4, 0xf5, 0xf7);
pub const PANEL_BG: Color = rgb(0xff, 0xff, 0xff);
pub const TEXT: Color = rgb(0x1f, 0x23, 0x28);
pub const TEXT_MUTED: Color = rgb(0x65, 0x6d, 0x76);
pub const TEXT_ON_ACCENT: Color = rgb(0xff, 0xff, 0xff);
pub const ACCENT: Color = rgb(0x25, 0x63, 0xeb);
pub const ACCENT_LIGHT: Color = rgb(0xdb, 0xe7, 0xfd);
pub const BORDER: Color = rgb(0xc9, 0xce, 0xd6);
pub const BORDER_STRONG: Color = rgb(0x8c, 0x95, 0xa1);
pub const SELECTION: Color = rgb(0xcf, 0xe0, 0xfc);
pub const HOVER: Color = rgb(0xe8, 0xeb, 0xef);

pub const BUTTON_BG: Color = rgb(0xff, 0xff, 0xff);
pub const BUTTON_HOVER: Color = rgb(0xf0, 0xf2, 0xf5);
pub const BUTTON_PRESSED: Color = rgb(0xdd, 0xe1, 0xe6);

/// Title bars (drawn by the server).
pub const TITLE_ACTIVE_TOP: Color = rgb(0x2f, 0x6f, 0xeb);
pub const TITLE_ACTIVE_BOTTOM: Color = rgb(0x1f, 0x56, 0xc9);
pub const TITLE_INACTIVE_TOP: Color = rgb(0xd5, 0xda, 0xe1);
pub const TITLE_INACTIVE_BOTTOM: Color = rgb(0xc3, 0xc9, 0xd2);
pub const TITLE_TEXT_ACTIVE: Color = rgb(0xff, 0xff, 0xff);
pub const TITLE_TEXT_INACTIVE: Color = rgb(0x3a, 0x40, 0x48);
pub const CLOSE_HOVER: Color = rgb(0xe8, 0x3e, 0x3e);

/// Terminal colours.
pub const TERM_BG: Color = rgb(0x0d, 0x11, 0x17);
pub const TERM_FG: Color = rgb(0xe6, 0xed, 0xf3);

pub const TITLE_H: i32 = 28;
pub const BORDER_W: i32 = 1;
pub const PANEL_H: i32 = 36;
pub const ROW_H: i32 = 22;
pub const BUTTON_H: i32 = 28;
pub const PAD: i32 = 8;
pub const RADIUS: i32 = 5;
