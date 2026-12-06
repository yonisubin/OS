//! Lists, trees and tables.

use crate::*;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use gfx::font::{SANS, SANS_BOLD};
use gfx::{Color, Surface};

const BAR: i32 = 12;

/// One row of a list.
#[derive(Clone, Default)]
pub struct ListItem {
    pub text: String,
    pub detail: String,
    /// A coloured square as icon.
    pub color: Option<Color>,
    /// An image icon (drawn instead of `color`).
    pub icon: Option<Surface>,
    pub bold: bool,
    /// Free for the program (e.g. an index into its own data).
    pub data: u64,
}

impl ListItem {
    pub fn new(text: &str) -> ListItem {
        ListItem {
            text: String::from(text),
            ..Default::default()
        }
    }
    pub fn detail(mut self, d: &str) -> ListItem {
        self.detail = String::from(d);
        self
    }
    pub fn color(mut self, c: Color) -> ListItem {
        self.color = Some(c);
        self
    }
    pub fn bold(mut self) -> ListItem {
        self.bold = true;
        self
    }
    pub fn data(mut self, d: u64) -> ListItem {
        self.data = d;
        self
    }
}

/// Scroll state shared by the row-based views.
#[derive(Default, Clone, Copy)]
struct Rows {
    top: usize,
    visible: usize,
    drag: Option<i32>,
}

impl Rows {
    fn max_top(&self, n: usize) -> usize {
        n.saturating_sub(self.visible)
    }
    fn reveal(&mut self, i: usize) {
        if i < self.top {
            self.top = i;
        } else if self.visible > 0 && i >= self.top + self.visible {
            self.top = i + 1 - self.visible;
        }
    }
    fn wheel(&mut self, delta: i32, n: usize) {
        self.top = if delta > 0 {
            self.top.saturating_sub(3 * delta as usize)
        } else {
            (self.top + 3 * delta.unsigned_abs() as usize).min(self.max_top(n))
        };
    }
    fn paint_bar(&self, c: &mut Canvas, area: Rect, n: usize, t: &Theme) {
        if n <= self.visible {
            return;
        }
        let track = Rect::new(area.right() - BAR, area.y, BAR, area.h);
        c.fill_rect(track, t.track);
        let h = ((track.h as i64 * self.visible as i64 / n as i64) as i32).max(20);
        let range = self.max_top(n).max(1);
        let y = track.y + ((track.h - h) as i64 * self.top as i64 / range as i64) as i32;
        c.fill_round_rect(Rect::new(track.x + 2, y, BAR - 4, h), 3, t.border_strong);
    }
    /// Handles a press on the scroll bar; returns true if it was there.
    fn bar_down(&mut self, x: i32, y: i32, area: Rect, n: usize) -> bool {
        if n <= self.visible || x < area.right() - BAR {
            return false;
        }
        self.drag = Some(y);
        self.bar_move(y, area, n);
        true
    }
    fn bar_move(&mut self, y: i32, area: Rect, n: usize) {
        let frac = (y - area.y).clamp(0, area.h) as i64;
        self.top = ((frac * (self.max_top(n) as i64 + 1)) / area.h.max(1) as i64) as usize;
        self.top = self.top.min(self.max_top(n));
    }
}

fn paint_item(
    c: &mut Canvas,
    row: Rect,
    it: &ListItem,
    sel: bool,
    indent: i32,
    t: &Theme,
    active: bool,
) {
    if sel {
        c.fill_rect(row, if active { t.selection } else { t.hover });
    }
    let mut x = row.x + 8 + indent;
    if let Some(img) = &it.icon {
        c.blit_alpha(&img.view(), x, row.y + (row.h - img.height as i32) / 2);
        x += img.width as i32 + 6;
    } else if let Some(col) = it.color {
        c.fill_round_rect(Rect::new(x, row.y + (row.h - 14) / 2, 14, 14), 3, col);
        x += 22;
    }
    let dw = if it.detail.is_empty() {
        0
    } else {
        SANS.width(&it.detail) as i32 + 12
    };
    let font = if it.bold { SANS_BOLD } else { SANS };
    c.text_clipped(
        font,
        Rect::new(x, row.y, row.right() - x - dw - 4, row.h),
        &it.text,
        t.text,
    );
    if dw > 0 {
        c.text_clipped(
            SANS,
            Rect::new(row.right() - dw, row.y, dw - 4, row.h),
            &it.detail,
            t.text_muted,
        );
    }
}

