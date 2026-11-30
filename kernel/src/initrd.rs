//! Initial RAM archive embedded in the kernel image.
//!
//! Format (little endian, see `xtask`): magic `RUXARCH1`, `u32` entry
//! count, then per entry: `u16` path length, `u16` mode, `u32` data size,
//! path bytes, data bytes, padding to 4 bytes.

static INITRD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/initrd.bin"));

pub struct Entry {
    pub path: &'static str,
    pub mode: u16,
    pub data: &'static [u8],
}

pub fn entries() -> impl Iterator<Item = Entry> {
    let d = INITRD;
    let ok = d.len() >= 12 && &d[..8] == b"RUXARCH1";
    let count = if ok {
        u32::from_le_bytes(d[8..12].try_into().unwrap()) as usize
    } else {
        0
    };
    let mut off = 12;
    (0..count).map_while(move |_| {
        let h = d.get(off..off + 8)?;
        let plen = u16::from_le_bytes([h[0], h[1]]) as usize;
        let mode = u16::from_le_bytes([h[2], h[3]]);
        let size = u32::from_le_bytes([h[4], h[5], h[6], h[7]]) as usize;
        let p = off + 8;
        let path = core::str::from_utf8(d.get(p..p + plen)?).ok()?;
        let data = d.get(p + plen..p + plen + size)?;
        off = (p + plen + size + 3) & !3;
        Some(Entry { path, mode, data })
    })
}

pub fn find(path: &str) -> Option<&'static [u8]> {
    let path = path.trim_start_matches('/');
    entries().find(|e| e.path == path).map(|e| e.data)
}

pub fn size() -> usize {
    INITRD.len()
}
