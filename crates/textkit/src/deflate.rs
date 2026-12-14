//! DEFLATE (RFC 1951) compression and decompression, and the gzip
//! container (RFC 1952).
//!
//! The compressor uses LZ77 with hash chains and dynamic Huffman codes
//! (falling back to stored blocks for incompressible data).

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

// ---------------------------------------------------------------------------
// Bit I/O

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    bit: u32,
    nbits: u32,
}

impl BitReader<'_> {
    fn need(&mut self, n: u32) -> Result<(), String> {
        while self.nbits < n {
            let b = *self.data.get(self.pos).ok_or("unexpected end of data")?;
            self.pos += 1;
            self.bit |= (b as u32) << self.nbits;
            self.nbits += 8;
        }
        Ok(())
    }

    fn bits(&mut self, n: u32) -> Result<u32, String> {
        if n == 0 {
            return Ok(0);
        }
        self.need(n)?;
        let v = self.bit & ((1u32 << n) - 1);
        self.bit >>= n;
        self.nbits -= n;
        Ok(v)
    }

    fn align(&mut self) {
        self.bit = 0;
        self.nbits = 0;
    }
}

struct BitWriter {
    out: Vec<u8>,
    bit: u32,
    nbits: u32,
}

impl BitWriter {
    fn put(&mut self, v: u32, n: u32) {
        self.bit |= v << self.nbits;
        self.nbits += n;
        while self.nbits >= 8 {
            self.out.push(self.bit as u8);
            self.bit >>= 8;
            self.nbits -= 8;
        }
    }

    /// Huffman codes are sent most-significant bit first.
    fn put_code(&mut self, code: u32, len: u32) {
        let mut rev = 0;
        for i in 0..len {
            rev |= ((code >> i) & 1) << (len - 1 - i);
        }
        self.put(rev, len);
    }

    fn flush(&mut self) {
        if self.nbits > 0 {
            self.out.push(self.bit as u8);
            self.bit = 0;
            self.nbits = 0;
        }
    }
}

// ---------------------------------------------------------------------------
// Tables

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
const CL_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// Canonical Huffman decoding table: (counts per length, symbols sorted).
struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huffman {
    fn new(lengths: &[u8]) -> Result<Huffman, String> {
        let mut counts = [0u16; 16];
        for &l in lengths {
            counts[l as usize] += 1;
        }
        counts[0] = 0;
        let mut offs = [0u16; 16];
        for i in 1..16 {
            offs[i] = offs[i - 1] + counts[i - 1];
        }
        let mut symbols = vec![0u16; lengths.len()];
        for (s, &l) in lengths.iter().enumerate() {
            if l != 0 {
                symbols[offs[l as usize] as usize] = s as u16;
                offs[l as usize] += 1;
            }
        }
        Ok(Huffman { counts, symbols })
    }

    fn decode(&self, br: &mut BitReader) -> Result<u16, String> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            code |= br.bits(1)? as i32;
            let count = self.counts[len] as i32;
            if code - count < first {
                return Ok(self.symbols[(index + (code - first)) as usize]);
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        Err(String::from("invalid Huffman code"))
    }
}

fn fixed_lengths() -> (Vec<u8>, Vec<u8>) {
    let mut lit = vec![0u8; 288];
    for (i, l) in lit.iter_mut().enumerate() {
        *l = match i {
            0..=143 => 8,
            144..=255 => 9,
            256..=279 => 7,
            _ => 8,
        };
    }
    (lit, vec![5u8; 30])
}

// ---------------------------------------------------------------------------
// Decompression

