//! Window-management geometry used by the window server: resize edges,
//! snapping, occlusion and thumbnails. Pure functions on rectangles, so
//! they are tested on the host.

use alloc::vec::Vec;
use gfx::Rect;

/// Window edges, combined as bits (corners set two).
pub mod edges {
    pub const LEFT: u8 = 1;
    pub const RIGHT: u8 = 2;
    pub const TOP: u8 = 4;
    pub const BOTTOM: u8 = 8;
}

/// Which edges of `frame` the point is on: within `outside` pixels beyond
/// the frame or `inside` pixels within it. Near a corner (`corner` pixels
/// along either side) both edges are returned. 0 = not on an edge.
pub fn edges_at(frame: Rect, x: i32, y: i32, inside: i32, outside: i32, corner: i32) -> u8 {
    let zone = frame.inset(-outside);
    if !zone.contains(x, y) || frame.inset(inside).contains(x, y) {
        return 0;
    }
    let mut e = 0;
    if x < frame.x + inside {
        e |= edges::LEFT;
    }
    if x >= frame.right() - inside {
        e |= edges::RIGHT;
    }
    if y < frame.y + inside {
        e |= edges::TOP;
    }
    if y >= frame.bottom() - inside {
        e |= edges::BOTTOM;
    }
    // Generous corners: close to a corner along an edge counts as both.
    if e & (edges::LEFT | edges::RIGHT) != 0 && e & (edges::TOP | edges::BOTTOM) == 0 {
        if y < frame.y + corner {
            e |= edges::TOP;
        } else if y >= frame.bottom() - corner {
            e |= edges::BOTTOM;
        }
    } else if e & (edges::TOP | edges::BOTTOM) != 0 && e & (edges::LEFT | edges::RIGHT) == 0 {
        if x < frame.x + corner {
            e |= edges::LEFT;
        } else if x >= frame.right() - corner {
            e |= edges::RIGHT;
        }
    }
    e
}

/// The kind of resize pointer for a set of edges.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ResizeShape {
    Horizontal,
    Vertical,
    /// Top-left / bottom-right.
    Diagonal,
    /// Top-right / bottom-left.
    AntiDiagonal,
}

pub fn resize_shape(e: u8) -> ResizeShape {
    use edges::*;
    let h = e & (LEFT | RIGHT) != 0;
    let v = e & (TOP | BOTTOM) != 0;
    match (h, v) {
        (true, false) => ResizeShape::Horizontal,
        (false, true) => ResizeShape::Vertical,
        _ if e & LEFT != 0 && e & TOP != 0 || e & RIGHT != 0 && e & BOTTOM != 0 => {
            ResizeShape::Diagonal
        }
        _ => ResizeShape::AntiDiagonal,
    }
}

/// Resizes `orig` by dragging `e` edges by (dx, dy), keeping the opposite
/// edges in place. `clamp` limits the size.
pub fn resize(orig: Rect, e: u8, dx: i32, dy: i32, clamp: impl Fn(i32, i32) -> (i32, i32)) -> Rect {
    use edges::*;
    let mut w = orig.w;
    let mut h = orig.h;
    if e & LEFT != 0 {
        w -= dx;
    }
    if e & RIGHT != 0 {
        w += dx;
    }
    if e & TOP != 0 {
        h -= dy;
    }
    if e & BOTTOM != 0 {
        h += dy;
    }
    let (w, h) = clamp(w, h);
    let x = if e & LEFT != 0 {
        orig.right() - w
    } else {
        orig.x
    };
    let y = if e & TOP != 0 {
        orig.bottom() - h
    } else {
        orig.y
    };
    Rect::new(x, y, w, h)
}

/// Where a window can be snapped.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Snap {
    Left,
    Right,
    Maximize,
}

/// The snap a window move would end in with the pointer at (x, y):
/// against the left, right or top screen edge.
pub fn snap_zone(screen: Rect, x: i32, y: i32, margin: i32) -> Option<Snap> {
    if y < screen.y + margin {
        Some(Snap::Maximize)
    } else if x < screen.x + margin {
        Some(Snap::Left)
    } else if x >= screen.right() - margin {
        Some(Snap::Right)
    } else {
        None
    }
}

/// The frame rectangle for a snap within the work area.
pub fn snap_frame(area: Rect, snap: Snap) -> Rect {
    let half = area.w / 2;
    match snap {
        Snap::Left => Rect::new(area.x, area.y, half, area.h),
        Snap::Right => Rect::new(area.x + half, area.y, area.w - half, area.h),
        Snap::Maximize => area,
    }
}

/// The content rectangle inside a frame with a title bar and border.
pub fn content_of(frame: Rect, title: i32, border: i32) -> Rect {
    Rect::new(
        frame.x + border,
        frame.y + title + border,
        frame.w - 2 * border,
        frame.h - title - 2 * border,
    )
}

/// Whether `r` is entirely covered by one of `above` (opaque areas).
pub fn covered(r: Rect, above: &[Rect]) -> bool {
    !r.is_empty() && above.iter().any(|a| a.intersect(&r) == r)
}

/// The largest size with the aspect ratio of w×h fitting in max_w×max_h
/// (never scaled up).
pub fn fit(w: u32, h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if w == 0 || h == 0 {
        return (0, 0);
    }
    if w <= max_w && h <= max_h {
        return (w, h);
    }
    let (sw, sh) = (max_w as u64 * h as u64, max_h as u64 * w as u64);
    if sw <= sh {
        (max_w, ((h as u64 * max_w as u64) / w as u64).max(1) as u32)
    } else {
        (((w as u64 * max_h as u64) / h as u64).max(1) as u32, max_h)
    }
}

