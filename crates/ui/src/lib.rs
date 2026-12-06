//! Rux32 widget toolkit.
//!
//! A window's contents are a tree of [`Node`]s, each holding a [`Widget`].
//! [`Ui`] lays the tree out, routes input [`Event`]s (pointer capture,
//! hover, keyboard focus with Tab, shortcuts), shows pop-ups (menus,
//! drop-down lists) and tooltips, tracks damaged areas, and paints. Widgets
//! report what happened as [`Action`]s, which the program handles:
//!
//! ```ignore
//! let mut ui = Ui::new(column([
//!     node(NAME, TextField::new("")),
//!     node(OK, Button::new("OK")),
//! ]));
//! ui.resize(300, 100);
//! // feed events, then:
//! for a in ui.take_actions() { if a == Action::Clicked(OK) { ... } }
//! ```
//!
//! The crate draws with `gfx` and knows nothing about windows or the
//! window server, so it is tested on the host.

#![no_std]

extern crate alloc;

pub mod calendar;
pub mod config;
pub mod files;
pub mod icons;
pub mod layout;
pub mod lists;
pub mod menus;
pub mod text;
pub mod theme;
pub mod widgets;
pub mod wm;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::any::Any;
use gfx::font::SANS;
use gfx::{Canvas, Damage, Rect};
pub use icons::IconView;
pub use layout::{column, row, Flex, Grid, ScrollArea, Splitter, Stack};
pub use lists::{Column, ListItem, ListView, TableView, TreeItem, TreeView};
pub use menus::{ComboBox, MenuBar, MenuItem, Tabs};
pub use theme::Theme;
pub use widgets::*;

/// Widget identifier chosen by the program (0 = anonymous).
pub type Id = u32;

/// Anonymous nodes get ids from here up (programs use smaller ids).
pub const INTERNAL_IDS: Id = 0x8000_0000;

/// Modifier bits (same values as the window protocol).
pub mod mods {
    pub const SHIFT: u8 = 1;
    pub const CTRL: u8 = 2;
    pub const ALT: u8 = 4;
    pub const META: u8 = 8;
}

/// Mouse buttons.
pub mod button {
    pub const LEFT: u16 = 1;
    pub const RIGHT: u16 = 2;
    pub const MIDDLE: u16 = 4;
}

/// Pointer shapes (same values as the window protocol).
pub mod cursor {
    pub const ARROW: u8 = 0;
    pub const IBEAM: u8 = 1;
    pub const HAND: u8 = 2;
    pub const RESIZE_H: u8 = 3;
    pub const RESIZE_V: u8 = 4;
}

/// Input in window coordinates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Data dropped at (x, y).
    Drop {
        x: i32,
        y: i32,
        mime: String,
        data: Vec<u8>,
    },
    Move {
        x: i32,
        y: i32,
        buttons: u16,
    },
    /// `clicks`: 1, 2 (double click) or 3 (triple click).
    Down {
        x: i32,
        y: i32,
        button: u16,
        clicks: u8,
    },
    Up {
        x: i32,
        y: i32,
        button: u16,
    },
    /// Positive = away from the user (scroll up).
    Wheel {
        x: i32,
        y: i32,
        delta: i32,
    },
    Leave,
    /// A key press or auto-repeat (`code`: Linux key code).
    Key {
        code: u16,
        ch: Option<char>,
        mods: u8,
    },
    /// Text pasted from the clipboard into the focused widget.
    Paste(String),
}

/// What happened, for the program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Clicked(Id),
    Toggled(Id, bool),
    /// The value of the widget changed (read it with `Ui::get`).
    Changed(Id),
    /// Enter in a text field.
    Submitted(Id),
    Selected(Id, usize),
    /// Double click or Enter on an item.
    Activated(Id, usize),
    /// A menu item, shortcut or toolbar command.
    Command(u32),
    /// Right click on a widget that has no context menu, at (x, y).
    ContextMenu(Id, i32, i32),
    /// Copy this text to the clipboard (Ctrl+C / Ctrl+X in text widgets).
    Copy(String),
    /// The focused text widget wants the clipboard contents (Ctrl+V);
    /// answer with `Ui::paste`.
    PasteRequest(Id),
    /// Input on a `DrawArea`, in its own coordinates.
    Input(Id, Event),
    /// Text was selected with the mouse: make it the primary selection.
    Selection(String),
    /// Middle click in a text widget: answer with `Ui::paste` and the
    /// primary selection.
    PastePrimary(Id),
    /// The user started dragging from this widget (lists): the program
    /// calls `Window::start_drag` with the data.
    DragStart(Id),
    /// Data dropped on a widget that did not take it: (widget, mime, data).
    Dropped(Id, String, Vec<u8>),
}

