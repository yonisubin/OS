//! Menus, drop-down lists, menu bars and tabs.

use crate::*;
use alloc::string::String;
use alloc::vec::Vec;
use gfx::font::{SANS, SANS_BOLD};

/// An entry of a menu or drop-down list.
#[derive(Clone, Debug, Default)]
pub struct MenuItem {
    pub label: String,
    /// Shortcut text shown on the right (e.g. "Ctrl+S").
    pub shortcut: String,
    /// Emitted as `Action::Command` when chosen.
    pub command: u32,
    pub enabled: bool,
    pub checked: Option<bool>,
    pub separator: bool,
}

impl MenuItem {
    pub fn new(label: &str, command: u32) -> MenuItem {
        MenuItem {
            label: String::from(label),
            command,
            enabled: true,
            ..Default::default()
        }
    }
    pub fn key(mut self, shortcut: &str) -> MenuItem {
        self.shortcut = String::from(shortcut);
        self
    }
    pub fn checked(mut self, on: bool) -> MenuItem {
        self.checked = Some(on);
        self
    }
    pub fn disabled(mut self) -> MenuItem {
        self.enabled = false;
        self
    }
    pub fn separator() -> MenuItem {
        MenuItem {
            separator: true,
            ..Default::default()
        }
    }
    pub fn height(&self, t: &Theme) -> i32 {
        if self.separator {
            9
        } else {
            t.row_h + 4
        }
    }
}

/// A drop-down choice.
pub struct ComboBox {
    pub options: Vec<String>,
    pub selected: usize,
}

impl ComboBox {
    pub fn new(options: &[&str], selected: usize) -> ComboBox {
        ComboBox {
            options: options.iter().map(|s| String::from(*s)).collect(),
            selected,
        }
    }

    pub fn value(&self) -> &str {
        self.options.get(self.selected).map_or("", |s| s.as_str())
    }

    fn set(&mut self, i: usize, cx: &mut Cx) {
        if i < self.options.len() && i != self.selected {
            self.selected = i;
            cx.emit(Action::Selected(cx.id, i));
        }
        cx.repaint();
    }
}

impl Widget for ComboBox {
    fn measure(&self, t: &Theme) -> Size {
        let w = self
            .options
            .iter()
            .map(|o| SANS.width(o) as i32)
            .max()
            .unwrap_or(40);
        size(w + 44, t.control_h)
    }

    fn paint(&self, c: &mut Canvas, r: Rect, p: &Paint) {
        let t = p.theme;
        c.fill_round_rect(
            r,
            t.radius,
            if p.hovered || p.focused {
                t.border_strong
            } else {
                t.border
            },
        );
        c.fill_round_rect(r.inset(1), t.radius - 1, t.button);
        c.text_clipped(
            SANS,
            Rect::new(r.x + 10, r.y, r.w - 34, r.h),
            self.value(),
            if p.enabled { t.text } else { t.text_disabled },
        );
        c.text(
            SANS,
            r.right() - 22,
            r.y + (r.h - 16) / 2,
            "▼",
            t.text_muted,
        );
    }

    fn focusable(&self) -> bool {
        true
    }

    fn event(&mut self, e: &Event, r: Rect, cx: &mut Cx) -> bool {
        match *e {
            Event::Down {
                button: button::LEFT,
                ..
            }
            | Event::Key { code: 57 | 28, .. } => {
                let items = self
                    .options
                    .iter()
                    .enumerate()
                    .map(|(i, o)| MenuItem::new(o, i as u32).checked(i == self.selected))
                    .collect();
                cx.open_popup(items, r, Some(self.selected));
                true
            }
            Event::Key { code: 103, .. } => {
                self.set(self.selected.saturating_sub(1), cx);
                true
            }
            Event::Key { code: 108, .. } => {
                self.set(self.selected + 1, cx);
                true
            }
            Event::Wheel { delta, .. } => {
                let i = if delta > 0 {
                    self.selected.saturating_sub(1)
                } else {
                    self.selected + 1
                };
                self.set(i, cx);
                true
            }
            _ => false,
        }
    }

