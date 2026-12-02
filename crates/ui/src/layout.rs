//! Containers that position their children.

use crate::*;
use alloc::vec::Vec;

/// A row or column of children. Extra space goes to children with a
/// `stretch` factor; children are stretched across the other axis.
pub struct Flex {
    pub vertical: bool,
    pub children: Vec<Node>,
    pub spacing: i32,
    pub padding: i32,
    /// Fill the background with the panel colour (otherwise transparent).
    pub panel: bool,
    /// Draw a frame around the container.
    pub frame: bool,
    /// Children keep their preferred size on the cross axis, centred.
    pub center_cross: bool,
}

/// A vertical container.
pub fn column<const N: usize>(children: [Node; N]) -> Flex {
    Flex::new(true, children.into_iter().collect())
}

/// A horizontal container.
pub fn row<const N: usize>(children: [Node; N]) -> Flex {
    Flex::new(false, children.into_iter().collect())
}

impl Flex {
    pub fn new(vertical: bool, children: Vec<Node>) -> Flex {
        Flex {
            vertical,
            children,
            spacing: 6,
            padding: 0,
            panel: false,
            frame: false,
            center_cross: false,
        }
    }
    pub fn spacing(mut self, s: i32) -> Flex {
        self.spacing = s;
        self
    }
    pub fn padding(mut self, p: i32) -> Flex {
        self.padding = p;
        self
    }
    pub fn panel(mut self) -> Flex {
        self.panel = true;
        self
    }
    pub fn frame(mut self) -> Flex {
        self.frame = true;
        self
    }
    pub fn center(mut self) -> Flex {
        self.center_cross = true;
        self
    }
    pub fn push(&mut self, n: Node) {
        self.children.push(n);
    }
}

impl Widget for Flex {
    fn measure(&self, t: &Theme) -> Size {
        let (mut main, mut cross) = (0, 0);
        let mut n = 0;
        for c in self.children.iter().filter(|c| c.visible) {
            let s = c.measure(t);
            let (m, x) = if self.vertical {
                (s.h, s.w)
            } else {
                (s.w, s.h)
            };
            main += m;
            cross = cross.max(x);
            n += 1;
        }
        main += self.spacing * (n - 1).max(0) + 2 * self.padding;
        cross += 2 * self.padding;
        if self.vertical {
            size(cross, main)
        } else {
            size(main, cross)
        }
    }

    fn layout(&mut self, r: Rect, t: &Theme) {
        let inner = r.inset(self.padding);
        let vis: Vec<usize> = (0..self.children.len())
            .filter(|&i| self.children[i].visible)
            .collect();
        let sizes: Vec<Size> = vis.iter().map(|&i| self.children[i].measure(t)).collect();
        let total_main = if self.vertical { inner.h } else { inner.w };
        let used: i32 = sizes
            .iter()
            .map(|s| if self.vertical { s.h } else { s.w })
            .sum::<i32>()
            + self.spacing * (vis.len() as i32 - 1).max(0);
        let stretch: u32 = vis.iter().map(|&i| self.children[i].stretch).sum();
        let mut extra = (total_main - used).max(0);
        let mut shrink = (used - total_main).max(0);
        let mut pos = if self.vertical { inner.y } else { inner.x };
        let mut left_stretch = stretch;
        for (k, &i) in vis.iter().enumerate() {
            let s = sizes[k];
            let mut m = if self.vertical { s.h } else { s.w };
            let st = self.children[i].stretch;
            if st > 0 && left_stretch > 0 {
                let add = extra * st as i32 / left_stretch as i32;
                m += add;
                extra -= add;
                left_stretch -= st;
            }
            // Not enough room: stretchable children give up space first.
            if shrink > 0 && st > 0 {
                let take = shrink.min(m);
                m -= take;
                shrink -= take;
            }
            let cross_full = if self.vertical { inner.w } else { inner.h };
            let cross_pref = if self.vertical { s.w } else { s.h };
            let (cross, off) = if self.center_cross {
                let c = cross_pref.min(cross_full);
                (c, (cross_full - c) / 2)
            } else {
                (cross_full, 0)
            };
            let cr = if self.vertical {
                Rect::new(inner.x + off, pos, cross, m)
            } else {
                Rect::new(pos, inner.y + off, m, cross)
            };
            self.children[i].set_rect(cr, t);
            pos += m + self.spacing;
        }
    }

    fn paint(&self, c: &mut Canvas, r: Rect, p: &Paint) {
        if self.frame {
            c.stroke_rect(r, p.theme.border);
            c.fill_rect(r.inset(1), p.theme.panel);
        } else if self.panel {
            c.fill_rect(r, p.theme.panel);
        }
    }

