//! Rux32 2D graphics: drawing on 32-bit pixel buffers.
//!
//! Pixels are `u32`: `0x00RRGGBB` on screens and window buffers, and
//! `0xAARRGGBB` where alpha matters (images, cursors). A [`Canvas`] borrows
//! pixels (a window buffer, a mapped framebuffer, or a [`Surface`]) and
//! draws with clipping. Host-testable (`no_std` + `alloc`).

#![no_std]

extern crate alloc;

pub mod font;
#[rustfmt::skip]
mod fontdata;
pub mod image;

use alloc::vec;
use alloc::vec::Vec;
pub use font::Font;

pub type Color = u32;

pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
    (r as u32) << 16 | (g as u32) << 8 | b as u32
}

pub const fn argb(a: u8, r: u8, g: u8, b: u8) -> Color {
    (a as u32) << 24 | rgb(r, g, b)
}

/// Mixes `src` over `dst` with coverage `a` (0–255).
#[inline]
pub fn blend(dst: Color, src: Color, a: u32) -> Color {
    if a >= 255 {
        return src & 0xff_ffff;
    }
    if a == 0 {
        return dst;
    }
    let inv = 255 - a;
    let rb = ((src & 0xff_00ff) * a + (dst & 0xff_00ff) * inv) >> 8;
    let g = ((src & 0x00_ff00) * a + (dst & 0x00_ff00) * inv) >> 8;
    (rb & 0xff_00ff) | (g & 0x00_ff00)
}

/// Linear interpolation between two colors (`t` in 0–255).
pub fn mix(a: Color, b: Color, t: u32) -> Color {
    blend(a, b, t)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }

    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    pub fn right(&self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }

    pub fn intersect(&self, o: &Rect) -> Rect {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = self.right().min(o.right());
        let y1 = self.bottom().min(o.bottom());
        if x1 <= x0 || y1 <= y0 {
            Rect::default()
        } else {
            Rect::new(x0, y0, x1 - x0, y1 - y0)
        }
    }

    /// Smallest rectangle containing both (empty rectangles are ignored).
    pub fn union(&self, o: &Rect) -> Rect {
        if self.is_empty() {
            return *o;
        }
        if o.is_empty() {
            return *self;
        }
        let x0 = self.x.min(o.x);
        let y0 = self.y.min(o.y);
        Rect::new(
            x0,
            y0,
            self.right().max(o.right()) - x0,
            self.bottom().max(o.bottom()) - y0,
        )
    }

    pub fn offset(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }

    /// Shrinks by `n` on every side.
    pub fn inset(&self, n: i32) -> Rect {
        Rect::new(self.x + n, self.y + n, self.w - 2 * n, self.h - 2 * n)
    }

    pub fn overlaps(&self, o: &Rect) -> bool {
        !self.intersect(o).is_empty()
    }
}

/// A list of dirty rectangles, merged when they overlap.
#[derive(Debug, Default, Clone)]
pub struct Damage {
    rects: Vec<Rect>,
}

impl Damage {
    pub fn new() -> Damage {
        Damage { rects: Vec::new() }
    }

    pub fn add(&mut self, r: Rect) {
        if r.is_empty() {
            return;
        }
        let mut r = r;
        // Merge with anything it touches, repeatedly.
        loop {
            let before = self.rects.len();
            let mut i = 0;
            while i < self.rects.len() {
                let o = self.rects[i];
                if o.overlaps(&r.inset(-1)) {
                    r = r.union(&o);
                    self.rects.swap_remove(i);
                } else {
                    i += 1;
                }
            }
            if self.rects.len() == before {
                break;
            }
        }
        self.rects.push(r);
        if self.rects.len() > 32 {
            let all = self.bounds();
            self.rects = vec![all];
        }
    }

    pub fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }

    pub fn rects(&self) -> &[Rect] {
        &self.rects
    }

    pub fn bounds(&self) -> Rect {
        self.rects.iter().fold(Rect::default(), |a, r| a.union(r))
    }

    pub fn take(&mut self) -> Vec<Rect> {
        core::mem::take(&mut self.rects)
    }

    pub fn clear(&mut self) {
        self.rects.clear();
    }
}

/// An owned pixel buffer.
#[derive(Clone)]
pub struct Surface {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u32>,
}

impl Surface {
    pub fn new(width: u32, height: u32, fill: Color) -> Surface {
        Surface {
            width,
            height,
            pixels: vec![fill; (width * height) as usize],
        }
    }

