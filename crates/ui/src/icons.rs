//! A grid of large icons with labels (file manager "icons" view).

use crate::*;
use alloc::vec;
use alloc::vec::Vec;
use gfx::font::SANS;

const BAR: i32 = 12;

/// Icons in a scrolling grid. Items are `ListItem`s: `icon` (up to about
/// 48 px) or `color` is drawn above the label. Selection works like
/// `ListView` (Ctrl/Shift with `multi`), plus dragging a rectangle over
/// empty space to select (rubber band).
pub struct IconView {
    pub items: Vec<ListItem>,
    pub selected: Option<usize>,
    pub marked: Vec<bool>,
    pub multi: bool,
    pub draggable: bool,
    pub cell_w: i32,
    pub cell_h: i32,
    /// First visible grid row.
    top: usize,
    cols: usize,
    visible_rows: usize,
    anchor: usize,
    press: Option<(i32, i32, usize)>,
    /// Rubber band: start point and current point (widget coordinates).
    band: Option<(i32, i32, i32, i32)>,
    bar_drag: bool,
    area: Rect,
}

impl IconView {
    pub fn new(items: Vec<ListItem>) -> IconView {
        let n = items.len();
        IconView {
            items,
            selected: None,
            marked: vec![false; n],
            multi: false,
            draggable: false,
            cell_w: 92,
            cell_h: 84,
            top: 0,
            cols: 1,
            visible_rows: 1,
            anchor: 0,
            press: None,
            band: None,
            bar_drag: false,
            area: Rect::default(),
        }
    }

    pub fn multi(mut self) -> IconView {
        self.multi = true;
        self
    }

    pub fn draggable(mut self) -> IconView {
        self.draggable = true;
        self
    }

    pub fn set_items(&mut self, items: Vec<ListItem>) {
        self.marked = vec![false; items.len()];
        self.items = items;
        self.selected = None;
        self.top = 0;
    }

    /// Selected items (marked, or the current one).
    pub fn selection(&self) -> Vec<usize> {
        let m: Vec<usize> = (0..self.items.len())
            .filter(|&i| self.marked.get(i) == Some(&true))
            .collect();
        if !m.is_empty() {
            return m;
        }
        self.selected.into_iter().collect()
    }

    pub fn select(&mut self, i: Option<usize>) {
        self.selected = i.filter(|&i| i < self.items.len());
        self.marked.iter_mut().for_each(|m| *m = false);
        if let Some(i) = self.selected {
            self.marked[i] = true;
            self.anchor = i;
            self.reveal(i);
        }
    }

    fn rows(&self) -> usize {
        self.items.len().div_ceil(self.cols.max(1))
    }

    fn max_top(&self) -> usize {
        self.rows().saturating_sub(self.visible_rows)
    }

    fn reveal(&mut self, i: usize) {
        let row = i / self.cols.max(1);
        if row < self.top {
            self.top = row;
        } else if self.visible_rows > 0 && row >= self.top + self.visible_rows {
            self.top = row + 1 - self.visible_rows;
        }
    }

    /// The cell rectangle of item `i` (screen coordinates, may be hidden).
    pub fn cell(&self, i: usize) -> Rect {
        let cols = self.cols.max(1);
        let (col, row) = ((i % cols) as i32, (i / cols) as i32 - self.top as i32);
        Rect::new(
            self.area.x + 4 + col * self.cell_w,
            self.area.y + 4 + row * self.cell_h,
            self.cell_w,
            self.cell_h,
        )
    }

    /// The item under a point.
    pub fn item_at(&self, x: i32, y: i32) -> Option<usize> {
        let (cx, cy) = (x - self.area.x - 4, y - self.area.y - 4);
        if cx < 0 || cy < 0 {
            return None;
        }
        let (col, row) = ((cx / self.cell_w) as usize, (cy / self.cell_h) as usize);
        if col >= self.cols {
            return None;
        }
        let i = (row + self.top) * self.cols + col;
        (i < self.items.len()).then_some(i)
    }

    fn pick(&mut self, i: usize, m: u8) {
        if self.multi && m & mods::CTRL != 0 {
            self.marked[i] = !self.marked[i];
            self.anchor = i;
        } else if self.multi && m & mods::SHIFT != 0 {
            let (a, b) = (self.anchor.min(i), self.anchor.max(i));
            for (k, mk) in self.marked.iter_mut().enumerate() {
                *mk = k >= a && k <= b;
            }
        } else {
            self.marked.iter_mut().for_each(|mk| *mk = false);
            self.marked[i] = true;
            self.anchor = i;
        }
        self.selected = Some(i);
        self.reveal(i);
    }