    fn children(&self) -> &[Node] {
        &self.children
    }

    fn children_mut(&mut self) -> &mut [Node] {
        &mut self.children
    }
}

/// A grid with a fixed number of columns; children fill it row by row.
/// Column widths are the widest child per column; columns with a
/// stretching child share extra width.
pub struct Grid {
    pub cols: usize,
    pub children: Vec<Node>,
    pub spacing: i32,
    pub padding: i32,
}

impl Grid {
    pub fn new(cols: usize, children: Vec<Node>) -> Grid {
        Grid {
            cols: cols.max(1),
            children,
            spacing: 6,
            padding: 0,
        }
    }

    fn metrics(&self, t: &Theme) -> (Vec<i32>, Vec<i32>, Vec<bool>) {
        let rows = self.children.len().div_ceil(self.cols);
        let mut cw = alloc::vec![0; self.cols];
        let mut rh = alloc::vec![0; rows];
        let mut cs = alloc::vec![false; self.cols];
        for (i, c) in self.children.iter().enumerate() {
            let s = c.measure(t);
            cw[i % self.cols] = cw[i % self.cols].max(s.w);
            rh[i / self.cols] = rh[i / self.cols].max(s.h);
            cs[i % self.cols] |= c.stretch > 0;
        }
        (cw, rh, cs)
    }
}

impl Widget for Grid {
    fn measure(&self, t: &Theme) -> Size {
        let (cw, rh, _) = self.metrics(t);
        let w: i32 = cw.iter().sum::<i32>() + self.spacing * (cw.len() as i32 - 1).max(0);
        let h: i32 = rh.iter().sum::<i32>() + self.spacing * (rh.len() as i32 - 1).max(0);
        size(w + 2 * self.padding, h + 2 * self.padding)
    }

    fn layout(&mut self, r: Rect, t: &Theme) {
        let (mut cw, rh, cs) = self.metrics(t);
        let inner = r.inset(self.padding);
        let used: i32 = cw.iter().sum::<i32>() + self.spacing * (cw.len() as i32 - 1).max(0);
        let n = cs.iter().filter(|&&s| s).count() as i32;
        if n > 0 && inner.w > used {
            let add = (inner.w - used) / n;
            for (w, s) in cw.iter_mut().zip(&cs) {
                if *s {
                    *w += add;
                }
            }
        }
        let mut y = inner.y;
        for (ri, h) in rh.iter().enumerate() {
            let mut x = inner.x;
            for (ci, w) in cw.iter().enumerate() {
                if let Some(c) = self.children.get_mut(ri * self.cols + ci) {
                    c.set_rect(Rect::new(x, y, *w, *h), t);
                }
                x += w + self.spacing;
            }
            y += h + self.spacing;
        }
    }

    fn paint(&self, _: &mut Canvas, _: Rect, _: &Paint) {}

    fn children(&self) -> &[Node] {
        &self.children
    }

    fn children_mut(&mut self) -> &mut [Node] {
        &mut self.children
    }
}

const BAR: i32 = 12;

/// Scrolls one child that may be larger than the visible area.
pub struct ScrollArea {
    pub child: [Node; 1],
    pub x: i32,
    pub y: i32,
    pub horizontal: bool,
    content: Size,
    view: Rect,
    drag: Option<(bool, i32, i32)>,
}

impl ScrollArea {
    pub fn new(child: Node) -> ScrollArea {
        ScrollArea {
            child: [child],
            x: 0,
            y: 0,
            horizontal: false,
            content: Size::default(),
            view: Rect::default(),
            drag: None,
        }
    }

    fn max_y(&self) -> i32 {
        (self.content.h - self.view.h).max(0)
    }

    fn max_x(&self) -> i32 {
        (self.content.w - self.view.w).max(0)
    }

    /// Scrolls so that `r` (content coordinates of the child) is visible.
    pub fn reveal(&mut self, r: Rect) {
        if r.y < self.y {
            self.y = r.y;
        } else if r.bottom() > self.y + self.view.h {
            self.y = r.bottom() - self.view.h;
        }
        self.y = self.y.clamp(0, self.max_y());
    }