/// Data types for `Event::Drop` (the same as `wsproto::mime`).
pub mod mime {
    pub const TEXT: &str = "text/plain";
    pub const URI_LIST: &str = "text/uri-list";
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Size {
    pub w: i32,
    pub h: i32,
}

pub const fn size(w: i32, h: i32) -> Size {
    Size { w, h }
}

/// Lets `Ui::get` find concrete widget types.
pub trait AsAny: Any {
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

impl<T: Any> AsAny for T {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// What a widget sees while painting.
pub struct Paint<'a> {
    pub theme: &'a Theme,
    pub id: Id,
    pub focused: bool,
    pub hovered: bool,
    pub pressed: bool,
    pub enabled: bool,
    /// The window has keyboard focus.
    pub active: bool,
}

/// Context for event handling.
pub struct Cx<'a> {
    pub theme: &'a Theme,
    pub id: Id,
    pub focused: bool,
    /// Modifier keys held during the event (`mods::*`).
    pub mods: u8,
    actions: &'a mut Vec<Action>,
    repaint: bool,
    relayout: bool,
    focus: Option<Id>,
    capture: bool,
    popup: Option<Popup>,
    cursor: Option<u8>,
}

impl Cx<'_> {
    pub fn emit(&mut self, a: Action) {
        self.actions.push(a);
    }
    /// Redraw this widget.
    pub fn repaint(&mut self) {
        self.repaint = true;
    }
    /// Sizes changed: lay the window out again.
    pub fn relayout(&mut self) {
        self.relayout = true;
        self.repaint = true;
    }
    pub fn request_focus(&mut self) {
        self.focus = Some(self.id);
    }
    /// Keep receiving pointer events until the button is released.
    pub fn capture(&mut self) {
        self.capture = true;
    }
    /// Opens a pop-up menu or list belonging to this widget.
    pub fn open_popup(&mut self, items: Vec<MenuItem>, anchor: Rect, selected: Option<usize>) {
        self.popup = Some(Popup {
            owner: self.id,
            items,
            anchor,
            rect: Rect::default(),
            hover: selected,
        });
    }
    pub fn set_cursor(&mut self, shape: u8) {
        self.cursor = Some(shape);
    }
}

/// A widget. Containers own child `Node`s and position them in `layout`.
pub trait Widget: AsAny {
    /// Preferred size.
    fn measure(&self, t: &Theme) -> Size;
    /// Called with the widget's new rectangle; containers lay out children.
    fn layout(&mut self, _r: Rect, _t: &Theme) {}
    /// Draws the widget in `r` (the canvas is clipped to the damage).
    fn paint(&self, c: &mut Canvas, r: Rect, p: &Paint);
    /// Handles an event; returns whether it was used.
    fn event(&mut self, _e: &Event, _r: Rect, _cx: &mut Cx) -> bool {
        false
    }
    /// Takes keyboard focus (Tab stops here).
    fn focusable(&self) -> bool {
        false
    }
    fn children(&self) -> &[Node] {
        &[]
    }
    fn children_mut(&mut self) -> &mut [Node] {
        &mut []
    }
    /// Children are clipped to this widget's rectangle (scroll areas).
    fn clips(&self) -> bool {
        false
    }
    /// Pointer shape at (x, y).
    fn cursor(&self, _x: i32, _y: i32, _r: Rect) -> u8 {
        cursor::ARROW
    }
    /// The pop-up this widget opened closed: chosen item or `None`.
    fn popup_result(&mut self, _choice: Option<usize>, _cx: &mut Cx) {}
    /// Draws its own focus ring (otherwise `Ui` draws one when focused).
    fn own_focus_ring(&self) -> bool {
        false
    }
}

/// A widget in the tree.
pub struct Node {
    pub id: Id,
    pub rect: Rect,
    pub widget: Box<dyn Widget>,
    /// Share of extra space in flex containers (0 = keep preferred size).
    pub stretch: u32,
    pub visible: bool,
    pub enabled: bool,
    pub tooltip: Option<String>,
    /// Fixed size overrides (0 = measured).
    pub min: Size,
}