/// Scales `src` (sw×sh, row stride `stride`) to dw×dh by averaging the
/// source pixels under each destination pixel (2×2 samples per pixel).
pub fn thumbnail(src: &[u32], sw: u32, sh: u32, stride: u32, dw: u32, dh: u32) -> Vec<u32> {
    let mut out = Vec::with_capacity((dw * dh) as usize);
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return out;
    }
    let at = |x: u32, y: u32| {
        src.get((y.min(sh - 1) * stride + x.min(sw - 1)) as usize)
            .copied()
            .unwrap_or(0)
    };
    for y in 0..dh {
        for x in 0..dw {
            // Four samples spread over the source block.
            let (x0, y0) = (
                (x as u64 * sw as u64 / dw as u64) as u32,
                (y as u64 * sh as u64 / dh as u64) as u32,
            );
            let (x1, y1) = (
                ((2 * x as u64 + 1) * sw as u64 / (2 * dw as u64)) as u32,
                ((2 * y as u64 + 1) * sh as u64 / (2 * dh as u64)) as u32,
            );
            let mut acc = [0u32; 3];
            for p in [at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1)] {
                acc[0] += p >> 16 & 0xff;
                acc[1] += p >> 8 & 0xff;
                acc[2] += p & 0xff;
            }
            out.push(((acc[0] / 4) << 16) | ((acc[1] / 4) << 8) | (acc[2] / 4));
        }
    }
    out
}

/// A placement key for remembering window geometry: the application part
/// of a title ("notes.txt — Text Editor" → "Text Editor").
pub fn app_key(title: &str) -> &str {
    let t = title.trim_start_matches('*');
    match t.rfind(" — ") {
        Some(i) => &t[i + " — ".len()..],
        None => t,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_and_corners() {
        let f = Rect::new(100, 100, 200, 100);
        assert_eq!(edges_at(f, 150, 150, 3, 6, 16), 0);
        assert_eq!(edges_at(f, 96, 150, 3, 6, 16), edges::LEFT);
        assert_eq!(edges_at(f, 301, 150, 3, 6, 16), edges::RIGHT);
        assert_eq!(edges_at(f, 150, 98, 3, 6, 16), edges::TOP);
        assert_eq!(edges_at(f, 150, 199, 3, 6, 16), edges::BOTTOM);
        assert_eq!(edges_at(f, 50, 150, 3, 6, 16), 0);
        // Corner zones extend along the sides.
        assert_eq!(edges_at(f, 98, 105, 3, 6, 16), edges::LEFT | edges::TOP);
        assert_eq!(
            edges_at(f, 290, 201, 3, 6, 16),
            edges::RIGHT | edges::BOTTOM
        );
        assert_eq!(resize_shape(edges::LEFT), ResizeShape::Horizontal);
        assert_eq!(resize_shape(edges::BOTTOM), ResizeShape::Vertical);
        assert_eq!(
            resize_shape(edges::LEFT | edges::TOP),
            ResizeShape::Diagonal
        );
        assert_eq!(
            resize_shape(edges::RIGHT | edges::TOP),
            ResizeShape::AntiDiagonal
        );
    }

    #[test]
    fn resizing_keeps_the_opposite_edge() {
        let r = Rect::new(100, 100, 200, 100);
        let free = |w: i32, h: i32| (w.max(50), h.max(40));
        assert_eq!(
            resize(r, edges::RIGHT | edges::BOTTOM, 10, 20, free),
            Rect::new(100, 100, 210, 120)
        );
        assert_eq!(
            resize(r, edges::LEFT, 30, 99, free),
            Rect::new(130, 100, 170, 100)
        );
        // Clamped: the right edge stays put.
        assert_eq!(
            resize(r, edges::LEFT | edges::TOP, 190, 90, free),
            Rect::new(250, 160, 50, 40)
        );
    }

    #[test]
    fn snapping() {
        let s = Rect::new(0, 0, 640, 480);
        assert_eq!(snap_zone(s, 1, 200, 4), Some(Snap::Left));
        assert_eq!(snap_zone(s, 639, 200, 4), Some(Snap::Right));
        assert_eq!(snap_zone(s, 300, 0, 4), Some(Snap::Maximize));
        assert_eq!(snap_zone(s, 300, 200, 4), None);
        let area = Rect::new(0, 0, 640, 444);
        assert_eq!(snap_frame(area, Snap::Left), Rect::new(0, 0, 320, 444));
        assert_eq!(snap_frame(area, Snap::Right), Rect::new(320, 0, 320, 444));
        assert_eq!(
            content_of(snap_frame(area, Snap::Left), 28, 1),
            Rect::new(1, 29, 318, 414)
        );
    }

    #[test]
    fn occlusion_and_thumbnails() {
        let big = Rect::new(0, 0, 100, 100);
        assert!(covered(Rect::new(10, 10, 20, 20), &[big]));
        assert!(!covered(Rect::new(90, 90, 20, 20), &[big]));
        assert!(!covered(Rect::new(10, 10, 20, 20), &[]));
        assert_eq!(fit(640, 480, 120, 90), (120, 90));
        assert_eq!(fit(100, 400, 120, 90), (22, 90));
        assert_eq!(fit(50, 40, 120, 90), (50, 40));
        let src = alloc::vec![0x00ff_0000u32; 16];
        let t = thumbnail(&src, 4, 4, 4, 2, 2);
        assert_eq!(t, alloc::vec![0x00ff_0000; 4]);
        assert_eq!(app_key("*notes.txt — Text Editor"), "Text Editor");
        assert_eq!(app_key("About Rux32"), "About Rux32");
    }
}
