//! Pointer images (`0xAARRGGBB`).

/// The arrow pointer: (pixels, width, height, hot x, hot y).
pub fn arrow() -> (alloc::vec::Vec<u32>, u32, u32, u32, u32) {
    const ROWS: [&str; 19] = [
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
    let mut v = alloc::vec::Vec::new();
    for r in ROWS {
        for ch in r.bytes() {
            v.push(match ch {
                b'X' => 0xff10_1010,
                b'.' => 0xffff_ffff,
                _ => 0,
            });
        }
    }
    (v, 12, 19, 0, 0)
}
