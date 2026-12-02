//! Image files: binary PPM (P6), PGM (P5) and uncompressed BMP (24/32-bit).

use crate::Surface;
use alloc::string::String;
use alloc::vec::Vec;

/// Decodes an image; pixels become `0xFFRRGGBB` (or with the BMP's alpha).
pub fn decode(data: &[u8]) -> Result<Surface, String> {
    if data.starts_with(b"P6") || data.starts_with(b"P5") {
        decode_pnm(data)
    } else if data.starts_with(b"BM") {
        decode_bmp(data)
    } else {
        Err("unknown image format (PPM, PGM and BMP are supported)".into())
    }
}

fn decode_pnm(d: &[u8]) -> Result<Surface, String> {
    let gray = d[1] == b'5';
    let mut pos = 2;
    let mut fields = [0u32; 3];
    for f in &mut fields {
        loop {
            while pos < d.len() && d[pos].is_ascii_whitespace() {
                pos += 1;
            }
            if d.get(pos) == Some(&b'#') {
                while pos < d.len() && d[pos] != b'\n' {
                    pos += 1;
                }
            } else {
                break;
            }
        }
        let start = pos;
        while pos < d.len() && d[pos].is_ascii_digit() {
            pos += 1;
        }
        *f = core::str::from_utf8(&d[start..pos])
            .ok()
            .and_then(|s| s.parse().ok())
            .ok_or("bad PNM header")?;
    }
    pos += 1; // single whitespace before the data
    let [w, h, max] = fields;
    if w == 0 || h == 0 || w > 8192 || h > 8192 || max == 0 || max > 255 {
        return Err("unsupported PNM size or depth".into());
    }
    let bpp = if gray { 1 } else { 3 };
    let need = (w * h) as usize * bpp;
    let px = d.get(pos..pos + need).ok_or("truncated PNM data")?;
    let scale = |v: u8| (v as u32 * 255 / max) as u8;
    let mut s = Surface::new(w, h, 0);
    for (i, p) in s.pixels.iter_mut().enumerate() {
        let (r, g, b) = if gray {
            let v = scale(px[i]);
            (v, v, v)
        } else {
            (scale(px[3 * i]), scale(px[3 * i + 1]), scale(px[3 * i + 2]))
        };
        *p = crate::argb(255, r, g, b);
    }
    Ok(s)
}

fn le16(d: &[u8], o: usize) -> Option<u32> {
    Some(u16::from_le_bytes(d.get(o..o + 2)?.try_into().ok()?) as u32)
}

fn le32(d: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(o..o + 4)?.try_into().ok()?))
}

fn decode_bmp(d: &[u8]) -> Result<Surface, String> {
    let bad = || String::from("bad BMP header");
    let off = le32(d, 10).ok_or_else(bad)? as usize;
    let w = le32(d, 18).ok_or_else(bad)? as i32;
    let h = le32(d, 22).ok_or_else(bad)? as i32;
    let bpp = le16(d, 28).ok_or_else(bad)?;
    let comp = le32(d, 30).ok_or_else(bad)?;
    if w <= 0 || h == 0 || w > 8192 || h.abs() > 8192 {
        return Err("unsupported BMP size".into());
    }
    if !(bpp == 24 && comp == 0 || bpp == 32 && (comp == 0 || comp == 3)) {
        return Err("only uncompressed 24/32-bit BMP is supported".into());
    }
    let (w, top_down, h) = (w as u32, h < 0, h.unsigned_abs());
    let bytes = (bpp / 8) as usize;
    let stride = (w as usize * bytes).next_multiple_of(4);
    let mut s = Surface::new(w, h, 0);
    let mut alpha_seen = false;
    for y in 0..h {
        let src_row = if top_down { y } else { h - 1 - y } as usize;
        let row = d
            .get(off + src_row * stride..off + src_row * stride + w as usize * bytes)
            .ok_or("truncated BMP data")?;
        for x in 0..w as usize {
            let p = &row[x * bytes..];
            let a = if bytes == 4 { p[3] } else { 255 };
            alpha_seen |= a != 0;
            s.pixels[(y * w) as usize + x] = crate::argb(a, p[2], p[1], p[0]);
        }
    }
    if !alpha_seen {
        // 32-bit BMPs without alpha store 0 there: treat as opaque.
        for p in &mut s.pixels {
            *p |= 0xff00_0000;
        }
    }
    Ok(s)
}

/// Encodes pixels as binary PPM.
pub fn encode_ppm(s: &Surface) -> Vec<u8> {
    let mut v = alloc::format!("P6\n{} {}\n255\n", s.width, s.height).into_bytes();
    for p in &s.pixels {
        v.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8]);
    }
    v
}
