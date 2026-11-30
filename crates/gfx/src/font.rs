//! Antialiased bitmap fonts (8-bit coverage per pixel).

pub struct GlyphData {
    pub ch: u32,
    pub advance: u8,
    pub offset: u32,
}

/// A font: every glyph is a `advance` x `height` coverage bitmap.
pub struct FontData {
    pub height: u32,
    /// Row of the baseline inside the cell.
    pub baseline: u32,
    /// Sorted by `ch`.
    pub glyphs: &'static [GlyphData],
    pub bitmap: &'static [u8],
}

pub type Font = FontData;

impl FontData {
    fn find(&self, c: char) -> Option<&GlyphData> {
        let i = self
            .glyphs
            .binary_search_by_key(&(c as u32), |g| g.ch)
            .ok()?;
        Some(&self.glyphs[i])
    }

    /// Glyph for `c` (unknown characters show as `?`): (advance, coverage).
    pub fn glyph(&self, c: char) -> (u32, &[u8]) {
        let g = self
            .find(c)
            .or_else(|| self.find('?'))
            .expect("font has '?'");
        let n = g.advance as usize * self.height as usize;
        let o = g.offset as usize;
        (g.advance as u32, &self.bitmap[o..o + n])
    }

    pub fn advance(&self, c: char) -> u32 {
        self.glyph(c).0
    }

    /// Width of `s` in pixels.
    pub fn width(&self, s: &str) -> u32 {
        s.chars().map(|c| self.advance(c)).sum()
    }

    /// The longest prefix of `s` (in bytes) that fits in `max` pixels.
    pub fn fit(&self, s: &str, max: u32) -> usize {
        let mut w = 0;
        for (i, c) in s.char_indices() {
            w += self.advance(c);
            if w > max {
                return i;
            }
        }
        s.len()
    }
}

/// Fixed-width font for terminals and code (8 x 16 cells).
pub static MONO: &Font = &crate::fontdata::MONO;
/// User interface font.
pub static SANS: &Font = &crate::fontdata::SANS;
pub static SANS_BOLD: &Font = &crate::fontdata::SANS_BOLD;
/// Headings.
pub static SANS_LARGE: &Font = &crate::fontdata::SANS_LARGE;