    fn thumb(&self, vertical: bool) -> Rect {
        let v = self.view;
        if vertical {
            let track = Rect::new(v.right(), v.y, BAR, v.h);
            let h = (v.h as i64 * v.h as i64 / self.content.h.max(1) as i64) as i32;
            let h = h.clamp(20, track.h);
            let y = track.y
                + ((track.h - h) as i64 * self.y as i64 / self.max_y().max(1) as i64) as i32;
            Rect::new(track.x + 2, y, BAR - 4, h)
        } else {
            let track = Rect::new(v.x, v.bottom(), v.w, BAR);
            let w = (v.w as i64 * v.w as i64 / self.content.w.max(1) as i64) as i32;
            let w = w.clamp(20, track.w);
            let x = track.x
                + ((track.w - w) as i64 * self.x as i64 / self.max_x().max(1) as i64) as i32;
            Rect::new(x, track.y + 2, w, BAR - 4)
        }
    }
}

impl Widget for ScrollArea {
    fn measure(&self, t: &Theme) -> Size {
        let s = self.child[0].measure(t);
        size(s.w.min(200) + BAR, s.h.min(150))
    }

    fn layout(&mut self, r: Rect, t: &Theme) {
        let s = self.child[0].measure(t);
        let vbar = s.h > r.h;
        let hbar = self.horizontal && s.w > r.w - if vbar { BAR } else { 0 };
        self.view = Rect::new(
            r.x,
            r.y,
            r.w - if vbar { BAR } else { 0 },
            r.h - if hbar { BAR } else { 0 },
        );
        let cw = if self.horizontal {
            s.w.max(self.view.w)
        } else {
            self.view.w
        };
        self.content = size(cw, s.h.max(self.view.h));
        self.y = self.y.clamp(0, self.max_y());
        self.x = self.x.clamp(0, self.max_x());
        let cr = Rect::new(
            self.view.x - self.x,
            self.view.y - self.y,
            cw,
            self.content.h,
        );
        self.child[0].set_rect(cr, t);
    }

    fn paint(&self, c: &mut Canvas, _r: Rect, p: &Paint) {
        let t = p.theme;
        if self.content.h > self.view.h {
            c.fill_rect(
                Rect::new(self.view.right(), self.view.y, BAR, self.view.h),
                t.track,
            );
            c.fill_round_rect(self.thumb(true), 3, t.border_strong);
        }
        if self.horizontal && self.content.w > self.view.w {
            c.fill_rect(
                Rect::new(self.view.x, self.view.bottom(), self.view.w, BAR),
                t.track,
            );
            c.fill_round_rect(self.thumb(false), 3, t.border_strong);
        }
    }

    fn clips(&self) -> bool {
        true
    }

    fn event(&mut self, e: &Event, r: Rect, cx: &mut Cx) -> bool {
        let old = (self.x, self.y);
        let used = match *e {
            Event::Wheel { delta, .. } => {
                self.y = (self.y - delta * 3 * cx.theme.row_h).clamp(0, self.max_y());
                true
            }
            Event::Down { x, y, .. } if x >= self.view.right() && self.content.h > self.view.h => {
                let th = self.thumb(true);
                if !th.contains(x, y) {
                    // Page towards the click.
                    let page = self.view.h - cx.theme.row_h;
                    self.y += if y < th.y { -page } else { page };
                    self.y = self.y.clamp(0, self.max_y());
                }
                self.drag = Some((true, y, self.y));
                cx.capture();
                true
            }
            Event::Down { x, y, .. }
                if self.horizontal && y >= self.view.bottom() && self.content.w > self.view.w =>
            {
                self.drag = Some((false, x, self.x));
                cx.capture();
                true
            }
            Event::Move { x, y, buttons } if self.drag.is_some() => {
                if buttons == 0 {
                    self.drag = None;
                } else if let Some((vertical, start, orig)) = self.drag {
                    if vertical {
                        let th = self.thumb(true);
                        let range = (self.view.h - th.h).max(1);
                        self.y = (orig + (y - start) * self.max_y() / range).clamp(0, self.max_y());
                    } else {
                        let th = self.thumb(false);
                        let range = (self.view.w - th.w).max(1);
                        self.x = (orig + (x - start) * self.max_x() / range).clamp(0, self.max_x());
                    }
                }
                true
            }
            Event::Up { .. } => self.drag.take().is_some(),
            _ => false,
        };
        if (self.x, self.y) != old {
            let t = cx.theme.clone();
            self.layout(r, &t);
            cx.repaint();
        }
        used
    }

    fn children(&self) -> &[Node] {
        &self.child
    }

    fn children_mut(&mut self) -> &mut [Node] {
        &mut self.child
    }
}

/// Two children side by side (or stacked) with a draggable divider.
pub struct Splitter {
    pub children: [Node; 2],
    pub vertical: bool,
    /// Size of the first child in pixels.
    pub pos: i32,
    drag: Option<(i32, i32)>,
    r: Rect,
}

const DIV: i32 = 5;