    fn popup_result(&mut self, choice: Option<usize>, cx: &mut Cx) {
        if let Some(i) = choice {
            self.set(i, cx);
        }
    }
}

/// A menu bar: titles that open menus; chosen items emit their command.
pub struct MenuBar {
    pub menus: Vec<(String, Vec<MenuItem>)>,
    open: Option<usize>,
}

impl MenuBar {
    pub fn new(menus: Vec<(&str, Vec<MenuItem>)>) -> MenuBar {
        MenuBar {
            menus: menus
                .into_iter()
                .map(|(t, m)| (String::from(t), m))
                .collect(),
            open: None,
        }
    }

    fn title_rects(&self, r: Rect) -> Vec<Rect> {
        let mut x = r.x + 4;
        self.menus
            .iter()
            .map(|(t, _)| {
                let w = SANS.width(t) as i32 + 20;
                let rr = Rect::new(x, r.y, w, r.h);
                x += w;
                rr
            })
            .collect()
    }

    /// Opens menu `i` (keyboard access, e.g. F10).
    pub fn open_menu(&mut self, i: usize, r: Rect, cx: &mut Cx) {
        if let Some((_, items)) = self.menus.get(i) {
            self.open = Some(i);
            let tr = self.title_rects(r)[i];
            cx.open_popup(items.clone(), tr, None);
        }
    }
}

impl Widget for MenuBar {
    fn measure(&self, _t: &Theme) -> Size {
        size(100, 26)
    }

    fn paint(&self, c: &mut Canvas, r: Rect, p: &Paint) {
        let t = p.theme;
        c.fill_rect(r, t.window);
        c.fill_rect(Rect::new(r.x, r.bottom() - 1, r.w, 1), t.border);
        for (i, tr) in self.title_rects(r).iter().enumerate() {
            let open = self.open == Some(i);
            if open {
                c.fill_round_rect(tr.inset(2), 3, t.accent);
            }
            c.text_centered(
                SANS,
                *tr,
                &self.menus[i].0,
                if open { t.on_accent } else { t.text },
            );
        }
    }

    fn focusable(&self) -> bool {
        false
    }

    fn event(&mut self, e: &Event, r: Rect, cx: &mut Cx) -> bool {
        if let Event::Down {
            x,
            y,
            button: button::LEFT,
            ..
        } = *e
        {
            if let Some(i) = self.title_rects(r).iter().position(|tr| tr.contains(x, y)) {
                self.open_menu(i, r, cx);
                cx.repaint();
                return true;
            }
        }
        false
    }

    fn popup_result(&mut self, choice: Option<usize>, cx: &mut Cx) {
        if let (Some(m), Some(i)) = (self.open, choice) {
            if let Some(it) = self.menus.get(m).and_then(|(_, items)| items.get(i)) {
                cx.emit(Action::Command(it.command));
            }
        }
        self.open = None;
        cx.repaint();
    }
}

/// Tabs above stacked pages.
pub struct Tabs {
    pub titles: Vec<String>,
    pub pages: [Node; 1],
    /// Tabs show a close button (`Action::Command(close_command + index)`).
    pub closable: Option<u32>,
}

const TAB_H: i32 = 30;

impl Tabs {
    pub fn new(pages: Vec<(&str, Node)>) -> Tabs {
        let titles = pages.iter().map(|(t, _)| String::from(*t)).collect();
        let nodes = pages.into_iter().map(|(_, n)| n).collect();
        Tabs {
            titles,
            pages: [anon(Stack::new(nodes))],
            closable: None,
        }
    }

    pub fn current(&self) -> usize {
        self.stack().current
    }

    fn stack(&self) -> &Stack {
        self.pages[0]
            .widget
            .as_ref()
            .as_any()
            .downcast_ref::<Stack>()
            .unwrap()
    }

    fn stack_mut(&mut self) -> &mut Stack {
        self.pages[0]
            .widget
            .as_mut()
            .as_any_mut()
            .downcast_mut::<Stack>()
            .unwrap()
    }

    pub fn show(&mut self, i: usize) {
        self.stack_mut().show(i);
    }

