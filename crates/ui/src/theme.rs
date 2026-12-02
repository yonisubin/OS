//! Colours and metrics. A `Theme` is plain data, so it can be loaded from
//! configuration and switched at run time (light, dark, high contrast).

use gfx::{rgb, Color};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Theme {
    pub name: &'static str,
    pub dark: bool,
    pub window: Color,
    pub panel: Color,
    pub text: Color,
    pub text_muted: Color,
    pub text_disabled: Color,
    pub accent: Color,
    pub on_accent: Color,
    pub accent_soft: Color,
    pub border: Color,
    pub border_strong: Color,
    pub selection: Color,
    pub hover: Color,
    pub button: Color,
    pub button_hover: Color,
    pub button_pressed: Color,
    pub field: Color,
    pub track: Color,
    pub tooltip: Color,
    pub on_tooltip: Color,
    pub danger: Color,
    pub row_alt: Color,
    pub focus_ring: Color,
    pub row_h: i32,
    pub control_h: i32,
    pub radius: i32,
    pub pad: i32,
    pub spacing: i32,
}

impl Theme {
    pub fn light() -> Theme {
        Theme {
            name: "light",
            dark: false,
            window: rgb(0xf4, 0xf5, 0xf7),
            panel: rgb(0xff, 0xff, 0xff),
            text: rgb(0x1f, 0x23, 0x28),
            text_muted: rgb(0x65, 0x6d, 0x76),
            text_disabled: rgb(0xa0, 0xa6, 0xae),
            accent: rgb(0x25, 0x63, 0xeb),
            on_accent: rgb(0xff, 0xff, 0xff),
            accent_soft: rgb(0xdb, 0xe7, 0xfd),
            border: rgb(0xc9, 0xce, 0xd6),
            border_strong: rgb(0x8c, 0x95, 0xa1),
            selection: rgb(0xcf, 0xe0, 0xfc),
            hover: rgb(0xe8, 0xeb, 0xef),
            button: rgb(0xff, 0xff, 0xff),
            button_hover: rgb(0xf0, 0xf2, 0xf5),
            button_pressed: rgb(0xdd, 0xe1, 0xe6),
            field: rgb(0xff, 0xff, 0xff),
            track: rgb(0xe3, 0xe6, 0xea),
            tooltip: rgb(0x2b, 0x31, 0x3b),
            on_tooltip: rgb(0xf0, 0xf3, 0xf7),
            danger: rgb(0xd9, 0x3f, 0x3f),
            row_alt: rgb(0xf8, 0xf9, 0xfa),
            focus_ring: rgb(0x60, 0x9c, 0xf7),
            row_h: 22,
            control_h: 28,
            radius: 5,
            pad: 8,
            spacing: 6,
        }
    }

    pub fn dark() -> Theme {
        Theme {
            name: "dark",
            dark: true,
            window: rgb(0x1e, 0x22, 0x29),
            panel: rgb(0x16, 0x1a, 0x20),
            text: rgb(0xe6, 0xea, 0xef),
            text_muted: rgb(0x9a, 0xa3, 0xad),
            text_disabled: rgb(0x5d, 0x65, 0x6f),
            accent: rgb(0x4c, 0x8d, 0xf6),
            on_accent: rgb(0xff, 0xff, 0xff),
            accent_soft: rgb(0x23, 0x36, 0x58),
            border: rgb(0x3a, 0x41, 0x4b),
            border_strong: rgb(0x5c, 0x66, 0x72),
            selection: rgb(0x2a, 0x45, 0x75),
            hover: rgb(0x2a, 0x30, 0x39),
            button: rgb(0x2a, 0x30, 0x38),
            button_hover: rgb(0x33, 0x3a, 0x44),
            button_pressed: rgb(0x22, 0x27, 0x2e),
            field: rgb(0x12, 0x15, 0x1a),
            track: rgb(0x2c, 0x32, 0x3b),
            tooltip: rgb(0xe6, 0xea, 0xef),
            on_tooltip: rgb(0x1e, 0x22, 0x29),
            danger: rgb(0xf2, 0x5c, 0x5c),
            row_alt: rgb(0x1a, 0x1e, 0x24),
            focus_ring: rgb(0x60, 0x9c, 0xf7),
            ..Theme::light()
        }
    }

    /// Black and white with strong borders, for low vision.
    pub fn high_contrast() -> Theme {
        let (b, w, y) = (rgb(0, 0, 0), rgb(0xff, 0xff, 0xff), rgb(0xff, 0xe0, 0x00));
        Theme {
            name: "contrast",
            dark: true,
            window: b,
            panel: b,
            text: w,
            text_muted: w,
            text_disabled: rgb(0x9a, 0x9a, 0x9a),
            accent: y,
            on_accent: b,
            accent_soft: rgb(0x40, 0x38, 0x00),
            border: w,
            border_strong: w,
            selection: rgb(0x00, 0x40, 0xa0),
            hover: rgb(0x30, 0x30, 0x30),
            button: b,
            button_hover: rgb(0x30, 0x30, 0x30),
            button_pressed: rgb(0x50, 0x50, 0x50),
            field: b,
            track: rgb(0x40, 0x40, 0x40),
            tooltip: w,
            on_tooltip: b,
            danger: rgb(0xff, 0x50, 0x50),
            row_alt: b,
            focus_ring: y,
            ..Theme::light()
        }
    }

    /// Looks a theme up by name.
    pub fn named(name: &str) -> Theme {
        match name {
            "dark" => Theme::dark(),
            "contrast" | "high-contrast" => Theme::high_contrast(),
            _ => Theme::light(),
        }
    }
}

impl Default for Theme {
    fn default() -> Theme {
        Theme::light()
    }
}