/// A scrollable list. Single selection by default; `multi` allows
/// Ctrl/Shift selection of several rows.
pub struct ListView {
    pub items: Vec<ListItem>,
    /// The current row (keyboard cursor).
    pub selected: Option<usize>,
    pub marked: Vec<bool>,
    pub multi: bool,
    pub row_h: i32,
    /// Dragging rows emits `Action::DragStart`.
    pub draggable: bool,
    rows: Rows,
    anchor: usize,
    /// Left press on a row that may become a drag: (x, y, row).
    press: Option<(i32, i32, usize)>,
}

impl ListView {
    pub fn new(items: Vec<ListItem>) -> ListView {
        let n = items.len();
        ListView {
            items,
            selected: None,
            marked: vec![false; n],
            multi: false,
            row_h: 0,
            draggable: false,
            rows: Rows::default(),
            anchor: 0,
            press: None,
        }
    }

    /// Rows can be dragged (`Action::DragStart`).
    pub fn draggable(mut self) -> ListView {
        self.draggable = true;
        self
    }

    pub fn multi(mut self) -> ListView {
        self.multi = true;
        self
    }

    pub fn set_items(&mut self, items: Vec<ListItem>) {
        self.marked = vec![false; items.len()];
        self.items = items;
        self.selected = None;
        self.rows.top = 0;
    }

    /// Selected rows (marked rows, or the current one).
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
            if let Some(m) = self.marked.get_mut(i) {
                *m = true;
            }
            self.rows.reveal(i);
            self.anchor = i;
        }
    }

    fn rh(&self, t: &Theme) -> i32 {
        if self.row_h > 0 {
            self.row_h
        } else {
            t.row_h
        }
    }

    fn pick(&mut self, i: usize, mods_: u8) {
        if self.multi && mods_ & mods::CTRL != 0 {
            if let Some(m) = self.marked.get_mut(i) {
                *m = !*m;
            }
            self.anchor = i;
        } else if self.multi && mods_ & mods::SHIFT != 0 {
            let (a, b) = (self.anchor.min(i), self.anchor.max(i));
            for (k, m) in self.marked.iter_mut().enumerate() {
                *m = k >= a && k <= b;
            }
        } else {
            self.marked.iter_mut().for_each(|m| *m = false);
            if let Some(m) = self.marked.get_mut(i) {
                *m = true;
            }
            self.anchor = i;
        }
        self.selected = Some(i);
        self.rows.reveal(i);
    }
}

impl Widget for ListView {
    fn measure(&self, t: &Theme) -> Size {
        size(180, self.rh(t) * 6)
    }

    fn layout(&mut self, r: Rect, t: &Theme) {
        self.rows.visible = (r.h / self.rh(t)).max(1) as usize;
        self.rows.top = self.rows.top.min(self.rows.max_top(self.items.len()));
    }