    pub fn canvas(&mut self) -> Canvas<'_> {
        Canvas::new(&mut self.pixels, self.width, self.height, self.width)
    }

    pub fn view(&self) -> Image<'_> {
        Image {
            width: self.width,
            height: self.height,
            stride: self.width,
            pixels: &self.pixels,
        }
    }
}

/// Read-only pixels to draw from.
#[derive(Clone, Copy)]
pub struct Image<'a> {
    pub width: u32,
    pub height: u32,
    /// Pixels per row.
    pub stride: u32,
    pub pixels: &'a [u32],
}

impl Image<'_> {
    pub fn get(&self, x: u32, y: u32) -> Color {
        self.pixels[(y * self.stride + x) as usize]
    }
}

/// Drawing target: borrowed pixels plus a clip rectangle and an origin.
pub struct Canvas<'a> {
    pixels: &'a mut [u32],
    pub width: u32,
    pub height: u32,
    stride: u32,
    clip: Rect,
    /// Added to every coordinate (for drawing widgets in local coordinates).
    origin: (i32, i32),
}

impl<'a> Canvas<'a> {
    /// `stride` is in pixels.
    pub fn new(pixels: &'a mut [u32], width: u32, height: u32, stride: u32) -> Canvas<'a> {
        assert!(pixels.len() >= (stride * height.saturating_sub(1) + width) as usize);
        Canvas {
            pixels,
            width,
            height,
            stride,
            clip: Rect::new(0, 0, width as i32, height as i32),
            origin: (0, 0),
        }
    }

    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.width as i32, self.height as i32)
    }

    /// Current clip in local coordinates.
    pub fn clip(&self) -> Rect {
        self.clip.offset(-self.origin.0, -self.origin.1)
    }

    /// Restricts drawing to `r` (local coordinates) within the current clip;
    /// returns the previous clip to restore with `restore`.
    pub fn push_clip(&mut self, r: Rect) -> (Rect, (i32, i32)) {
        let saved = (self.clip, self.origin);
        self.clip = self.clip.intersect(&r.offset(self.origin.0, self.origin.1));
        saved
    }

    /// Moves the origin by (dx, dy) (and keeps the clip).
    pub fn translate(&mut self, dx: i32, dy: i32) -> (Rect, (i32, i32)) {
        let saved = (self.clip, self.origin);
        self.origin = (self.origin.0 + dx, self.origin.1 + dy);
        saved
    }

    pub fn restore(&mut self, saved: (Rect, (i32, i32))) {
        self.clip = saved.0;
        self.origin = saved.1;
    }

    /// Device rectangle of local `r`, clipped.
    fn dev(&self, r: Rect) -> Rect {
        r.offset(self.origin.0, self.origin.1).intersect(&self.clip)
    }

    pub fn get(&self, x: i32, y: i32) -> Option<Color> {
        let (x, y) = (x + self.origin.0, y + self.origin.1);
        self.bounds()
            .contains(x, y)
            .then(|| self.pixels[(y as u32 * self.stride + x as u32) as usize])
    }

    #[inline]
    pub fn put(&mut self, x: i32, y: i32, c: Color) {
        let (x, y) = (x + self.origin.0, y + self.origin.1);
        if self.clip.contains(x, y) {
            self.pixels[(y as u32 * self.stride + x as u32) as usize] = c;
        }
    }

    #[inline]
    pub fn put_alpha(&mut self, x: i32, y: i32, c: Color, a: u32) {
        let (x, y) = (x + self.origin.0, y + self.origin.1);
        if self.clip.contains(x, y) {
            let p = &mut self.pixels[(y as u32 * self.stride + x as u32) as usize];
            *p = blend(*p, c, a);
        }
    }

    pub fn clear(&mut self, c: Color) {
        let b = self.bounds().offset(-self.origin.0, -self.origin.1);
        self.fill_rect(b, c);
    }

    pub fn fill_rect(&mut self, r: Rect, c: Color) {
        let d = self.dev(r);
        for y in d.y..d.bottom() {
            let row = (y as u32 * self.stride) as usize;
            self.pixels[row + d.x as usize..row + d.right() as usize].fill(c & 0xff_ffff);
        }
    }

    /// Fills `r` blending `c` with alpha `a`.
    pub fn fill_rect_alpha(&mut self, r: Rect, c: Color, a: u32) {
        let d = self.dev(r);
        for y in d.y..d.bottom() {
            let row = (y as u32 * self.stride) as usize;
            for p in &mut self.pixels[row + d.x as usize..row + d.right() as usize] {
                *p = blend(*p, c, a);
            }
        }
    }

    /// Vertical gradient from `top` to `bottom`.
    pub fn fill_gradient(&mut self, r: Rect, top: Color, bottom: Color) {
        if r.h <= 0 {
            return;
        }
        for i in 0..r.h {
            let t = if r.h > 1 {
                (i * 255 / (r.h - 1)) as u32
            } else {
                0
            };
            self.fill_rect(Rect::new(r.x, r.y + i, r.w, 1), mix(top, bottom, t));
        }
    }

    /// One-pixel outline.
    pub fn stroke_rect(&mut self, r: Rect, c: Color) {
        if r.is_empty() {
            return;
        }
        self.fill_rect(Rect::new(r.x, r.y, r.w, 1), c);
        self.fill_rect(Rect::new(r.x, r.bottom() - 1, r.w, 1), c);
        self.fill_rect(Rect::new(r.x, r.y, 1, r.h), c);
        self.fill_rect(Rect::new(r.right() - 1, r.y, 1, r.h), c);
    }

    /// Rectangle with rounded corners (radius `rad`), antialiased.
    pub fn fill_round_rect(&mut self, r: Rect, rad: i32, c: Color) {
        let rad = rad.min(r.w / 2).min(r.h / 2).max(0);
        if rad == 0 {
            return self.fill_rect(r, c);
        }
        self.fill_rect(Rect::new(r.x, r.y + rad, r.w, r.h - 2 * rad), c);
        for i in 0..rad {
            // Coverage-based corner rows.
            let dy = rad as f32 - i as f32 - 0.5;
            for j in 0..rad {
                let dx = rad as f32 - j as f32 - 0.5;
                let dist = sqrt(dx * dx + dy * dy);
                let cov = (rad as f32 - dist + 0.5).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let a = (cov * 255.0) as u32;
                for (x, y) in [
                    (r.x + j, r.y + i),
                    (r.right() - 1 - j, r.y + i),
                    (r.x + j, r.bottom() - 1 - i),
                    (r.right() - 1 - j, r.bottom() - 1 - i),
                ] {
                    self.put_alpha(x, y, c, a);
                }
            }
            self.fill_rect(Rect::new(r.x + rad, r.y + i, r.w - 2 * rad, 1), c);
            self.fill_rect(
                Rect::new(r.x + rad, r.bottom() - 1 - i, r.w - 2 * rad, 1),
                c,
            );
        }
    }

    /// Line from (x0, y0) to (x1, y1), both ends included.
    pub fn line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, c: Color) {
        let (dx, dy) = ((x1 - x0).abs(), -(y1 - y0).abs());
        let (sx, sy) = (if x0 < x1 { 1 } else { -1 }, if y0 < y1 { 1 } else { -1 });
        let (mut x, mut y, mut err) = (x0, y0, dx + dy);
        loop {
            self.put(x, y, c);
            if x == x1 && y == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
    }

    /// Copies `src` (opaque) with its top-left corner at (x, y).
    pub fn blit(&mut self, src: &Image, x: i32, y: i32) {
        self.blit_part(
            src,
            Rect::new(0, 0, src.width as i32, src.height as i32),
            x,
            y,
        );
    }

    /// Copies the `part` of `src` to (x, y).
    pub fn blit_part(&mut self, src: &Image, part: Rect, x: i32, y: i32) {
        let part = part.intersect(&Rect::new(0, 0, src.width as i32, src.height as i32));
        let d = self.dev(Rect::new(x, y, part.w, part.h));
        if d.is_empty() {
            return;
        }
        let (ox, oy) = (x + self.origin.0, y + self.origin.1);
        for row in d.y..d.bottom() {
            let sy = (part.y + row - oy) as u32;
            let sx = (part.x + d.x - ox) as u32;
            let s = (sy * src.stride + sx) as usize;
            let t = (row as u32 * self.stride + d.x as u32) as usize;
            self.pixels[t..t + d.w as usize].copy_from_slice(&src.pixels[s..s + d.w as usize]);
        }
    }

    /// Draws `src` blending with its alpha channel (`0xAARRGGBB`).
    pub fn blit_alpha(&mut self, src: &Image, x: i32, y: i32) {
        let d = self.dev(Rect::new(x, y, src.width as i32, src.height as i32));
        let (ox, oy) = (x + self.origin.0, y + self.origin.1);
        for row in d.y..d.bottom() {
            for col in d.x..d.right() {
                let c = src.get((col - ox) as u32, (row - oy) as u32);
                let p = &mut self.pixels[(row as u32 * self.stride + col as u32) as usize];
                *p = blend(*p, c, c >> 24);
            }
        }
    }

    /// Draws `src` scaled to fill `dst` (nearest neighbour).
    pub fn blit_scaled(&mut self, src: &Image, dst: Rect) {
        if dst.is_empty() || src.width == 0 || src.height == 0 {
            return;
        }
        let d = self.dev(dst);
        let (ox, oy) = (dst.x + self.origin.0, dst.y + self.origin.1);
        for row in d.y..d.bottom() {
            let sy = ((row - oy) as u64 * src.height as u64 / dst.h as u64) as u32;
            for col in d.x..d.right() {
                let sx = ((col - ox) as u64 * src.width as u64 / dst.w as u64) as u32;
                self.pixels[(row as u32 * self.stride + col as u32) as usize] =
                    src.get(sx, sy) & 0xff_ffff;
            }
        }
    }

    /// Draws one character with its cell's top-left at (x, y); returns the
    /// advance.
    pub fn draw_char(&mut self, font: &Font, x: i32, y: i32, ch: char, c: Color) -> i32 {
        let (adv, cov) = font.glyph(ch);
        let h = font.height as i32;
        let d = self.dev(Rect::new(x, y, adv as i32, h));
        if !d.is_empty() {
            let (ox, oy) = (x + self.origin.0, y + self.origin.1);
            for row in d.y..d.bottom() {
                for col in d.x..d.right() {
                    let a = cov[((row - oy) as u32 * adv + (col - ox) as u32) as usize] as u32;
                    if a != 0 {
                        let p = &mut self.pixels[(row as u32 * self.stride + col as u32) as usize];
                        *p = blend(*p, c, a);
                    }
                }
            }
        }
        adv as i32
    }

    /// Draws text with the cell top at `y`; returns the width.
    pub fn text(&mut self, font: &Font, x: i32, y: i32, s: &str, c: Color) -> i32 {
        let mut cx = x;
        for ch in s.chars() {
            cx += self.draw_char(font, cx, y, ch, c);
        }
        cx - x
    }

    /// Text centred in `r` (vertically and horizontally).
    pub fn text_centered(&mut self, font: &Font, r: Rect, s: &str, c: Color) {
        let w = font.width(s) as i32;
        let x = r.x + (r.w - w) / 2;
        let y = r.y + (r.h - font.height as i32) / 2;
        self.text(font, x, y, s, c);
    }

    /// Text in `r`, cut with "…" if it does not fit; vertically centred.
    pub fn text_clipped(&mut self, font: &Font, r: Rect, s: &str, c: Color) {
        let y = r.y + (r.h - font.height as i32) / 2;
        if font.width(s) as i32 <= r.w {
            self.text(font, r.x, y, s, c);
            return;
        }
        let ell = font.width("…") as i32;
        let n = font.fit(s, (r.w - ell).max(0) as u32);
        let w = self.text(font, r.x, y, &s[..n], c);
        self.text(font, r.x + w, y, "…", c);
    }

    /// Soft drop shadow around `r` (drawn outside it).
    pub fn shadow(&mut self, r: Rect, size: i32, strength: u32) {
        for i in 1..=size {
            let a = strength * (size - i + 1) as u32 / (size as u32 * 2);
            let o = r.inset(-i).offset(0, i / 2);
            self.fill_rect_alpha(Rect::new(o.x, o.y, o.w, 1), 0, a / 2);
            self.fill_rect_alpha(Rect::new(o.x, o.bottom() - 1, o.w, 1), 0, a);
            self.fill_rect_alpha(Rect::new(o.x, o.y + 1, 1, o.h - 2), 0, a);
            self.fill_rect_alpha(Rect::new(o.right() - 1, o.y + 1, 1, o.h - 2), 0, a);
        }
    }
}

/// Square root for `no_std` (Newton's method; inputs are small).
fn sqrt(v: f32) -> f32 {
    if v <= 0.0 {
        return 0.0;
    }
    let mut x = if v > 1.0 { v } else { 1.0 };
    for _ in 0..12 {
        x = 0.5 * (x + v / x);
    }
    x
}

#[cfg(test)]
mod tests;