    pub fn add(&mut self, title: &str, page: Node) {
        self.titles.push(String::from(title));
        self.stack_mut().children.push(page);
        let n = self.titles.len() - 1;
        self.show(n);
    }

    pub fn remove(&mut self, i: usize) {
        if i < self.titles.len() {
            self.titles.remove(i);
            let s = self.stack_mut();
            s.children.remove(i);
            let cur = s.current.min(s.children.len().saturating_sub(1));
            s.show(cur);
        }
    }

    /// Page `i` (to reach widgets inside with `Ui::get`, give them ids).
    pub fn page(&self, i: usize) -> Option<&Node> {
        self.stack().children.get(i)
    }

    fn tab_rects(&self, r: Rect) -> Vec<Rect> {
        let mut x = r.x + 6;
        self.titles
            .iter()
            .map(|t| {
                let w =
                    SANS_BOLD.width(t) as i32 + 28 + if self.closable.is_some() { 18 } else { 0 };
                let rr = Rect::new(x, r.y + 4, w, TAB_H - 4);
                x += w + 2;
                rr
            })
            .collect()
    }
}

impl Widget for Tabs {
    fn measure(&self, t: &Theme) -> Size {
        let s = self.pages[0].measure(t);
        size(s.w, s.h + TAB_H)
    }

    fn layout(&mut self, r: Rect, t: &Theme) {
        self.pages[0].set_rect(Rect::new(r.x, r.y + TAB_H, r.w, r.h - TAB_H), t);
    }

    fn paint(&self, c: &mut Canvas, r: Rect, p: &Paint) {
        let t = p.theme;
        c.fill_rect(Rect::new(r.x, r.y, r.w, TAB_H), t.window);
        c.fill_rect(Rect::new(r.x, r.y + TAB_H - 1, r.w, 1), t.border);
        let cur = self.current();
        for (i, tr) in self.tab_rects(r).iter().enumerate() {
            let sel = i == cur;
            if sel {
                c.fill_rect(*tr, t.border);
                c.fill_rect(Rect::new(tr.x + 1, tr.y + 1, tr.w - 2, tr.h), t.panel);
                c.fill_rect(Rect::new(tr.x + 1, tr.y, tr.w - 2, 2), t.accent);
            }
            let font = if sel { SANS_BOLD } else { SANS };
            c.text(
                font,
                tr.x + 14,
                tr.y + (tr.h - 16) / 2,
                &self.titles[i],
                if sel { t.text } else { t.text_muted },
            );
            if self.closable.is_some() {
                c.text(
                    SANS,
                    tr.right() - 20,
                    tr.y + (tr.h - 16) / 2,
                    "×",
                    t.text_muted,
                );
            }
        }
    }

    fn event(&mut self, e: &Event, r: Rect, cx: &mut Cx) -> bool {
        if let Event::Down {
            x,
            y,
            button: button::LEFT,
            ..
        } = *e
        {
            if y >= r.y + TAB_H {
                return false;
            }
            if let Some(i) = self.tab_rects(r).iter().position(|tr| tr.contains(x, y)) {
                let tr = self.tab_rects(r)[i];
                if let (Some(base), true) = (self.closable, x >= tr.right() - 22) {
                    cx.emit(Action::Command(base + i as u32));
                } else if i != self.current() {
                    self.show(i);
                    cx.emit(Action::Selected(cx.id, i));
                    cx.relayout();
                }
                return true;
            }
        }
        if let Event::Key {
            code: 15, mods: m, ..
        } = *e
        {
            if m & mods::CTRL != 0 && !self.titles.is_empty() {
                let n = self.titles.len();
                let next = if m & mods::SHIFT != 0 {
                    (self.current() + n - 1) % n
                } else {
                    (self.current() + 1) % n
                };
                self.show(next);
                cx.emit(Action::Selected(cx.id, next));
                cx.relayout();
                return true;
            }
        }
        false
    }

    fn children(&self) -> &[Node] {
        &self.pages
    }

    fn children_mut(&mut self) -> &mut [Node] {
        &mut self.pages
    }
}