/// Makes a node.
pub fn node(id: Id, w: impl Widget + 'static) -> Node {
    Node {
        id,
        rect: Rect::default(),
        widget: Box::new(w),
        stretch: 0,
        visible: true,
        enabled: true,
        tooltip: None,
        min: Size::default(),
    }
}

/// An anonymous node.
pub fn anon(w: impl Widget + 'static) -> Node {
    node(0, w)
}

impl Node {
    pub fn stretch(mut self, s: u32) -> Node {
        self.stretch = s;
        self
    }
    pub fn tip(mut self, t: &str) -> Node {
        self.tooltip = Some(String::from(t));
        self
    }
    pub fn min_size(mut self, w: i32, h: i32) -> Node {
        self.min = size(w, h);
        self
    }
    pub fn hidden(mut self) -> Node {
        self.visible = false;
        self
    }
    pub fn disabled(mut self) -> Node {
        self.enabled = false;
        self
    }

    /// Preferred size including `min`.
    pub fn measure(&self, t: &Theme) -> Size {
        if !self.visible {
            return Size::default();
        }
        let s = self.widget.measure(t);
        size(s.w.max(self.min.w), s.h.max(self.min.h))
    }

    pub fn set_rect(&mut self, r: Rect, t: &Theme) {
        self.rect = r;
        self.widget.layout(r, t);
    }

    fn find(&self, id: Id) -> Option<&Node> {
        if self.id == id && id != 0 {
            return Some(self);
        }
        self.widget.children().iter().find_map(|c| c.find(id))
    }

    fn find_mut(&mut self, id: Id) -> Option<&mut Node> {
        if self.id == id && id != 0 {
            return Some(self);
        }
        self.widget
            .children_mut()
            .iter_mut()
            .find_map(|c| c.find_mut(id))
    }

    /// Ids from this node down to the deepest visible node at (x, y).
    fn path_at(&self, x: i32, y: i32, out: &mut Vec<Id>) -> bool {
        if !self.visible || !self.rect.contains(x, y) {
            return false;
        }
        out.push(self.id);
        for c in self.widget.children().iter().rev() {
            if c.path_at(x, y, out) {
                return true;
            }
        }
        true
    }

    fn focus_order(&self, out: &mut Vec<Id>) {
        if !self.visible || !self.enabled {
            return;
        }
        if self.widget.focusable() && self.id != 0 {
            out.push(self.id);
        }
        for c in self.widget.children() {
            c.focus_order(out);
        }
    }

    fn paint_tree(&self, c: &mut Canvas, ui: &UiState, t: &Theme) {
        if !self.visible || !self.rect.overlaps(&c.clip()) {
            return;
        }
        let focused = ui.focus == Some(self.id) && self.id != 0;
        let p = Paint {
            theme: t,
            id: self.id,
            focused,
            hovered: ui.hover == Some(self.id) && self.id != 0,
            pressed: ui.pressed == Some(self.id) && self.id != 0,
            enabled: self.enabled,
            active: ui.active,
        };
        self.widget.paint(c, self.rect, &p);
        let saved = if self.widget.clips() {
            Some(c.push_clip(self.rect))
        } else {
            None
        };
        for ch in self.widget.children() {
            ch.paint_tree(c, ui, t);
        }
        if let Some(s) = saved {
            c.restore(s);
        }
        if focused && ui.active && ui.show_focus && !self.widget.own_focus_ring() {
            focus_ring(c, self.rect, t);
        }
    }

    /// Gives anonymous nodes unique internal ids (so they get events).
    fn assign_ids(&mut self, next: &mut Id) {
        if self.id == 0 || self.id >= INTERNAL_IDS {
            self.id = *next;
            *next += 1;
        }
        for c in self.widget.children_mut() {
            c.assign_ids(next);
        }
    }

    /// Rectangle as seen on screen (clipped by scrolling ancestors).
    fn visible_rect(&self, id: Id, clip: Rect) -> Option<Rect> {
        if self.id == id && id != 0 {
            return Some(self.rect.intersect(&clip));
        }
        let clip = if self.widget.clips() {
            clip.intersect(&self.rect)
        } else {
            clip
        };
        self.widget
            .children()
            .iter()
            .find_map(|c| c.visible_rect(id, clip))
    }
}

/// Draws a keyboard focus ring around `r`.
pub fn focus_ring(c: &mut Canvas, r: Rect, t: &Theme) {
    c.stroke_rect(r.inset(-2), t.focus_ring);
    c.stroke_rect(r.inset(-1), t.focus_ring);
}