    fn paint(&self, c: &mut Canvas, r: Rect, p: &Paint) {
        let t = p.theme;
        c.fill_rect(r, t.panel);
        let rh = self.rh(t);
        let saved = c.push_clip(r);
        let bar = if self.items.len() > self.rows.visible {
            BAR
        } else {
            0
        };
        for i in 0..=self.rows.visible {
            let idx = self.rows.top + i;
            let Some(it) = self.items.get(idx) else { break };
            let row = Rect::new(r.x, r.y + i as i32 * rh, r.w - bar, rh);
            let sel =
                self.marked.get(idx) == Some(&true) || (!self.multi && self.selected == Some(idx));
            paint_item(c, row, it, sel, 0, t, p.focused || !p.active);
            if p.focused && self.selected == Some(idx) && self.multi {
                c.stroke_rect(row.inset(1), t.focus_ring);
            }
        }
        c.restore(saved);
        self.rows.paint_bar(c, r, self.items.len(), t);
    }

    fn focusable(&self) -> bool {
        true
    }

    fn event(&mut self, e: &Event, r: Rect, cx: &mut Cx) -> bool {
        let rh = self.rh(cx.theme);
        let n = self.items.len();
        let before = (self.selected, self.rows.top);
        match *e {
            Event::Down {
                x,
                y,
                button: b,
                clicks,
            } => {
                if self.rows.bar_down(x, y, r, n) {
                    cx.capture();
                } else {
                    let i = self.rows.top + ((y - r.y) / rh) as usize;
                    if i < n {
                        let marked = self.marked.get(i) == Some(&true);
                        if b == button::LEFT && self.draggable && clicks == 1 {
                            self.press = Some((x, y, i));
                            cx.capture();
                        }
                        if marked && (b == button::RIGHT || self.press.is_some()) {
                            // Keep the selection for a context menu or a
                            // drag of several rows.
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
                }
            }
            Event::Move { y, buttons, .. } if self.rows.drag.is_some() => {
                if buttons == 0 {
                    self.rows.drag = None;
                } else {
                    self.rows.bar_move(y, r, n);
                }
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
                self.rows.drag = None;
                // A click (not a drag) on a selected row selects just it.
                if let Some((_, _, i)) = self.press.take() {
                    if self.marked.iter().filter(|m| **m).count() > 1 {
                        self.pick(i, 0);
                        cx.emit(Action::Selected(cx.id, i));
                    }
                }
            }
            Event::Wheel { delta, .. } => self.rows.wheel(delta, n),
            Event::Key { code, ch, mods: m } => {
                if n == 0 {
                    return false;
                }
                let cur = self.selected.unwrap_or(0);
                let page = self.rows.visible.max(1);
                let target = match code {
                    103 => Some(cur.saturating_sub(1)),
                    108 => Some(if self.selected.is_none() {
                        0
                    } else {
                        (cur + 1).min(n - 1)
                    }),
                    104 => Some(cur.saturating_sub(page)),
                    109 => Some((cur + page).min(n - 1)),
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
                    _ => {
                        // Type-ahead: next item starting with the letter.
                        let c = ch
                            .filter(|c| c.is_alphanumeric())
                            .and_then(|c| c.to_lowercase().next());
                        c.and_then(|c| {
                            (1..=n).map(|k| (cur + k) % n).find(|&i| {
                                self.items[i]
                                    .text
                                    .chars()
                                    .next()
                                    .and_then(|f| f.to_lowercase().next())
                                    == Some(c)
                            })
                        })
                    }
                };
                let Some(tg) = target else { return false };
                self.pick(tg, m & mods::SHIFT);
                cx.emit(Action::Selected(cx.id, tg));
            }
            _ => return false,
        }
        if (self.selected, self.rows.top) != before || matches!(e, Event::Down { .. }) {
            cx.repaint();
        }
        true
    }
}

// ---------------------------------------------------------------------------

/// A node of a tree.
#[derive(Clone, Default)]
pub struct TreeItem {
    pub item: ListItem,
    pub children: Vec<TreeItem>,
    pub expanded: bool,
    /// Show an expander even without children (loaded on demand).
    pub expandable: bool,
}

impl TreeItem {
    pub fn new(text: &str) -> TreeItem {
        TreeItem {
            item: ListItem::new(text),
            ..Default::default()
        }
    }
    pub fn with(mut self, children: Vec<TreeItem>) -> TreeItem {
        self.children = children;
        self
    }
}

/// A tree of expandable items. `Selected`/`Activated` carry the index in
/// the visible (flattened) list; `path_of` turns it into a path.
pub struct TreeView {
    pub roots: Vec<TreeItem>,
    pub selected: Option<usize>,
    rows: Rows,
}

impl TreeView {
    pub fn new(roots: Vec<TreeItem>) -> TreeView {
        TreeView {
            roots,
            selected: None,
            rows: Rows::default(),
        }
    }

    /// Visible rows: (path, depth).
    pub fn flat(&self) -> Vec<(Vec<usize>, usize)> {
        fn walk(items: &[TreeItem], path: &mut Vec<usize>, out: &mut Vec<(Vec<usize>, usize)>) {
            for (i, it) in items.iter().enumerate() {
                path.push(i);
                out.push((path.clone(), path.len() - 1));
                if it.expanded {
                    walk(&it.children, path, out);
                }
                path.pop();
            }
        }
        let mut out = Vec::new();
        walk(&self.roots, &mut Vec::new(), &mut out);
        out
    }

    pub fn item(&self, path: &[usize]) -> Option<&TreeItem> {
        let mut items = &self.roots;
        let mut it = None;
        for &i in path {
            let x = items.get(i)?;
            items = &x.children;
            it = Some(x);
        }
        it
    }

    pub fn item_mut(&mut self, path: &[usize]) -> Option<&mut TreeItem> {
        let (first, rest) = path.split_first()?;
        let mut it = self.roots.get_mut(*first)?;
        for &i in rest {
            it = it.children.get_mut(i)?;
        }
        Some(it)
    }

    pub fn path_of(&self, row: usize) -> Option<Vec<usize>> {
        self.flat().get(row).map(|(p, _)| p.clone())
    }

    pub fn selected_path(&self) -> Option<Vec<usize>> {
        self.path_of(self.selected?)
    }

    fn toggle(&mut self, row: usize, cx: &mut Cx) {
        if let Some(p) = self.path_of(row) {
            if let Some(it) = self.item_mut(&p) {
                if !it.children.is_empty() || it.expandable {
                    it.expanded = !it.expanded;
                    let e = it.expanded;
                    cx.emit(Action::Toggled(cx.id, e));
                }
            }
        }
    }
}

impl Widget for TreeView {
    fn measure(&self, t: &Theme) -> Size {
        size(180, t.row_h * 6)
    }

    fn layout(&mut self, r: Rect, t: &Theme) {
        self.rows.visible = (r.h / t.row_h).max(1) as usize;
    }

    fn paint(&self, c: &mut Canvas, r: Rect, p: &Paint) {
        let t = p.theme;
        c.fill_rect(r, t.panel);
        let flat = self.flat();
        let saved = c.push_clip(r);
        let bar = if flat.len() > self.rows.visible {
            BAR
        } else {
            0
        };
        for i in 0..=self.rows.visible {
            let idx = self.rows.top + i;
            let Some((path, depth)) = flat.get(idx) else {
                break;
            };
            let it = self.item(path).unwrap();
            let row = Rect::new(r.x, r.y + i as i32 * t.row_h, r.w - bar, t.row_h);
            let indent = *depth as i32 * 16 + 14;
            paint_item(
                c,
                row,
                &it.item,
                self.selected == Some(idx),
                indent,
                t,
                p.focused || !p.active,
            );
            if !it.children.is_empty() || it.expandable {
                let ex = row.x + 6 + *depth as i32 * 16;
                let s = if it.expanded { "▼" } else { "▶" };
                c.text(SANS, ex, row.y + (row.h - 16) / 2, s, t.text_muted);
            }
        }
        c.restore(saved);
        self.rows.paint_bar(c, r, flat.len(), t);
    }

    fn focusable(&self) -> bool {
        true
    }

    fn event(&mut self, e: &Event, r: Rect, cx: &mut Cx) -> bool {
        let rh = cx.theme.row_h;
        let n = self.flat().len();
        match *e {
            Event::Down {
                x,
                y,
                button: b,
                clicks,
            } => {
                if self.rows.bar_down(x, y, r, n) {
                    cx.capture();
                } else {
                    let i = self.rows.top + ((y - r.y) / rh) as usize;
                    if i < n {
                        let depth = self.flat()[i].1 as i32;
                        let ex = r.x + 4 + depth * 16;
                        self.selected = Some(i);
                        cx.emit(Action::Selected(cx.id, i));
                        if (x >= ex && x < ex + 14) || clicks == 2 {
                            self.toggle(i, cx);
                            if clicks == 2 && b == button::LEFT {
                                cx.emit(Action::Activated(cx.id, i));
                            }
                        }
                    }
                }
            }
            Event::Move { y, buttons, .. } if self.rows.drag.is_some() => {
                if buttons == 0 {
                    self.rows.drag = None;
                } else {
                    self.rows.bar_move(y, r, n);
                }
            }
            Event::Up { .. } => self.rows.drag = None,
            Event::Wheel { delta, .. } => self.rows.wheel(delta, n),
            Event::Key { code, .. } => {
                if n == 0 {
                    return false;
                }
                let cur = self.selected.unwrap_or(0);
                match code {
                    103 => self.selected = Some(cur.saturating_sub(1)),
                    108 => self.selected = Some((cur + 1).min(n - 1)),
                    106 | 105 => {
                        let open = self
                            .path_of(cur)
                            .and_then(|p| self.item(&p).map(|i| i.expanded));
                        if open == Some(code == 105) {
                            self.toggle(cur, cx);
                        }
                    }
                    28 => cx.emit(Action::Activated(cx.id, cur)),
                    _ => return false,
                }
                if let Some(s) = self.selected {
                    self.rows.reveal(s);
                    if code == 103 || code == 108 {
                        cx.emit(Action::Selected(cx.id, s));
                    }
                }
            }
            _ => return false,
        }
        cx.repaint();
        true
    }
}

// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct Column {
    pub title: String,
    pub width: i32,
    pub right: bool,
    /// Sort numerically (by the leading number) instead of as text.
    pub numeric: bool,
}

impl Column {
    pub fn new(title: &str, width: i32) -> Column {
        Column {
            title: String::from(title),
            width,
            right: false,
            numeric: false,
        }
    }
    pub fn numeric(mut self) -> Column {
        self.numeric = true;
        self.right = true;
        self
    }
}

/// A table with a header: click a header to sort, drag its edge to resize.
pub struct TableView {
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<String>>,
    /// Free for the program, one per row (kept in step when sorting).
    pub data: Vec<u64>,
    pub selected: Option<usize>,
    pub sort: Option<(usize, bool)>,
    scroll: Rows,
    resize: Option<(usize, i32, i32)>,
}

const HEADER: i32 = 24;

fn leading_number(s: &str) -> f64 {
    let t: String = s
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
        .collect();
    t.parse().unwrap_or(0.0)
}

impl TableView {
    pub fn new(columns: Vec<Column>) -> TableView {
        TableView {
            columns,
            rows: Vec::new(),
            data: Vec::new(),
            selected: None,
            sort: None,
            scroll: Rows::default(),
            resize: None,
        }
    }