impl Splitter {
    pub fn new(vertical: bool, first: Node, second: Node, pos: i32) -> Splitter {
        Splitter {
            children: [first, second],
            vertical,
            pos,
            drag: None,
            r: Rect::default(),
        }
    }

    fn divider(&self) -> Rect {
        if self.vertical {
            Rect::new(self.r.x, self.r.y + self.pos, self.r.w, DIV)
        } else {
            Rect::new(self.r.x + self.pos, self.r.y, DIV, self.r.h)
        }
    }
}

impl Widget for Splitter {
    fn measure(&self, t: &Theme) -> Size {
        let (a, b) = (self.children[0].measure(t), self.children[1].measure(t));
        if self.vertical {
            size(a.w.max(b.w), a.h + b.h + DIV)
        } else {
            size(a.w + b.w + DIV, a.h.max(b.h))
        }
    }

    fn layout(&mut self, r: Rect, t: &Theme) {
        self.r = r;
        let total = if self.vertical { r.h } else { r.w };
        self.pos = self.pos.clamp(40.min(total / 2), (total - DIV - 40).max(0));
        let (a, b) = if self.vertical {
            (
                Rect::new(r.x, r.y, r.w, self.pos),
                Rect::new(r.x, r.y + self.pos + DIV, r.w, r.h - self.pos - DIV),
            )
        } else {
            (
                Rect::new(r.x, r.y, self.pos, r.h),
                Rect::new(r.x + self.pos + DIV, r.y, r.w - self.pos - DIV, r.h),
            )
        };
        self.children[0].set_rect(a, t);
        self.children[1].set_rect(b, t);
    }

    fn paint(&self, c: &mut Canvas, _r: Rect, p: &Paint) {
        let d = self.divider();
        c.fill_rect(d, p.theme.window);
        let mid = if self.vertical {
            Rect::new(d.x + d.w / 2 - 10, d.y + 2, 20, 1)
        } else {
            Rect::new(d.x + 2, d.y + d.h / 2 - 10, 1, 20)
        };
        c.fill_rect(mid, p.theme.border_strong);
    }

    fn cursor(&self, x: i32, y: i32, _r: Rect) -> u8 {
        if self.divider().contains(x, y) {
            if self.vertical {
                cursor::RESIZE_V
            } else {
                cursor::RESIZE_H
            }
        } else {
            cursor::ARROW
        }
    }

    fn event(&mut self, e: &Event, r: Rect, cx: &mut Cx) -> bool {
        match *e {
            Event::Down { x, y, .. } if self.divider().contains(x, y) => {
                self.drag = Some((if self.vertical { y } else { x }, self.pos));
                cx.capture();
                true
            }
            Event::Move { x, y, buttons } if self.drag.is_some() => {
                if buttons == 0 {
                    self.drag = None;
                    return true;
                }
                let (start, orig) = self.drag.unwrap();
                self.pos = orig + if self.vertical { y } else { x } - start;
                let t = cx.theme.clone();
                self.layout(r, &t);
                cx.repaint();
                true
            }
            Event::Up { .. } => self.drag.take().is_some(),
            _ => false,
        }
    }

    fn children(&self) -> &[Node] {
        &self.children
    }

    fn children_mut(&mut self) -> &mut [Node] {
        &mut self.children
    }
}

/// Pages on top of each other; only `current` is shown.
pub struct Stack {
    pub children: Vec<Node>,
    pub current: usize,
}

impl Stack {
    pub fn new(children: Vec<Node>) -> Stack {
        let mut s = Stack {
            children,
            current: 0,
        };
        s.show(0);
        s
    }

    pub fn show(&mut self, i: usize) {
        self.current = i.min(self.children.len().saturating_sub(1));
        for (k, c) in self.children.iter_mut().enumerate() {
            c.visible = k == self.current;
        }
    }
}

impl Widget for Stack {
    fn measure(&self, t: &Theme) -> Size {
        self.children.iter().fold(Size::default(), |a, c| {
            let mut c2 = c.widget.measure(t);
            c2.w = c2.w.max(c.min.w);
            c2.h = c2.h.max(c.min.h);
            size(a.w.max(c2.w), a.h.max(c2.h))
        })
    }

    fn layout(&mut self, r: Rect, t: &Theme) {
        for c in &mut self.children {
            c.set_rect(r, t);
        }
    }

    fn paint(&self, _: &mut Canvas, _: Rect, _: &Paint) {}

    fn children(&self) -> &[Node] {
        &self.children
    }

    fn children_mut(&mut self) -> &mut [Node] {
        &mut self.children
    }
}