/// An open pop-up (menu or drop-down list).
pub struct Popup {
    pub owner: Id,
    pub items: Vec<MenuItem>,
    /// Rectangle of the widget that opened it (the pop-up goes below).
    pub anchor: Rect,
    pub rect: Rect,
    pub hover: Option<usize>,
}

struct Shortcut {
    code: u16,
    mods: u8,
    command: u32,
}

struct UiState {
    focus: Option<Id>,
    hover: Option<Id>,
    pressed: Option<Id>,
    active: bool,
    show_focus: bool,
}

/// A window's widget tree and its interaction state.
pub struct Ui {
    pub root: Node,
    pub theme: Theme,
    width: i32,
    height: i32,
    st: UiState,
    capture: Option<Id>,
    popup: Option<Popup>,
    damage: Damage,
    actions: Vec<Action>,
    shortcuts: Vec<Shortcut>,
    now_ms: u64,
    last_click: (u64, i32, i32, u8),
    cursor: u8,
    hover_since: u64,
    hover_pos: (i32, i32),
    tooltip: Option<(Rect, String)>,
    needs_layout: bool,
    /// Modifier keys held (from the last pointer or key event).
    mods: u8,
    /// Longest gap between the clicks of a double click.
    pub double_click_ms: u64,
}

impl Ui {
    pub fn new(root: Node) -> Ui {
        Ui {
            root,
            theme: Theme::default(),
            width: 0,
            height: 0,
            st: UiState {
                focus: None,
                hover: None,
                pressed: None,
                active: true,
                show_focus: false,
            },
            capture: None,
            popup: None,
            damage: Damage::new(),
            actions: Vec::new(),
            shortcuts: Vec::new(),
            now_ms: 0,
            last_click: (0, 0, 0, 0),
            cursor: cursor::ARROW,
            hover_since: 0,
            hover_pos: (0, 0),
            tooltip: None,
            needs_layout: true,
            double_click_ms: 450,
            mods: 0,
        }
    }

    /// Records the modifier keys held (the window passes them with each
    /// pointer event; widgets read them as `Cx::mods`).
    pub fn set_mods(&mut self, m: u8) {
        self.mods = m;
    }

    pub fn width(&self) -> i32 {
        self.width
    }

    pub fn height(&self) -> i32 {
        self.height
    }

    pub fn set_theme(&mut self, t: Theme) {
        self.theme = t;
        self.relayout();
    }

    /// Lays out for a new window size and repaints everything.
    pub fn resize(&mut self, w: i32, h: i32) {
        self.width = w;
        self.height = h;
        self.relayout();
    }

    /// Lays out again (after changing the tree) and repaints everything.
    pub fn relayout(&mut self) {
        let mut next = INTERNAL_IDS;
        self.root.assign_ids(&mut next);
        let r = Rect::new(0, 0, self.width, self.height);
        self.root.set_rect(r, &self.theme);
        self.needs_layout = false;
        self.damage.add(r);
    }

    /// Preferred size of the whole tree (for choosing a window size).
    pub fn preferred_size(&self) -> Size {
        self.root.measure(&self.theme)
    }

    /// Current time, for double clicks and tooltips.
    pub fn set_time(&mut self, now_ms: u64) {
        self.now_ms = now_ms;
    }

    /// The window gained or lost keyboard focus.
    pub fn set_active(&mut self, active: bool) {
        if self.st.active != active {
            self.st.active = active;
            if !active {
                self.close_popup(None);
            }
            self.repaint_focus();
        }
    }

    /// Registers a keyboard shortcut that emits `Action::Command`.
    pub fn add_shortcut(&mut self, code: u16, mods: u8, command: u32) {
        self.shortcuts.push(Shortcut {
            code,
            mods,
            command,
        });
    }

    pub fn get<T: Widget>(&self, id: Id) -> Option<&T> {
        self.root
            .find(id)?
            .widget
            .as_ref()
            .as_any()
            .downcast_ref::<T>()
    }

    /// Mutable access; the widget is repainted (and the window laid out
    /// again, since its size may change).
    pub fn get_mut<T: Widget>(&mut self, id: Id) -> Option<&mut T> {
        self.needs_layout = true;
        self.root
            .find_mut(id)?
            .widget
            .as_mut()
            .as_any_mut()
            .downcast_mut::<T>()
    }