    /// Replaces the rows, keeping the sort order and the selected data.
    pub fn set_rows(&mut self, rows: Vec<Vec<String>>, data: Vec<u64>) {
        let keep = self.selected.and_then(|i| self.data.get(i).copied());
        self.rows = rows;
        self.data = data;
        self.data.resize(self.rows.len(), 0);
        self.apply_sort();
        self.selected = keep.and_then(|d| self.data.iter().position(|&x| x == d));
        self.scroll.top = self.scroll.top.min(self.scroll.max_top(self.rows.len()));
    }

    pub fn selected_data(&self) -> Option<u64> {
        self.data.get(self.selected?).copied()
    }

    fn apply_sort(&mut self) {
        let Some((col, desc)) = self.sort else { return };
        let numeric = self.columns.get(col).is_some_and(|c| c.numeric);
        let mut idx: Vec<usize> = (0..self.rows.len()).collect();
        idx.sort_by(|&a, &b| {
            let (x, y) = (
                self.rows[a].get(col).map_or("", |s| s.as_str()),
                self.rows[b].get(col).map_or("", |s| s.as_str()),
            );
            let o = if numeric {
                leading_number(x)
                    .partial_cmp(&leading_number(y))
                    .unwrap_or(core::cmp::Ordering::Equal)
            } else {
                x.to_lowercase().cmp(&y.to_lowercase())
            };
            if desc {
                o.reverse()
            } else {
                o
            }
        });
        self.rows = idx.iter().map(|&i| self.rows[i].clone()).collect();
        self.data = idx.iter().map(|&i| self.data[i]).collect();
    }