/// Decompresses raw DEFLATE data. Returns the output and the number of
/// input bytes consumed.
pub fn inflate(data: &[u8]) -> Result<(Vec<u8>, usize), String> {
    let mut br = BitReader {
        data,
        pos: 0,
        bit: 0,
        nbits: 0,
    };
    let mut out: Vec<u8> = Vec::new();
    loop {
        let last = br.bits(1)?;
        match br.bits(2)? {
            0 => {
                br.align();
                if br.pos + 4 > data.len() {
                    return Err(String::from("truncated stored block"));
                }
                let len = u16::from_le_bytes([data[br.pos], data[br.pos + 1]]) as usize;
                let nlen = u16::from_le_bytes([data[br.pos + 2], data[br.pos + 3]]) as usize;
                if len != !nlen & 0xffff {
                    return Err(String::from("corrupt stored block"));
                }
                br.pos += 4;
                if br.pos + len > data.len() {
                    return Err(String::from("truncated stored block"));
                }
                out.extend_from_slice(&data[br.pos..br.pos + len]);
                br.pos += len;
            }
            1 => {
                let (l, d) = fixed_lengths();
                block(&mut br, &mut out, &Huffman::new(&l)?, &Huffman::new(&d)?)?;
            }
            2 => {
                let hlit = br.bits(5)? as usize + 257;
                let hdist = br.bits(5)? as usize + 1;
                let hclen = br.bits(4)? as usize + 4;
                let mut cl = [0u8; 19];
                for &o in CL_ORDER.iter().take(hclen) {
                    cl[o] = br.bits(3)? as u8;
                }
                let clh = Huffman::new(&cl)?;
                let mut lens = Vec::with_capacity(hlit + hdist);
                while lens.len() < hlit + hdist {
                    let sym = clh.decode(&mut br)?;
                    match sym {
                        0..=15 => lens.push(sym as u8),
                        16 => {
                            let prev = *lens.last().ok_or("repeat with no previous length")?;
                            for _ in 0..3 + br.bits(2)? {
                                lens.push(prev);
                            }
                        }
                        17 => {
                            let n = 3 + br.bits(3)? as usize;
                            lens.resize(lens.len() + n, 0);
                        }
                        _ => {
                            let n = 11 + br.bits(7)? as usize;
                            lens.resize(lens.len() + n, 0);
                        }
                    }
                }
                if lens.len() > hlit + hdist {
                    return Err(String::from("too many code lengths"));
                }
                let lit = Huffman::new(&lens[..hlit])?;
                let dist = Huffman::new(&lens[hlit..])?;
                block(&mut br, &mut out, &lit, &dist)?;
            }
            _ => return Err(String::from("invalid block type")),
        }
        if last == 1 {
            break;
        }
    }
    Ok((out, br.pos))
}