    fn band_rect(&self) -> Option<Rect> {
        self.band.map(|(x0, y0, x1, y1)| {
            Rect::new(x0.min(x1), y0.min(y1), (x1 - x0).abs(), (y1 - y0).abs())
        })
    }
}

impl Widget for IconView {
    fn measure(&self, _t: &Theme) -> Size {
        size(self.cell_w * 3, self.cell_h * 2)
    }

    fn layout(&mut self, r: Rect, _t: &Theme) {
        self.area = r;
        self.cols = (((r.w - 8 - BAR) / self.cell_w).max(1)) as usize;
        self.visible_rows = (((r.h - 8) / self.cell_h).max(1)) as usize;
        self.top = self.top.min(self.max_top());
    }

    fn paint(&self, c: &mut Canvas, r: Rect, p: &Paint) {
        let t = p.theme;
        c.fill_rect(r, t.panel);
        let saved = c.push_clip(r);
        let first = self.top * self.cols;
        let last = ((self.top + self.visible_rows + 1) * self.cols).min(self.items.len());
        for i in first..last {
            let it = &self.items[i];
            let cell = self.cell(i);
            let sel = self.marked.get(i) == Some(&true);
            if sel {
                let col = if p.focused || !p.active {
                    t.selection
                } else {
                    t.hover
                };
                c.fill_round_rect(cell.inset(3), t.radius, col);
            }
            if p.focused && self.selected == Some(i) {
                c.stroke_rect(cell.inset(3), t.focus_ring);
            }
            let icon_h = 48;
            let iy = cell.y + 6;
            if let Some(img) = &it.icon {
                let x = cell.x + (cell.w - img.width as i32) / 2;
                let y = iy + (icon_h - img.height as i32) / 2;
                c.blit_alpha(&img.view(), x, y);
            } else if let Some(col) = it.color {
                c.fill_round_rect(
                    Rect::new(cell.x + (cell.w - 40) / 2, iy + 4, 40, 40),
                    6,
                    col,
                );
            }
            // The label: centred, up to two lines.
            let label_y = iy + icon_h + 4;
            let (l1, l2) = split_label(&it.text, cell.w - 8);
            for (k, line) in [l1, l2].iter().enumerate() {
                if line.is_empty() {
                    continue;
                }
                let lw = SANS.width(line) as i32;
                let x = cell.x + ((cell.w - lw) / 2).max(4);
                c.text_clipped(
                    SANS,
                    Rect::new(x, label_y + k as i32 * 15, cell.w - 8, 16),
                    line,
                    t.text,
                );
            }
        }
        if let Some(b) = self.band_rect() {
            c.fill_rect_alpha(b, t.accent, 50);
            c.stroke_rect(b, t.accent);
        }
        c.restore(saved);
        // Scroll bar.
        let rows = self.rows();
        if rows > self.visible_rows {
            let track = Rect::new(r.right() - BAR, r.y, BAR, r.h);
            c.fill_rect(track, t.track);
            let h = ((track.h as i64 * self.visible_rows as i64 / rows as i64) as i32).max(20);
            let range = self.max_top().max(1);
            let y = track.y + ((track.h - h) as i64 * self.top as i64 / range as i64) as i32;
            c.fill_round_rect(Rect::new(track.x + 2, y, BAR - 4, h), 3, t.border_strong);
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn event(&mut self, e: &Event, r: Rect, cx: &mut Cx) -> bool {
        let n = self.items.len();
        match *e {
            Event::Down {
                x,
                y,
                button: b,
                clicks,
            } => {
                if self.rows() > self.visible_rows && x >= r.right() - BAR {
                    self.bar_drag = true;
                    cx.capture();
                    self.scroll_to(y, r);
                    cx.repaint();
                    return true;
                }
                match self.item_at(x, y) {
                    Some(i) => {
                        let marked = self.marked[i];
                        if b == button::LEFT && self.draggable && clicks == 1 {
                            self.press = Some((x, y, i));
                            cx.capture();
                        }
                        if marked && (b == button::RIGHT || self.press.is_some()) {
                            // Keep the selection for a menu or a drag.
                        } else {
                            let m = cx.mods;
                            self.pick(i, m);
                        }
                        cx.emit(Action::Selected(cx.id, i));
                        if clicks == 2 && b == button::LEFT {
                            cx.emit(Action::Activated(cx.id, i));
                        }
                        if b == button::RIGHT {
                            cx.emit(Action::ContextMenu(cx.id, x, y));
                        }
                    }
                    None => {
                        if cx.mods & (mods::CTRL | mods::SHIFT) == 0 {
                            self.marked.iter_mut().for_each(|m| *m = false);
                            self.selected = None;
                        }
                        if b == button::LEFT && self.multi {
                            self.band = Some((x, y, x, y));
                            cx.capture();
                        }
                        if b == button::RIGHT {
                            cx.emit(Action::ContextMenu(cx.id, x, y));
                        }
                    }
                }
                cx.repaint();
            }
            Event::Move { y, buttons, .. } if self.bar_drag => {
                if buttons == 0 {
                    self.bar_drag = false;
                } else {
                    self.scroll_to(y, r);
                    cx.repaint();
                }
            }
            Event::Move { x, y, buttons } if self.band.is_some() => {
                if buttons == 0 {
                    self.band = None;
                } else if let Some(b) = &mut self.band {
                    b.2 = x;
                    b.3 = y;
                    let br = self.band_rect().unwrap_or_default();
                    for i in 0..n {
                        let hit = self.cell(i).inset(8).overlaps(&br);
                        self.marked[i] = hit;
                    }
                    self.selected = (0..n).find(|&i| self.marked[i]);
                }
                cx.repaint();
            }
            Event::Move { x, y, buttons } if self.press.is_some() => {
                let (px, py, _) = self.press.unwrap_or_default();
                if buttons == 0 {
                    self.press = None;
                } else if (x - px).abs() + (y - py).abs() > 6 {
                    self.press = None;
                    cx.emit(Action::DragStart(cx.id));
                }
            }
            Event::Up { .. } => {
                self.bar_drag = false;
                if self.band.take().is_some() {
                    if let Some(i) = self.selected {
                        cx.emit(Action::Selected(cx.id, i));
                    }
                    cx.repaint();
                }
                if let Some((_, _, i)) = self.press.take() {
                    if self.marked.iter().filter(|m| **m).count() > 1 {
                        self.pick(i, 0);
                        cx.emit(Action::Selected(cx.id, i));
                        cx.repaint();
                    }
                }
            }
            Event::Wheel { delta, .. } => {
                self.top = if delta > 0 {
                    self.top.saturating_sub(delta as usize)
                } else {
                    (self.top + delta.unsigned_abs() as usize).min(self.max_top())
                };
                cx.repaint();
            }
            Event::Key { code, mods: m, .. } => {
                if n == 0 {
                    return false;
                }
                let cols = self.cols.max(1);
                let cur = self.selected.unwrap_or(0);
                let target = match code {
                    105 => Some(cur.saturating_sub(1)),
                    106 => Some(if self.selected.is_none() {
                        0
                    } else {
                        (cur + 1).min(n - 1)
                    }),
                    103 => Some(cur.saturating_sub(cols)),
                    108 => Some(if self.selected.is_none() {
                        0
                    } else {
                        (cur + cols).min(n - 1)
                    }),
                    102 => Some(0),
                    107 => Some(n - 1),
                    28 => {
                        if let Some(i) = self.selected {
                            cx.emit(Action::Activated(cx.id, i));
                        }
                        return true;
                    }
                    30 if m & mods::CTRL != 0 && self.multi => {
                        self.marked.iter_mut().for_each(|x| *x = true);
                        cx.repaint();
                        return true;
                    }
                    _ => None,
                };
                let Some(tg) = target else { return false };
                self.pick(tg, m & mods::SHIFT);
                cx.emit(Action::Selected(cx.id, tg));
                cx.repaint();
            }
            _ => return false,
        }
        true
    }
}

impl IconView {
    fn scroll_to(&mut self, y: i32, r: Rect) {
        let frac = (y - r.y).clamp(0, r.h) as i64;
        self.top = ((frac * (self.max_top() as i64 + 1)) / r.h.max(1) as i64) as usize;
        self.top = self.top.min(self.max_top());
    }
}

/// Splits a label into two lines that fit `w` pixels (the second one cut
/// short with an ellipsis).
fn split_label(s: &str, w: i32) -> (String, String) {
    let fits = |t: &str| SANS.width(t) as i32 <= w;
    if fits(s) {
        return (String::from(s), String::new());
    }
    // Break at the last space (or anywhere) that fits.
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    let mut cut = 0;
    for &(i, _) in &chars {
        if i > 0 && fits(&s[..i]) {
            cut = i;
        }
    }
    if cut == 0 {
        cut = chars.get(1).map_or(s.len(), |c| c.0);
    }
    if let Some(sp) = s[..cut].rfind(' ').filter(|&sp| sp > 0) {
        cut = sp + 1;
    }
    let (a, b) = s.split_at(cut);
    let mut rest = String::from(b.trim_start());
    if !fits(&rest) {
        while !rest.is_empty() && !fits(&(rest.clone() + "…")) {
            rest.pop();
        }
        rest.push('…');
    }
    (String::from(a.trim_end()), rest)
}