    fn col_x(&self, r: Rect) -> Vec<i32> {
        let mut xs = Vec::new();
        let mut x = r.x;
        for c in &self.columns {
            xs.push(x);
            x += c.width;
        }
        xs.push(x);
        xs
    }
}

impl Widget for TableView {
    fn measure(&self, t: &Theme) -> Size {
        size(
            self.columns.iter().map(|c| c.width).sum::<i32>().max(160),
            HEADER + t.row_h * 6,
        )
    }

    fn layout(&mut self, r: Rect, t: &Theme) {
        self.scroll.visible = ((r.h - HEADER) / t.row_h).max(1) as usize;
    }

    fn paint(&self, c: &mut Canvas, r: Rect, p: &Paint) {
        let t = p.theme;
        c.fill_rect(r, t.panel);
        let xs = self.col_x(r);
        let head = Rect::new(r.x, r.y, r.w, HEADER);
        c.fill_rect(head, t.window);
        c.fill_rect(Rect::new(r.x, head.bottom() - 1, r.w, 1), t.border);
        for (i, col) in self.columns.iter().enumerate() {
            let cell = Rect::new(xs[i] + 6, r.y, col.width - 12, HEADER);
            let mut title = col.title.clone();
            if let Some((s, desc)) = self.sort {
                if s == i {
                    title.push_str(if desc { " ▼" } else { " ▲" });
                }
            }
            c.text_clipped(SANS_BOLD, cell, &title, t.text);
            c.fill_rect(Rect::new(xs[i + 1] - 1, r.y + 4, 1, HEADER - 8), t.border);
        }
        let body = Rect::new(r.x, r.y + HEADER, r.w, r.h - HEADER);
        let saved = c.push_clip(body);
        let bar = if self.rows.len() > self.scroll.visible {
            BAR
        } else {
            0
        };
        for i in 0..=self.scroll.visible {
            let idx = self.scroll.top + i;
            let Some(cells) = self.rows.get(idx) else {
                break;
            };
            let row = Rect::new(r.x, body.y + i as i32 * t.row_h, r.w - bar, t.row_h);
            if self.selected == Some(idx) {
                c.fill_rect(
                    row,
                    if p.focused || !p.active {
                        t.selection
                    } else {
                        t.hover
                    },
                );
            } else if idx % 2 == 1 {
                c.fill_rect(row, t.row_alt);
            }
            for (ci, col) in self.columns.iter().enumerate() {
                let s = cells.get(ci).map_or("", |s| s.as_str());
                let cell = Rect::new(xs[ci] + 6, row.y, col.width - 12, row.h);
                if col.right {
                    let w = SANS.width(s) as i32;
                    let x = (cell.right() - w).max(cell.x);
                    c.text_clipped(
                        SANS,
                        Rect::new(x, cell.y, cell.right() - x, cell.h),
                        s,
                        t.text,
                    );
                } else {
                    c.text_clipped(SANS, cell, s, t.text);
                }
            }
        }
        c.restore(saved);
        self.scroll.paint_bar(c, body, self.rows.len(), t);
    }