fn block(
    br: &mut BitReader,
    out: &mut Vec<u8>,
    lit: &Huffman,
    dist: &Huffman,
) -> Result<(), String> {
    loop {
        let sym = lit.decode(br)? as usize;
        if sym < 256 {
            out.push(sym as u8);
        } else if sym == 256 {
            return Ok(());
        } else {
            let i = sym - 257;
            if i >= 29 {
                return Err(String::from("invalid length code"));
            }
            let len = LEN_BASE[i] as usize + br.bits(LEN_EXTRA[i] as u32)? as usize;
            let d = dist.decode(br)? as usize;
            if d >= 30 {
                return Err(String::from("invalid distance code"));
            }
            let dist = DIST_BASE[d] as usize + br.bits(DIST_EXTRA[d] as u32)? as usize;
            if dist > out.len() {
                return Err(String::from("distance too far back"));
            }
            let start = out.len() - dist;
            for k in 0..len {
                let b = out[start + k];
                out.push(b);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Compression

enum Tok {
    Lit(u8),
    Match(u16, u16),
}

const WINDOW: usize = 32 * 1024;
const HASH_BITS: u32 = 15;

/// LZ77 with hash chains; `level` 1..9 bounds the chain length.
fn lz77(data: &[u8], level: u32) -> Vec<Tok> {
    let max_chain = match level {
        0..=3 => 8,
        4..=6 => 64,
        _ => 512,
    };
    let mut head = vec![usize::MAX; 1 << HASH_BITS];
    let mut prev = vec![usize::MAX; WINDOW];
    let hash = |i: usize| -> usize {
        let v = (data[i] as u32) << 16 | (data[i + 1] as u32) << 8 | data[i + 2] as u32;
        (v.wrapping_mul(2_654_435_761) >> (32 - HASH_BITS)) as usize
    };
    let mut toks = Vec::new();
    let mut i = 0;
    let insert = |head: &mut Vec<usize>, prev: &mut Vec<usize>, i: usize| {
        if i + 2 < data.len() {
            let h = hash(i);
            prev[i % WINDOW] = head[h];
            head[h] = i;
        }
    };
    while i < data.len() {
        let mut best = (0usize, 0usize);
        if i + 2 < data.len() {
            let mut cand = head[hash(i)];
            let mut chain = 0;
            while cand != usize::MAX && i - cand < WINDOW && chain < max_chain {
                let maxlen = (data.len() - i).min(258);
                let mut l = 0;
                while l < maxlen && data[cand + l] == data[i + l] {
                    l += 1;
                }
                if l > best.0 {
                    best = (l, i - cand);
                    if l == maxlen {
                        break;
                    }
                }
                let next = prev[cand % WINDOW];
                if next == usize::MAX || next >= cand {
                    break;
                }
                cand = next;
                chain += 1;
            }
        }
        if best.0 >= 3 {
            toks.push(Tok::Match(best.0 as u16, best.1 as u16));
            for k in 0..best.0 {
                insert(&mut head, &mut prev, i + k);
            }
            i += best.0;
        } else {
            toks.push(Tok::Lit(data[i]));
            insert(&mut head, &mut prev, i);
            i += 1;
        }
    }
    toks
}

fn len_code(len: u16) -> (usize, u32, u32) {
    let i = LEN_BASE.iter().rposition(|&b| b <= len).unwrap();
    (257 + i, LEN_EXTRA[i] as u32, (len - LEN_BASE[i]) as u32)
}

fn dist_code(d: u16) -> (usize, u32, u32) {
    let i = DIST_BASE.iter().rposition(|&b| b <= d).unwrap();
    (i, DIST_EXTRA[i] as u32, (d - DIST_BASE[i]) as u32)
}

/// Code lengths (at most `limit` bits) for the given frequencies.
fn build_lengths(freq: &[u32], limit: u8) -> Vec<u8> {
    let n = freq.len();
    let mut lens = vec![0u8; n];
    let used: Vec<usize> = (0..n).filter(|&i| freq[i] > 0).collect();
    if used.is_empty() {
        return lens;
    }
    if used.len() == 1 {
        lens[used[0]] = 1;
        return lens;
    }
    // Package-merge would be optimal; a simple Huffman tree plus length
    // limiting by flattening is good enough here.
    let mut nodes: Vec<(u64, Option<usize>, usize, usize)> = Vec::new(); // (weight, leaf, l, r)
    let mut heap: Vec<(u64, usize)> = Vec::new();
    for &s in &used {
        nodes.push((freq[s] as u64, Some(s), 0, 0));
        heap.push((freq[s] as u64, nodes.len() - 1));
    }
    while heap.len() > 1 {
        heap.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
        let a = heap.pop().unwrap();
        let b = heap.pop().unwrap();
        nodes.push((a.0 + b.0, None, a.1, b.1));
        heap.push((a.0 + b.0, nodes.len() - 1));
    }
    let root = heap[0].1;
    let mut stack = vec![(root, 0u8)];
    while let Some((idx, depth)) = stack.pop() {
        let (_, leaf, l, r) = nodes[idx];
        match leaf {
            Some(s) => lens[s] = depth.max(1),
            None => {
                stack.push((l, depth + 1));
                stack.push((r, depth + 1));
            }
        }
    }
    // Limit lengths: clamp and then fix the Kraft inequality.
    let max = limit as usize;
    if lens.iter().any(|&l| l as usize > max) {
        for l in lens.iter_mut() {
            if *l as usize > max {
                *l = max as u8;
            }
        }
        loop {
            let kraft: u64 = lens
                .iter()
                .filter(|&&l| l > 0)
                .map(|&l| 1u64 << (max - l as usize))
                .sum();
            if kraft <= 1u64 << max {
                break;
            }
            // Lengthen the longest code that is still shorter than max.
            let i = (0..n)
                .filter(|&i| lens[i] > 0 && (lens[i] as usize) < max)
                .max_by_key(|&i| (lens[i], core::cmp::Reverse(freq[i])))
                .unwrap();
            lens[i] += 1;
        }
    }
    lens
}

/// Canonical codes for the given lengths.
fn codes(lens: &[u8]) -> Vec<u32> {
    let mut count = [0u32; 16];
    for &l in lens {
        count[l as usize] += 1;
    }
    count[0] = 0;
    let mut next = [0u32; 16];
    let mut code = 0;
    for bits in 1..16 {
        code = (code + count[bits - 1]) << 1;
        next[bits] = code;
    }
    lens.iter()
        .map(|&l| {
            if l == 0 {
                0
            } else {
                let c = next[l as usize];
                next[l as usize] += 1;
                c
            }
        })
        .collect()
}

/// Run-length encodes code lengths with symbols 16/17/18.
fn rle_lengths(lens: &[u8]) -> Vec<(u8, u8)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lens.len() {
        let l = lens[i];
        let mut run = 1;
        while i + run < lens.len() && lens[i + run] == l {
            run += 1;
        }
        if l == 0 && run >= 3 {
            let r = run.min(138);
            if r >= 11 {
                out.push((18, (r - 11) as u8));
            } else {
                out.push((17, (r - 3) as u8));
            }
            i += r;
        } else if l != 0 && run >= 4 {
            out.push((l, 0));
            let r = (run - 1).min(6);
            out.push((16, (r - 3) as u8));
            i += 1 + r;
        } else {
            out.push((l, 0));
            i += 1;
        }
    }
    out
}

/// Compresses `data` as raw DEFLATE (one dynamic block, or stored blocks).
pub fn deflate(data: &[u8], level: u32) -> Vec<u8> {
    deflate_chunk(data, level, true)
}

/// Compresses one piece of a stream that is compressed in independent
/// pieces (for example by several threads). A piece that is not `last`
/// ends with an empty stored block, so it ends on a byte boundary and the
/// pieces can simply be concatenated.
pub fn deflate_chunk(data: &[u8], level: u32, last: bool) -> Vec<u8> {
    let toks = if level == 0 {
        Vec::new()
    } else {
        lz77(data, level)
    };
    let mut bw = BitWriter {
        out: Vec::new(),
        bit: 0,
        nbits: 0,
    };
    if level > 0 {
        let mut lf = vec![0u32; 286];
        let mut df = vec![0u32; 30];
        for t in &toks {
            match t {
                Tok::Lit(b) => lf[*b as usize] += 1,
                Tok::Match(l, d) => {
                    lf[len_code(*l).0] += 1;
                    df[dist_code(*d).0] += 1;
                }
            }
        }
        lf[256] += 1;
        if df.iter().all(|&f| f == 0) {
            df[0] = 1;
        }
        let ll = build_lengths(&lf, 15);
        let dl = build_lengths(&df, 15);
        let hlit = (257..=286)
            .rev()
            .find(|&n| ll[n - 1] != 0)
            .unwrap_or(257)
            .max(257);
        let hdist = (1..=30).rev().find(|&n| dl[n - 1] != 0).unwrap_or(1);
        let mut all = ll[..hlit].to_vec();
        all.extend_from_slice(&dl[..hdist]);
        let rle = rle_lengths(&all);
        let mut cf = vec![0u32; 19];
        for (s, _) in &rle {
            cf[*s as usize] += 1;
        }
        let cl = build_lengths(&cf, 7);
        let hclen = (4..=19)
            .rev()
            .find(|&n| cl[CL_ORDER[n - 1]] != 0)
            .unwrap_or(4);
        let lc = codes(&ll);
        let dc = codes(&dl);
        let cc = codes(&cl);
        bw.put(last as u32, 1);
        bw.put(2, 2);
        bw.put((hlit - 257) as u32, 5);
        bw.put((hdist - 1) as u32, 5);
        bw.put((hclen - 4) as u32, 4);
        for &o in CL_ORDER.iter().take(hclen) {
            bw.put(cl[o] as u32, 3);
        }
        for (s, extra) in &rle {
            bw.put_code(cc[*s as usize], cl[*s as usize] as u32);
            match s {
                16 => bw.put(*extra as u32, 2),
                17 => bw.put(*extra as u32, 3),
                18 => bw.put(*extra as u32, 7),
                _ => {}
            }
        }
        for t in &toks {
            match t {
                Tok::Lit(b) => bw.put_code(lc[*b as usize], ll[*b as usize] as u32),
                Tok::Match(l, d) => {
                    let (c, eb, ev) = len_code(*l);
                    bw.put_code(lc[c], ll[c] as u32);
                    bw.put(ev, eb);
                    let (c, eb, ev) = dist_code(*d);
                    bw.put_code(dc[c], dl[c] as u32);
                    bw.put(ev, eb);
                }
            }
        }
        bw.put_code(lc[256], ll[256] as u32);
        if !last {
            // Empty stored block: BFINAL 0, type 00, align, LEN 0, NLEN ~0.
            bw.put(0, 3);
            bw.flush();
            bw.out.extend_from_slice(&[0, 0, 0xff, 0xff]);
        }
        bw.flush();
        // Use stored blocks if compression did not help.
        if bw.out.len() < data.len() + data.len() / 65535 * 5 + 5 {
            return bw.out;
        }
        bw.out.clear();
    }
    let chunks: Vec<&[u8]> = if data.is_empty() {
        vec![&[][..]]
    } else {
        data.chunks(65535).collect()
    };
    let n = chunks.len();
    for (k, c) in chunks.into_iter().enumerate() {
        bw.out.push((last && k + 1 == n) as u8);
        bw.out.extend_from_slice(&(c.len() as u16).to_le_bytes());
        bw.out.extend_from_slice(&(!(c.len() as u16)).to_le_bytes());
        bw.out.extend_from_slice(c);
    }
    bw.out
}

// ---------------------------------------------------------------------------
// gzip

/// Wraps data in a gzip member. `name` is stored as the original file name.
pub fn gzip(data: &[u8], level: u32, name: Option<&str>, mtime: u32) -> Vec<u8> {
    gzip_member(&deflate(data, level), data, level, name, mtime)
}

/// A gzip member around already-compressed raw DEFLATE data `raw` of the
/// original `data`.
pub fn gzip_member(raw: &[u8], data: &[u8], level: u32, name: Option<&str>, mtime: u32) -> Vec<u8> {
    let mut out = vec![0x1f, 0x8b, 8, if name.is_some() { 8 } else { 0 }];
    out.extend_from_slice(&mtime.to_le_bytes());
    out.push(if level >= 9 { 2 } else { 0 });
    out.push(3); // OS: Unix
    if let Some(n) = name {
        out.extend_from_slice(n.as_bytes());
        out.push(0);
    }
    out.extend_from_slice(raw);
    out.extend_from_slice(&crate::hash::crc32(data).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out
}

/// Decompresses all gzip members in `data`.
pub fn gunzip(mut data: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        if data.len() < 18 || data[0] != 0x1f || data[1] != 0x8b {
            return Err(String::from("not in gzip format"));
        }
        if data[2] != 8 {
            return Err(String::from("unknown compression method"));
        }
        let flags = data[3];
        let mut p = 10;
        if flags & 4 != 0 {
            let xlen = u16::from_le_bytes([data[p], data[p + 1]]) as usize;
            p += 2 + xlen;
        }
        for bit in [8u8, 16] {
            if flags & bit != 0 {
                while p < data.len() && data[p] != 0 {
                    p += 1;
                }
                p += 1;
            }
        }
        if flags & 2 != 0 {
            p += 2;
        }
        if p >= data.len() {
            return Err(String::from("truncated header"));
        }
        let (body, used) = inflate(&data[p..])?;
        p += used;
        if p + 8 > data.len() {
            return Err(String::from("truncated trailer"));
        }
        let crc = u32::from_le_bytes(data[p..p + 4].try_into().unwrap());
        let size = u32::from_le_bytes(data[p + 4..p + 8].try_into().unwrap());
        if crc != crate::hash::crc32(&body) || size != body.len() as u32 {
            return Err(String::from("checksum mismatch (corrupt data)"));
        }
        out.extend_from_slice(&body);
        data = &data[p + 8..];
        if data.iter().all(|&b| b == 0) {
            return Ok(out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(data: &[u8]) {
        for level in [0, 1, 6, 9] {
            let c = deflate(data, level);
            let (d, used) = inflate(&c).unwrap();
            assert_eq!(d, data, "level {level}");
            assert_eq!(used, c.len());
        }
        let g = gzip(data, 6, Some("x"), 0);
        assert_eq!(gunzip(&g).unwrap(), data);
    }

    #[test]
    fn round_trips() {
        roundtrip(b"");
        roundtrip(b"a");
        roundtrip(b"hello hello hello hello hello world");
        let text: Vec<u8> = (0..20000u32)
            .flat_map(|i| alloc::format!("line {} of the test {}\n", i, i % 7).into_bytes())
            .collect();
        roundtrip(&text);
        let mut x = 12345u32;
        let noise: Vec<u8> = (0..70000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        roundtrip(&noise);
        let zeros = vec![0u8; 300_000];
        roundtrip(&zeros);
        assert!(deflate(&zeros, 6).len() < 2000);
        assert!(deflate(&text, 6).len() < text.len() / 3);
    }

    #[test]
    fn independent_chunks_concatenate() {
        let text: Vec<u8> = (0..30000u32)
            .flat_map(|i| alloc::format!("row {} {}\n", i, i % 13).into_bytes())
            .collect();
        let mut x = 7u32;
        let noise: Vec<u8> = (0..50000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        for data in [&text[..], &noise[..], b"", b"z"] {
            for level in [0, 1, 6] {
                let pieces: Vec<&[u8]> = if data.is_empty() {
                    vec![data]
                } else {
                    data.chunks(40000).collect()
                };
                let mut raw = Vec::new();
                for (i, p) in pieces.iter().enumerate() {
                    raw.extend(deflate_chunk(p, level, i + 1 == pieces.len()));
                }
                let (d, used) = inflate(&raw).unwrap();
                assert_eq!(d, data, "level {level}");
                assert_eq!(used, raw.len());
                let g = gzip_member(&raw, data, level, None, 0);
                assert_eq!(gunzip(&g).unwrap(), data);
            }
        }
    }

    #[test]
    fn known_stream() {
        // "hello\n" compressed by zlib (raw deflate, fixed Huffman).
        let c = [0xcb, 0x48, 0xcd, 0xc9, 0xc9, 0xe7, 0x02, 0x00];
        assert_eq!(inflate(&c).unwrap().0, b"hello\n");
    }

    #[test]
    fn corrupt_input() {
        assert!(gunzip(b"not gzip at all, sorry").is_err());
        let mut g = gzip(b"some data here", 6, None, 0);
        let n = g.len();
        g[n - 6] ^= 1;
        assert!(gunzip(&g).is_err());
    }
}
