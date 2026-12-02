extern crate std;

use super::*;
use alloc::vec;

#[test]
fn blend_endpoints_and_middle() {
    assert_eq!(blend(0x000000, 0xffffff, 255), 0xffffff);
    assert_eq!(blend(0x123456, 0xffffff, 0), 0x123456);
    let m = blend(0x000000, 0xff8040, 128);
    assert!((0x7e..=0x80).contains(&(m >> 16)), "{m:06x}");
}

#[test]
fn rect_math() {
    let a = Rect::new(0, 0, 10, 10);
    let b = Rect::new(5, 5, 10, 10);
    assert_eq!(a.intersect(&b), Rect::new(5, 5, 5, 5));
    assert_eq!(a.union(&b), Rect::new(0, 0, 15, 15));
    assert!(a.intersect(&Rect::new(20, 0, 5, 5)).is_empty());
    assert_eq!(Rect::default().union(&a), a);
    assert!(a.contains(9, 9) && !a.contains(10, 0));
}

#[test]
fn damage_merges_overlaps() {
    let mut d = Damage::new();
    d.add(Rect::new(0, 0, 10, 10));
    d.add(Rect::new(100, 100, 10, 10));
    d.add(Rect::new(5, 5, 10, 10));
    assert_eq!(d.rects().len(), 2);
    assert_eq!(d.bounds(), Rect::new(0, 0, 110, 110));
    d.add(Rect::new(10, 10, 95, 95)); // joins both
    assert_eq!(d.rects(), &[Rect::new(0, 0, 110, 110)]);
}

#[test]
fn fill_and_clip() {
    let mut s = Surface::new(8, 4, 0);
    let mut c = s.canvas();
    c.fill_rect(Rect::new(-2, -2, 4, 4), 0xff0000);
    let saved = c.push_clip(Rect::new(4, 0, 4, 4));
    c.fill_rect(Rect::new(0, 0, 8, 1), 0x00ff00);
    c.restore(saved);
    c.put(7, 3, 0x0000ff);
    assert_eq!(s.pixels[0], 0xff0000);
    assert_eq!(s.pixels[1], 0xff0000);
    assert_eq!(s.pixels[2], 0); // clipped away
    assert_eq!(s.pixels[4], 0x00ff00);
    assert_eq!(s.pixels[9], 0xff0000);
    assert_eq!(s.pixels[31], 0x0000ff);
}

#[test]
fn translate_and_blit() {
    let mut src = Surface::new(2, 2, 0);
    src.pixels = vec![1, 2, 3, 4];
    let mut dst = Surface::new(4, 4, 0);
    let mut c = dst.canvas();
    let saved = c.translate(1, 1);
    c.blit(&src.view(), 1, 1);
    c.restore(saved);
    c.blit(&src.view(), -1, -1);
    assert_eq!(dst.pixels[0], 4);
    assert_eq!(dst.pixels[2 * 4 + 2], 1);
    assert_eq!(dst.pixels[3 * 4 + 3], 4);
    assert_eq!(dst.pixels[2 * 4 + 3], 2);
}

#[test]
fn text_draws_inside_its_box() {
    let f = font::SANS;
    assert!(f.width("Hello") > 20);
    assert_eq!(font::MONO.width("abcd"), 32);
    let mut s = Surface::new(80, 20, 0);
    let w = s.canvas().text(f, 2, 2, "Hi!", 0xffffff);
    assert_eq!(w as u32, f.width("Hi!"));
    let lit: std::vec::Vec<(usize, usize)> = (0..20)
        .flat_map(|y| (0..80).map(move |x| (x, y)))
        .filter(|&(x, y)| s.pixels[y * 80 + x] != 0)
        .collect();
    assert!(lit.len() > 20);
    assert!(lit
        .iter()
        .all(|&(x, y)| (2..2 + w as usize).contains(&x) && (2..18).contains(&y)));
    // Unknown characters fall back to '?'.
    assert_eq!(f.advance('\u{4e2d}'), f.advance('?'));
    // Non-ASCII glyphs are found (the table must be sorted).
    for ch in ['…', '•', '×', '▲', '✓', '█'] {
        assert_ne!(f.glyph(ch).1, f.glyph('?').1, "{ch}");
    }
    assert!(f.fit("Hello world", f.width("Hello")) == 5);
}

#[test]
fn round_rect_corners_are_soft() {
    let mut s = Surface::new(20, 20, 0);
    s.canvas()
        .fill_round_rect(Rect::new(0, 0, 20, 20), 6, 0xffffff);
    assert_eq!(s.pixels[0], 0, "corner pixel stays background");
    assert_eq!(s.pixels[10 * 20 + 10], 0xffffff);
    assert_eq!(s.pixels[10], 0xffffff, "top edge middle");
}

#[test]
fn images_round_trip() {
    let mut s = Surface::new(3, 2, 0);
    s.pixels = vec![0xff0000, 0x00ff00, 0x0000ff, 0x101010, 0x808080, 0xffffff];
    let ppm = image::encode_ppm(&s);
    let back = image::decode(&ppm).unwrap();
    assert_eq!((back.width, back.height), (3, 2));
    for (a, b) in s.pixels.iter().zip(&back.pixels) {
        assert_eq!(a | 0xff00_0000, *b);
    }
    // 2x2 24-bit bottom-up BMP.
    let mut bmp = vec![0u8; 54];
    bmp[..2].copy_from_slice(b"BM");
    bmp[10] = 54;
    bmp[14] = 40;
    bmp[18] = 2;
    bmp[22] = 2;
    bmp[26] = 1;
    bmp[28] = 24;
    // rows of 6 bytes padded to 8; bottom row first: blue, green
    bmp.extend_from_slice(&[255, 0, 0, 0, 255, 0, 0, 0]);
    bmp.extend_from_slice(&[0, 0, 255, 255, 255, 255, 0, 0]);
    let img = image::decode(&bmp).unwrap();
    assert_eq!(
        img.pixels,
        vec![0xffff0000, 0xffffffff, 0xff0000ff, 0xff00ff00]
    );
    assert!(image::decode(b"GIF89a").is_err());
}
