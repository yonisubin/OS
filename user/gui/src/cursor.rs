//! Pointer images (`0xAARRGGBB`), drawn from small ASCII art: `X` outline,
//! `.` fill, space transparent.

use alloc::vec::Vec;

/// A pointer image: pixels, width, height, hot spot.
pub struct CursorImage {
    pub pixels: Vec<u32>,
    pub width: u32,
    pub height: u32,
    pub hot_x: u32,
    pub hot_y: u32,
}

fn art(rows: &[&str], hot: (u32, u32)) -> CursorImage {
    let width = rows.iter().map(|r| r.len()).max().unwrap_or(0) as u32;
    let mut pixels = Vec::new();
    for r in rows {
        for i in 0..width as usize {
            pixels.push(match r.as_bytes().get(i) {
                Some(b'X') => 0xff10_1010,
                Some(b'.') => 0xffff_ffff,
                _ => 0,
            });
        }
    }
    CursorImage {
        pixels,
        width,
        height: rows.len() as u32,
        hot_x: hot.0,
        hot_y: hot.1,
    }
}

const ART_ARROW: [&str; 19] = [
    "X           ",
    "XX          ",
    "X.X         ",
    "X..X        ",
    "X...X       ",
    "X....X      ",
    "X.....X     ",
    "X......X    ",
    "X.......X   ",
    "X........X  ",
    "X.........X ",
    "X......XXXXX",
    "X...X..X    ",
    "X..XX..X    ",
    "X.X  X..X   ",
    "XX   X..X   ",
    "X     X..X  ",
    "      X..X  ",
    "       XX   ",
];

const ART_IBEAM: [&str; 17] = [
    "XXX XXX", "X..X..X", "XXX.XXX", "  X.X  ", "  X.X  ", "  X.X  ", "  X.X  ", "  X.X  ",
    "  X.X  ", "  X.X  ", "  X.X  ", "  X.X  ", "  X.X  ", "  X.X  ", "XXX.XXX", "X..X..X",
    "XXX XXX",
];

const ART_HAND: [&str; 19] = [
    "    XX          ",
    "   X..X         ",
    "   X..X         ",
    "   X..X         ",
    "   X..XXX       ",
    "   X..X..XXX    ",
    "   X..X..X..XX  ",
    "XX X..X..X..X.X ",
    "X..X.........X.X",
    "X...X..........X",
    " X.............X",
    " X.............X",
    "  X............X",
    "  X...........X ",
    "   X..........X ",
    "   X.........X  ",
    "    X........X  ",
    "    XXXXXXXXXX  ",
    "                ",
];

const ART_RESIZE_H: [&str; 9] = [
    "    X         X    ",
    "   XX         XX   ",
    "  X.XXXXXXXXXXX.X  ",
    " X...............X ",
    "X.................X",
    " X...............X ",
    "  X.XXXXXXXXXXX.X  ",
    "   XX         XX   ",
    "    X         X    ",
];

const ART_RESIZE_DIAG: [&str; 15] = [
    "XXXXXXX        ",
    "X.....X        ",
    "X....X         ",
    "X...X          ",
    "X..X.X         ",
    "X.X X.X        ",
    "XX   X.X       ",
    "      X.X      ",
    "       X.X   XX",
    "        X.X X.X",
    "         X.X..X",
    "          X...X",
    "         X....X",
    "        X.....X",
    "        XXXXXXX",
];

const ART_BUSY: [&str; 16] = [
    " XXXXXXXXXX ",
    " X........X ",
    " XXXXXXXXXX ",
    "  X......X  ",
    "  X.X..X.X  ",
    "   X.XX.X   ",
    "    X..X    ",
    "     XX     ",
    "     XX     ",
    "    X..X    ",
    "   X....X   ",
    "  X..XX..X  ",
    "  X.XXXX.X  ",
    " XXXXXXXXXX ",
    " X........X ",
    " XXXXXXXXXX ",
];

const ART_MOVE: [&str; 17] = [
    "        X        ",
    "       X.X       ",
    "      X...X      ",
    "     XXX.XXX     ",
    "   X   X.X   X   ",
    "  XX   X.X   XX  ",
    " X.XXXXX.XXXXX.X ",
    "X...............X",
    " X.XXXXX.XXXXX.X ",
    "  XX   X.X   XX  ",
    "   X   X.X   X   ",
    "     XXX.XXX     ",
    "      X...X      ",
    "       X.X       ",
    "        X        ",
    "                 ",
    "                 ",
];

const ART_CROSS: [&str; 15] = [
    "      X      ",
    "      X      ",
    "      X      ",
    "      X      ",
    "      X      ",
    "             ",
    "XXXXX   XXXXX",
    "             ",
    "      X      ",
    "      X      ",
    "      X      ",
    "      X      ",
    "      X      ",
    "             ",
    "             ",
];

/// The image for a `wsproto::cursor` shape.
pub fn image(shape: u8) -> CursorImage {
    use wsproto::cursor::*;
    match shape {
        IBEAM => art(&ART_IBEAM, (3, 8)),
        HAND => art(&ART_HAND, (5, 0)),
        RESIZE_H => art(&ART_RESIZE_H, (9, 4)),
        RESIZE_V => {
            // The horizontal arrow turned 90°.
            let h = art(&ART_RESIZE_H, (0, 0));
            let mut pixels = Vec::new();
            for y in 0..h.width {
                for x in 0..h.height {
                    pixels.push(h.pixels[(x * h.width + y) as usize]);
                }
            }
            CursorImage {
                pixels,
                width: h.height,
                height: h.width,
                hot_x: 4,
                hot_y: 9,
            }
        }
        RESIZE_DIAG => art(&ART_RESIZE_DIAG, (7, 7)),
        RESIZE_DIAG2 => {
            // The diagonal arrow mirrored left to right.
            let mut d = art(&ART_RESIZE_DIAG, (7, 7));
            for row in d.pixels.chunks_mut(d.width as usize) {
                row.reverse();
            }
            d.hot_x = d.width - 1 - d.hot_x;
            d
        }
        BUSY => art(&ART_BUSY, (6, 8)),
        MOVE => art(&ART_MOVE, (8, 7)),
        CROSSHAIR => art(&ART_CROSS, (6, 6)),
        _ => art(&ART_ARROW, (0, 0)),
    }
}

/// The arrow pointer: (pixels, width, height, hot x, hot y).
pub fn arrow() -> (Vec<u32>, u32, u32, u32, u32) {
    let c = image(wsproto::cursor::ARROW);
    (c.pixels, c.width, c.height, c.hot_x, c.hot_y)
}
