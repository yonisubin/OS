//! Poly1305 (RFC 8439), with 26-bit limbs (32×32→64 multiplies).

pub struct Poly1305 {
    r: [u32; 5],
    h: [u32; 5],
    pad: [u32; 4],
    buf: [u8; 16],
    used: usize,
}

fn le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

impl Poly1305 {
    pub fn new(key: &[u8; 32]) -> Self {
        Poly1305 {
            r: [
                le(key, 0) & 0x3ff_ffff,
                (le(key, 3) >> 2) & 0x3ff_ff03,
                (le(key, 6) >> 4) & 0x3ff_c0ff,
                (le(key, 9) >> 6) & 0x3f0_3fff,
                (le(key, 12) >> 8) & 0x00f_ffff,
            ],
            h: [0; 5],
            pad: [le(key, 16), le(key, 20), le(key, 24), le(key, 28)],
            buf: [0; 16],
            used: 0,
        }
    }

    fn blocks(&mut self, m: &[u8], hibit: u32) {
        let [r0, r1, r2, r3, r4] = self.r.map(|x| x as u64);
        let (s1, s2, s3, s4) = (r1 * 5, r2 * 5, r3 * 5, r4 * 5);
        let [mut h0, mut h1, mut h2, mut h3, mut h4] = self.h;
        for c in m.chunks_exact(16) {
            h0 = h0.wrapping_add(le(c, 0) & 0x3ff_ffff);
            h1 = h1.wrapping_add((le(c, 3) >> 2) & 0x3ff_ffff);
            h2 = h2.wrapping_add((le(c, 6) >> 4) & 0x3ff_ffff);
            h3 = h3.wrapping_add((le(c, 9) >> 6) & 0x3ff_ffff);
            h4 = h4.wrapping_add((le(c, 12) >> 8) | hibit);
            let (a0, a1, a2, a3, a4) = (h0 as u64, h1 as u64, h2 as u64, h3 as u64, h4 as u64);
            let d0 = a0 * r0 + a1 * s4 + a2 * s3 + a3 * s2 + a4 * s1;
            let mut d1 = a0 * r1 + a1 * r0 + a2 * s4 + a3 * s3 + a4 * s2;
            let mut d2 = a0 * r2 + a1 * r1 + a2 * r0 + a3 * s4 + a4 * s3;
            let mut d3 = a0 * r3 + a1 * r2 + a2 * r1 + a3 * r0 + a4 * s4;
            let mut d4 = a0 * r4 + a1 * r3 + a2 * r2 + a3 * r1 + a4 * r0;
            let mut c64 = d0 >> 26;
            h0 = (d0 as u32) & 0x3ff_ffff;
            d1 += c64;
            c64 = d1 >> 26;
            h1 = (d1 as u32) & 0x3ff_ffff;
            d2 += c64;
            c64 = d2 >> 26;
            h2 = (d2 as u32) & 0x3ff_ffff;
            d3 += c64;
            c64 = d3 >> 26;
            h3 = (d3 as u32) & 0x3ff_ffff;
            d4 += c64;
            c64 = d4 >> 26;
            h4 = (d4 as u32) & 0x3ff_ffff;
            h0 = h0.wrapping_add((c64 as u32) * 5);
            let c32 = h0 >> 26;
            h0 &= 0x3ff_ffff;
            h1 += c32;
        }
        self.h = [h0, h1, h2, h3, h4];
    }

    pub fn update(&mut self, mut data: &[u8]) {
        if self.used > 0 {
            let n = (16 - self.used).min(data.len());
            self.buf[self.used..self.used + n].copy_from_slice(&data[..n]);
            self.used += n;
            data = &data[n..];
            if self.used < 16 {
                return;
            }
            let b = self.buf;
            self.blocks(&b, 1 << 24);
            self.used = 0;
        }
        let full = data.len() / 16 * 16;
        self.blocks(&data[..full], 1 << 24);
        let rest = &data[full..];
        self.buf[..rest.len()].copy_from_slice(rest);
        self.used = rest.len();
    }

    pub fn finish(mut self) -> [u8; 16] {
        if self.used > 0 {
            let mut b = [0u8; 16];
            b[..self.used].copy_from_slice(&self.buf[..self.used]);
            b[self.used] = 1;
            self.blocks(&b, 0);
        }
        let [mut h0, mut h1, mut h2, mut h3, mut h4] = self.h;
        // Full carry.
        let mut c = h1 >> 26;
        h1 &= 0x3ff_ffff;
        h2 += c;
        c = h2 >> 26;
        h2 &= 0x3ff_ffff;
        h3 += c;
        c = h3 >> 26;
        h3 &= 0x3ff_ffff;
        h4 += c;
        c = h4 >> 26;
        h4 &= 0x3ff_ffff;
        h0 += c * 5;
        c = h0 >> 26;
        h0 &= 0x3ff_ffff;
        h1 += c;
        // g = h - p
        let mut g0 = h0.wrapping_add(5);
        c = g0 >> 26;
        g0 &= 0x3ff_ffff;
        let mut g1 = h1.wrapping_add(c);
        c = g1 >> 26;
        g1 &= 0x3ff_ffff;
        let mut g2 = h2.wrapping_add(c);
        c = g2 >> 26;
        g2 &= 0x3ff_ffff;
        let mut g3 = h3.wrapping_add(c);
        c = g3 >> 26;
        g3 &= 0x3ff_ffff;
        let g4 = h4.wrapping_add(c).wrapping_sub(1 << 26);
        // Select h if h < p, else g.
        let mask = (g4 >> 31).wrapping_sub(1);
        let nm = !mask;
        h0 = (h0 & nm) | (g0 & mask);
        h1 = (h1 & nm) | (g1 & mask);
        h2 = (h2 & nm) | (g2 & mask);
        h3 = (h3 & nm) | (g3 & mask);
        h4 = (h4 & nm) | (g4 & mask);
        // h = h % 2^128, then + pad.
        let w0 = h0 | (h1 << 26);
        let w1 = (h1 >> 6) | (h2 << 20);
        let w2 = (h2 >> 12) | (h3 << 14);
        let w3 = (h3 >> 18) | (h4 << 8);
        let mut out = [0u8; 16];
        let mut f: u64 = w0 as u64 + self.pad[0] as u64;
        out[0..4].copy_from_slice(&(f as u32).to_le_bytes());
        f = w1 as u64 + self.pad[1] as u64 + (f >> 32);
        out[4..8].copy_from_slice(&(f as u32).to_le_bytes());
        f = w2 as u64 + self.pad[2] as u64 + (f >> 32);
        out[8..12].copy_from_slice(&(f as u32).to_le_bytes());
        f = w3 as u64 + self.pad[3] as u64 + (f >> 32);
        out[12..16].copy_from_slice(&(f as u32).to_le_bytes());
        out
    }
}

pub fn mac(key: &[u8; 32], msg: &[u8]) -> [u8; 16] {
    let mut p = Poly1305::new(key);
    p.update(msg);
    p.finish()
}