    fn focusable(&self) -> bool {
        true
    }

    fn cursor(&self, x: i32, y: i32, r: Rect) -> u8 {
        if y < r.y + HEADER && self.col_x(r).iter().skip(1).any(|&cx| (x - cx).abs() <= 3) {
            cursor::RESIZE_H
        } else {
            cursor::ARROW
        }
    }

    fn event(&mut self, e: &Event, r: Rect, cx: &mut Cx) -> bool {
        let rh = cx.theme.row_h;
        let n = self.rows.len();
        let body = Rect::new(r.x, r.y + HEADER, r.w, r.h - HEADER);
        match *e {
            Event::Down {
                x,
                y,
                button: b,
                clicks,
            } if y < r.y + HEADER => {
                let xs = self.col_x(r);
                if let Some(i) = (1..xs.len()).find(|&i| (x - xs[i]).abs() <= 3) {
                    self.resize = Some((i - 1, x, self.columns[i - 1].width));
                    cx.capture();
                } else if let Some(i) =
                    (0..self.columns.len()).find(|&i| x >= xs[i] && x < xs[i + 1])
                {
                    if b == button::LEFT {
                        let _ = clicks;
                        let desc = matches!(self.sort, Some((s, false)) if s == i);
                        self.sort = Some((i, desc));
                        let keep = self.selected_data();
                        self.apply_sort();
                        self.selected = keep.and_then(|d| self.data.iter().position(|&x| x == d));
                        cx.emit(Action::Changed(cx.id));
                    }
                }
            }
            Event::Move { x, buttons, .. } if self.resize.is_some() => {
                if buttons == 0 {
                    self.resize = None;
                } else if let Some((c, start, w)) = self.resize {
                    self.columns[c].width = (w + x - start).max(30);
                }
            }
            Event::Down {
                x,
                y,
                button: b,
                clicks,
            } => {
                if self.scroll.bar_down(x, y, body, n) {
                    cx.capture();
                } else {
                    let i = self.scroll.top + ((y - body.y) / rh).max(0) as usize;
                    if i < n {
                        self.selected = Some(i);
                        cx.emit(Action::Selected(cx.id, i));
                        if clicks == 2 && b == button::LEFT {
                            cx.emit(Action::Activated(cx.id, i));
                        }
                        if b == button::RIGHT {
                            cx.emit(Action::ContextMenu(cx.id, x, y));
                        }
                    }
                }
            }
            Event::Move { y, buttons, .. } if self.scroll.drag.is_some() => {
                if buttons == 0 {
                    self.scroll.drag = None;
                } else {
                    self.scroll.bar_move(y, body, n);
                }
            }
            Event::Up { .. } => {
                self.scroll.drag = None;
                self.resize = None;
            }
            Event::Wheel { delta, .. } => self.scroll.wheel(delta, n),
            Event::Key { code, .. } => {
                if n == 0 {
                    return false;
                }
                let cur = self.selected.unwrap_or(0);
                let page = self.scroll.visible.max(1);
                let s = match code {
                    103 => cur.saturating_sub(1),
                    108 => (cur + 1).min(n - 1),
                    104 => cur.saturating_sub(page),
                    109 => (cur + page).min(n - 1),
                    102 => 0,
                    107 => n - 1,
                    28 => {
                        cx.emit(Action::Activated(cx.id, cur));
                        return true;
                    }
                    _ => return false,
                };
                self.selected = Some(s);
                self.scroll.reveal(s);
                cx.emit(Action::Selected(cx.id, s));
            }
            _ => return false,
        }
        cx.repaint();
        true
    }
}