    pub fn node(&self, id: Id) -> Option<&Node> {
        self.root.find(id)
    }

    pub fn node_mut(&mut self, id: Id) -> Option<&mut Node> {
        self.needs_layout = true;
        self.root.find_mut(id)
    }

    pub fn set_visible(&mut self, id: Id, v: bool) {
        if let Some(n) = self.node_mut(id) {
            n.visible = v;
        }
    }

    pub fn set_enabled(&mut self, id: Id, v: bool) {
        if let Some(n) = self.node_mut(id) {
            n.enabled = v;
        }
    }

    pub fn focus(&self) -> Option<Id> {
        self.st.focus
    }

    pub fn set_focus(&mut self, id: Option<Id>) {
        if self.st.focus != id {
            self.repaint_focus();
            self.st.focus = id;
            self.repaint_focus();
        }
    }

    /// The pointer shape to show.
    pub fn cursor(&self) -> u8 {
        self.cursor
    }

    pub fn take_actions(&mut self) -> Vec<Action> {
        core::mem::take(&mut self.actions)
    }

    /// Whether something needs drawing.
    pub fn dirty(&self) -> bool {
        !self.damage.is_empty() || self.needs_layout
    }

    /// Whether `tick` should be called soon (tooltips pending).
    pub fn wants_tick(&self) -> bool {
        self.st.hover.is_some() && self.tooltip.is_none()
    }

    fn repaint_id(&mut self, id: Id) {
        let screen = Rect::new(0, 0, self.width, self.height);
        if let Some(r) = self.root.visible_rect(id, screen) {
            self.damage.add(r.inset(-3));
        }
    }

    fn repaint_focus(&mut self) {
        if let Some(f) = self.st.focus {
            self.repaint_id(f);
        }
    }

    /// Delivers pasted text to the widget that asked (`Action::PasteRequest`).
    pub fn paste(&mut self, id: Id, text: &str) {
        self.dispatch(id, &Event::Paste(String::from(text)));
    }

    /// Data dropped on the window at (x, y): offered to the widgets there
    /// (text widgets insert text), else reported as `Action::Dropped`.
    pub fn drop_at(&mut self, x: i32, y: i32, mime: &str, data: &[u8]) {
        let e = Event::Drop {
            x,
            y,
            mime: String::from(mime),
            data: data.to_vec(),
        };
        if self.bubble(x, y, &e).is_none() {
            let id = self.path(x, y).last().copied().unwrap_or(0);
            self.actions
                .push(Action::Dropped(id, String::from(mime), data.to_vec()));
        }
    }

    /// Runs `e` through the widget `id`; returns whether it was used.
    fn dispatch(&mut self, id: Id, e: &Event) -> bool {
        let Ui {
            root,
            theme,
            st,
            actions,
            mods,
            ..
        } = self;
        let Some(n) = root.find_mut(id) else {
            return false;
        };
        if !n.enabled {
            return false;
        }
        let mut cx = Cx {
            theme,
            id,
            focused: st.focus == Some(id),
            mods: *mods,
            actions,
            repaint: false,
            relayout: false,
            focus: None,
            capture: false,
            popup: None,
            cursor: None,
        };
        let r = n.rect;
        let used = n.widget.event(e, r, &mut cx);
        let (repaint, relayout, focus, capture, popup, cur) = (
            cx.repaint,
            cx.relayout,
            cx.focus,
            cx.capture,
            cx.popup,
            cx.cursor,
        );
        if capture {
            self.capture = Some(id);
        }
        if let Some(f) = focus {
            self.set_focus(Some(f));
        }
        if relayout {
            self.relayout();
        } else if repaint {
            self.repaint_id(id);
        }
        if let Some(p) = popup {
            self.show_popup(p);
        }
        if let Some(c) = cur {
            self.cursor = c;
        }
        used
    }

    fn path(&self, x: i32, y: i32) -> Vec<Id> {
        let mut p = Vec::new();
        self.root.path_at(x, y, &mut p);
        p
    }

    /// Sends `e` to the deepest node at (x, y), then its ancestors, until
    /// one uses it. Returns the id that used it.
    fn bubble(&mut self, x: i32, y: i32, e: &Event) -> Option<Id> {
        let path = self.path(x, y);
        path.into_iter()
            .rev()
            .find(|&id| id != 0 && self.dispatch(id, e))
    }

    // ---- pop-ups ----

    fn show_popup(&mut self, mut p: Popup) {
        let t = &self.theme;
        let w = p
            .items
            .iter()
            .map(|i| SANS.width(&i.label) as i32 + SANS.width(&i.shortcut) as i32 + 56)
            .max()
            .unwrap_or(80)
            .max(p.anchor.w)
            .max(120);
        let h: i32 = p.items.iter().map(|i| i.height(t)).sum::<i32>() + 8;
        let mut x = p.anchor.x;
        let mut y = p.anchor.bottom();
        if y + h > self.height && p.anchor.y - h >= 0 {
            y = p.anchor.y - h;
        }
        y = y.min(self.height - h).max(0);
        if x + w > self.width {
            x = (self.width - w).max(0);
        }
        p.rect = Rect::new(x, y, w, h.min(self.height));
        self.damage.add(p.rect.inset(-6));
        self.popup = Some(p);
    }

    fn close_popup(&mut self, choice: Option<usize>) {
        if let Some(p) = self.popup.take() {
            self.damage.add(p.rect.inset(-6));
            let owner = p.owner;
            let Ui {
                root,
                theme,
                st,
                actions,
                ..
            } = self;
            if let Some(n) = root.find_mut(owner) {
                let mut cx = Cx {
                    theme,
                    id: owner,
                    focused: st.focus == Some(owner),
                    mods: 0,
                    actions,
                    repaint: true,
                    relayout: false,
                    focus: None,
                    capture: false,
                    popup: None,
                    cursor: None,
                };
                n.widget.popup_result(choice, &mut cx);
                let relayout = cx.relayout;
                if relayout {
                    self.relayout();
                } else {
                    self.repaint_id(owner);
                }
            }
        }
    }

    pub fn popup_open(&self) -> bool {
        self.popup.is_some()
    }

    /// Opens a context menu at (x, y) owned by widget `owner` (its
    /// `popup_result` gets the choice) or, with owner 0, emitting the
    /// chosen item's `Action::Command`.
    pub fn context_menu(&mut self, owner: Id, items: Vec<MenuItem>, x: i32, y: i32) {
        self.show_popup(Popup {
            owner,
            items,
            anchor: Rect::new(x, y, 0, 0),
            rect: Rect::default(),
            hover: None,
        });
    }

    fn popup_item_at(&self, x: i32, y: i32) -> Option<usize> {
        let p = self.popup.as_ref()?;
        if !p.rect.contains(x, y) {
            return None;
        }
        let mut yy = p.rect.y + 4;
        for (i, it) in p.items.iter().enumerate() {
            let h = it.height(&self.theme);
            if y >= yy && y < yy + h {
                return (!it.separator && it.enabled).then_some(i);
            }
            yy += h;
        }
        None
    }

    fn popup_event(&mut self, e: &Event) {
        match *e {
            Event::Move { x, y, .. } => {
                let h = self.popup_item_at(x, y);
                let p = self.popup.as_mut().unwrap();
                if h.is_some() && h != p.hover {
                    p.hover = h;
                    self.damage.add(p.rect);
                }
            }
            Event::Down { x, y, .. } => {
                let inside = self.popup.as_ref().unwrap().rect.contains(x, y);
                if !inside {
                    self.close_popup(None);
                }
            }
            Event::Up { x, y, .. } => {
                if let Some(i) = self.popup_item_at(x, y) {
                    self.choose_popup(i);
                }
            }
            Event::Key { code, .. } => {
                let p = self.popup.as_mut().unwrap();
                let n = p.items.len();
                let usable = |i: usize| !p.items[i].separator && p.items[i].enabled;
                match code {
                    1 => self.close_popup(None), // Esc
                    28 | 57 => {
                        if let Some(i) = p.hover {
                            self.choose_popup(i);
                        }
                    }
                    103 | 108 => {
                        let down = code == 108;
                        let mut i = p.hover.unwrap_or(if down { n - 1 } else { 0 });
                        for _ in 0..n {
                            i = if down { (i + 1) % n } else { (i + n - 1) % n };
                            if usable(i) {
                                break;
                            }
                        }
                        p.hover = Some(i);
                        let r = p.rect;
                        self.damage.add(r);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn choose_popup(&mut self, i: usize) {
        let owner = self.popup.as_ref().map_or(0, |p| p.owner);
        let cmd = self
            .popup
            .as_ref()
            .and_then(|p| p.items.get(i))
            .map(|it| it.command);
        if owner == 0 {
            self.close_popup(None);
            if let Some(c) = cmd {
                self.actions.push(Action::Command(c));
            }
        } else {
            self.close_popup(Some(i));
        }
    }

    // ---- input ----

    /// Handles one input event.
    pub fn handle(&mut self, e: Event) {
        if self.needs_layout {
            self.relayout();
        }
        if self.tooltip.is_some() && !matches!(e, Event::Move { .. }) {
            self.hide_tooltip();
        }
        if self.popup.is_some() && !matches!(e, Event::Paste(_)) {
            self.popup_event(&e);
            if matches!(e, Event::Down { .. }) && self.popup.is_none() {
                // The click that closed the pop-up is not passed on.
            }
            return;
        }
        match e {
            Event::Move { x, y, buttons } => {
                if (x, y) != self.hover_pos {
                    self.hover_pos = (x, y);
                    self.hover_since = self.now_ms;
                    self.hide_tooltip();
                }
                if let Some(c) = self.capture {
                    if buttons == 0 {
                        self.capture = None;
                        self.st.pressed = None;
                    } else {
                        self.dispatch(c, &e);
                        return;
                    }
                }
                let path = self.path(x, y);
                let hov = path.iter().rev().copied().find(|&i| i != 0);
                if hov != self.st.hover {
                    if let Some(old) = self.st.hover {
                        self.dispatch(old, &Event::Leave);
                        self.repaint_id(old);
                    }
                    self.st.hover = hov;
                    if let Some(h) = hov {
                        self.repaint_id(h);
                    }
                }
                self.cursor = cursor::ARROW;
                if let Some(n) = hov.and_then(|h| self.root.find(h)) {
                    self.cursor = n.widget.cursor(x, y, n.rect);
                }
                for &id in path.iter().rev() {
                    if id != 0 && self.dispatch(id, &e) {
                        break;
                    }
                }
            }
            Event::Down { x, y, button, .. } => {
                let now = self.now_ms;
                let (t, lx, ly, n) = self.last_click;
                let clicks = if now.saturating_sub(t) < self.double_click_ms
                    && (x - lx).abs() < 5
                    && (y - ly).abs() < 5
                    && button == button::LEFT
                {
                    n % 3 + 1
                } else {
                    1
                };
                self.last_click = (now, x, y, clicks);
                let e = Event::Down {
                    x,
                    y,
                    button,
                    clicks,
                };
                let path = self.path(x, y);
                // Focus the deepest focusable widget under the pointer.
                let focusable = path.iter().rev().copied().find(|&id| {
                    self.root
                        .find(id)
                        .is_some_and(|n| n.enabled && n.widget.focusable())
                });
                if focusable.is_some() {
                    self.st.show_focus = false;
                    self.set_focus(focusable);
                }
                self.st.pressed = path.iter().rev().copied().find(|&i| i != 0);
                if let Some(p) = self.st.pressed {
                    self.repaint_id(p);
                }
                let used = path
                    .iter()
                    .rev()
                    .copied()
                    .find(|&id| id != 0 && self.dispatch(id, &e));
                if used.is_some() && self.capture.is_none() {
                    self.capture = used;
                }
                if !used.is_some() && button == button::RIGHT {
                    if let Some(id) = path.iter().rev().copied().find(|&i| i != 0) {
                        self.actions.push(Action::ContextMenu(id, x, y));
                    }
                }
            }
            Event::Up { .. } => {
                let target = self.capture.take().or(self.st.pressed);
                if let Some(p) = self.st.pressed.take() {
                    self.repaint_id(p);
                }
                if let Some(id) = target {
                    self.dispatch(id, &e);
                }
            }
            Event::Wheel { x, y, .. } => {
                self.bubble(x, y, &e);
            }
            Event::Leave => {
                if let Some(old) = self.st.hover.take() {
                    self.dispatch(old, &Event::Leave);
                    self.repaint_id(old);
                }
            }
            Event::Key { code, mods, .. } => {
                self.mods = mods;
                // Shortcuts first.
                let sc = self
                    .shortcuts
                    .iter()
                    .find(|s| s.code == code && s.mods == mods)
                    .map(|s| s.command);
                if let Some(c) = sc {
                    self.actions.push(Action::Command(c));
                    return;
                }
                if let Some(f) = self.st.focus {
                    if self.dispatch(f, &e) {
                        return;
                    }
                }
                if code == 15 && mods & (mods::CTRL | mods::ALT) == 0 {
                    self.focus_next(mods & mods::SHIFT == 0);
                }
            }
            Event::Paste(_) => {
                if let Some(f) = self.st.focus {
                    self.dispatch(f, &e);
                }
            }
            Event::Drop { x, y, mime, data } => self.drop_at(x, y, &mime, &data),
        }
    }

    /// Moves keyboard focus to the next (or previous) focusable widget.
    pub fn focus_next(&mut self, forward: bool) {
        let mut order = Vec::new();
        self.root.focus_order(&mut order);
        if order.is_empty() {
            return;
        }
        let i = self
            .st
            .focus
            .and_then(|f| order.iter().position(|&o| o == f));
        let n = order.len();
        let next = match (i, forward) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
        };
        self.st.show_focus = true;
        self.set_focus(Some(order[next]));
        self.repaint_focus();
    }

    /// Periodic call (every ~250 ms while `wants_tick`): shows tooltips.
    pub fn tick(&mut self, now_ms: u64) {
        self.now_ms = now_ms;
        if self.tooltip.is_some() || self.popup.is_some() || self.capture.is_some() {
            return;
        }
        if now_ms.saturating_sub(self.hover_since) < 700 {
            return;
        }
        let Some(h) = self.st.hover else { return };
        let Some(n) = self.root.find(h) else { return };
        let Some(text) = n.tooltip.clone() else {
            return;
        };
        let w = SANS.width(&text) as i32 + 16;
        let (px, py) = self.hover_pos;
        let mut r = Rect::new(px + 4, py + 22, w, 22);
        if r.right() > self.width {
            r.x = (self.width - w).max(0);
        }
        if r.bottom() > self.height {
            r.y = py - 26;
        }
        self.damage.add(r);
        self.tooltip = Some((r, text));
    }

    fn hide_tooltip(&mut self) {
        if let Some((r, _)) = self.tooltip.take() {
            self.damage.add(r);
        }
    }

    // ---- painting ----

    /// Repaints what changed; returns the rectangles to present.
    pub fn paint(&mut self, c: &mut Canvas) -> Vec<Rect> {
        if self.needs_layout {
            self.relayout();
        }
        let screen = Rect::new(0, 0, self.width, self.height);
        let rects: Vec<Rect> = self
            .damage
            .take()
            .into_iter()
            .map(|r| r.intersect(&screen))
            .filter(|r| !r.is_empty())
            .collect();
        for r in &rects {
            let saved = c.push_clip(*r);
            c.fill_rect(*r, self.theme.window);
            self.root.paint_tree(c, &self.st, &self.theme);
            if let Some(p) = &self.popup {
                paint_popup(c, p, &self.theme);
            }
            if let Some((tr, text)) = &self.tooltip {
                c.fill_round_rect(*tr, 4, self.theme.tooltip);
                c.text_centered(SANS, *tr, text, self.theme.on_tooltip);
            }
            c.restore(saved);
        }
        rects
    }
}

fn paint_popup(c: &mut Canvas, p: &Popup, t: &Theme) {
    let r = p.rect;
    c.shadow(r, 5, 110);
    c.fill_rect(r, t.border);
    c.fill_rect(r.inset(1), t.panel);
    let mut y = r.y + 4;
    for (i, it) in p.items.iter().enumerate() {
        let h = it.height(t);
        let row = Rect::new(r.x + 4, y, r.w - 8, h);
        if it.separator {
            c.fill_rect(Rect::new(row.x + 4, y + h / 2, row.w - 8, 1), t.border);
        } else {
            let hot = p.hover == Some(i) && it.enabled;
            if hot {
                c.fill_round_rect(row, 3, t.accent);
            }
            let fg = if !it.enabled {
                t.text_disabled
            } else if hot {
                t.on_accent
            } else {
                t.text
            };
            if it.checked == Some(true) {
                c.text(SANS, row.x + 6, row.y + (h - 16) / 2, "✓", fg);
            }
            c.text_clipped(
                SANS,
                Rect::new(row.x + 24, row.y, row.w - 28, h),
                &it.label,
                fg,
            );
            if !it.shortcut.is_empty() {
                let sw = SANS.width(&it.shortcut) as i32;
                let col = if hot { t.on_accent } else { t.text_muted };
                c.text(
                    SANS,
                    row.right() - sw - 8,
                    row.y + (h - 16) / 2,
                    &it.shortcut,
                    col,
                );
            }
        }
        y += h;
    }
}

#[cfg(test)]
mod tests;
