//! ext2 (revision 1) file system implementation.
//!
//! Generic over a byte-addressed [`BlockDevice`], so the same code runs in
//! the kernel (on a virtio disk) and on the host (`mkfs-rux`, tests).
//! Supported: 1/2/4 KiB blocks, direct/indirect/double/triple indirect
//! blocks, the `filetype` directory feature, fast and slow symlinks,
//! device nodes, hard links. Not supported: journaling (ext3), extents
//! (ext4), htree directories (read as linear directories).

#![no_std]

extern crate alloc;

mod mkfs;

pub use mkfs::{mkfs, MkfsOptions};

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

pub const MAGIC: u16 = 0xef53;
pub const ROOT_INO: u32 = 2;
const INCOMPAT_FILETYPE: u32 = 0x2;
const SUPPORTED_INCOMPAT: u32 = INCOMPAT_FILETYPE;

pub const S_IFMT: u16 = 0o170000;
pub const S_IFDIR: u16 = 0o040000;
pub const S_IFREG: u16 = 0o100000;
pub const S_IFLNK: u16 = 0o120000;
pub const S_IFCHR: u16 = 0o020000;
pub const S_IFBLK: u16 = 0o060000;
pub const S_IFIFO: u16 = 0o010000;
pub const S_IFSOCK: u16 = 0o140000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Io,
    NotExt2,
    Unsupported,
    Corrupt,
    NotFound,
    Exists,
    NotDir,
    IsDir,
    NotEmpty,
    NoSpace,
    Invalid,
    NameTooLong,
    TooBig,
}

pub type Result<T> = core::result::Result<T, Error>;

/// A device addressed in bytes. Offsets and lengths are multiples of 512.
pub trait BlockDevice {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<()>;
    fn write_at(&mut self, offset: u64, buf: &[u8]) -> Result<()>;
}

impl BlockDevice for Vec<u8> {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<()> {
        let o = offset as usize;
        let src = self.get(o..o + buf.len()).ok_or(Error::Io)?;
        buf.copy_from_slice(src);
        Ok(())
    }
    fn write_at(&mut self, offset: u64, buf: &[u8]) -> Result<()> {
        let o = offset as usize;
        let dst = self.get_mut(o..o + buf.len()).ok_or(Error::Io)?;
        dst.copy_from_slice(buf);
        Ok(())
    }
}

pub(crate) fn rd16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
pub(crate) fn rd32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}
pub(crate) fn wr16(b: &mut [u8], o: usize, v: u16) {
    b[o..o + 2].copy_from_slice(&v.to_le_bytes());
}
pub(crate) fn wr32(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}

/// On-disk inode (the first 128 bytes).
#[derive(Debug, Clone)]
pub struct Inode {
    pub mode: u16,
    pub uid: u16,
    pub size: u32,
    pub atime: u32,
    pub ctime: u32,
    pub mtime: u32,
    pub dtime: u32,
    pub gid: u16,
    pub links: u16,
    /// Allocated space in 512-byte units.
    pub blocks: u32,
    pub flags: u32,
    pub block: [u32; 15],
    raw: [u8; 128],
}

impl Inode {
    fn parse(b: &[u8]) -> Inode {
        let mut block = [0u32; 15];
        for (i, x) in block.iter_mut().enumerate() {
            *x = rd32(b, 40 + i * 4);
        }
        let mut raw = [0u8; 128];
        raw.copy_from_slice(&b[..128]);
        Inode {
            mode: rd16(b, 0),
            uid: rd16(b, 2),
            size: rd32(b, 4),
            atime: rd32(b, 8),
            ctime: rd32(b, 12),
            mtime: rd32(b, 16),
            dtime: rd32(b, 20),
            gid: rd16(b, 24),
            links: rd16(b, 26),
            blocks: rd32(b, 28),
            flags: rd32(b, 32),
            block,
            raw,
        }
    }

    fn serialize(&self) -> [u8; 128] {
        let mut b = self.raw;
        wr16(&mut b, 0, self.mode);
        wr16(&mut b, 2, self.uid);
        wr32(&mut b, 4, self.size);
        wr32(&mut b, 8, self.atime);
        wr32(&mut b, 12, self.ctime);
        wr32(&mut b, 16, self.mtime);
        wr32(&mut b, 20, self.dtime);
        wr16(&mut b, 24, self.gid);
        wr16(&mut b, 26, self.links);
        wr32(&mut b, 28, self.blocks);
        wr32(&mut b, 32, self.flags);
        for (i, x) in self.block.iter().enumerate() {
            wr32(&mut b, 40 + i * 4, *x);
        }
        b
    }

    fn empty(mode: u16, uid: u16, gid: u16, now: u32) -> Inode {
        Inode {
            mode,
            uid,
            size: 0,
            atime: now,
            ctime: now,
            mtime: now,
            dtime: 0,
            gid,
            links: 0,
            blocks: 0,
            flags: 0,
            block: [0; 15],
            raw: [0; 128],
        }
    }

    pub fn kind(&self) -> u16 {
        self.mode & S_IFMT
    }

    pub fn is_dir(&self) -> bool {
        self.kind() == S_IFDIR
    }

    /// Device number of a device node.
    pub fn rdev(&self) -> u32 {
        if self.block[0] != 0 {
            self.block[0]
        } else {
            // "new" encoding in block[1]
            let d = self.block[1];
            ((d & 0xfff00) >> 8) << 8 | (d & 0xff)
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Group {
    block_bitmap: u32,
    inode_bitmap: u32,
    inode_table: u32,
    free_blocks: u16,
    free_inodes: u16,
    used_dirs: u16,
}

/// A directory entry.
#[derive(Debug, Clone)]
pub struct DirEntry {
    pub name: String,
    pub ino: u32,
    /// ext2 file type: 1 reg, 2 dir, 3 chr, 4 blk, 5 fifo, 6 sock, 7 symlink.
    pub kind: u8,
}

pub fn ftype_of_mode(mode: u16) -> u8 {
    match mode & S_IFMT {
        S_IFREG => 1,
        S_IFDIR => 2,
        S_IFCHR => 3,
        S_IFBLK => 4,
        S_IFIFO => 5,
        S_IFSOCK => 6,
        S_IFLNK => 7,
        _ => 0,
    }
}

/// File system statistics.
#[derive(Debug, Clone, Copy)]
pub struct StatFs {
    pub block_size: u32,
    pub blocks: u32,
    pub free_blocks: u32,
    pub inodes: u32,
    pub free_inodes: u32,
}

pub struct Ext2<D: BlockDevice> {
    dev: D,
    sb: [u8; 1024],
    pub block_size: u32,
    inode_size: u32,
    inodes_per_group: u32,
    blocks_per_group: u32,
    first_data_block: u32,
    blocks_count: u32,
    inodes_count: u32,
    filetype: bool,
    groups: Vec<Group>,
    /// Current time (seconds since the epoch) used for timestamps.
    pub now: u32,
}

impl<D: BlockDevice> Ext2<D> {
    /// Opens an existing file system.
    pub fn mount(mut dev: D) -> Result<Self> {
        let mut sb = [0u8; 1024];
        dev.read_at(1024, &mut sb)?;
        if rd16(&sb, 56) != MAGIC {
            return Err(Error::NotExt2);
        }
        let incompat = rd32(&sb, 96);
        if incompat & !SUPPORTED_INCOMPAT != 0 {
            return Err(Error::Unsupported);
        }
        let rev = rd32(&sb, 76);
        let log = rd32(&sb, 24);
        if log > 2 {
            return Err(Error::Unsupported);
        }
        let block_size = 1024 << log;
        let mut fs = Ext2 {
            dev,
            sb,
            block_size,
            inode_size: if rev >= 1 { rd16(&sb, 88) as u32 } else { 128 },
            inodes_per_group: rd32(&sb, 40),
            blocks_per_group: rd32(&sb, 32),
            first_data_block: rd32(&sb, 20),
            blocks_count: rd32(&sb, 4),
            inodes_count: rd32(&sb, 0),
            filetype: incompat & INCOMPAT_FILETYPE != 0,
            groups: Vec::new(),
            now: rd32(&sb, 48),
        };
        if fs.inodes_per_group == 0 || fs.blocks_per_group == 0 || fs.inode_size < 128 {
            return Err(Error::Corrupt);
        }
        let ngroups = (fs.blocks_count - fs.first_data_block).div_ceil(fs.blocks_per_group);
        let gdt_block = fs.first_data_block + 1;
        let gdt_bytes = (ngroups as usize * 32).next_multiple_of(block_size as usize);
        let mut gdt = vec![0u8; gdt_bytes];
        fs.dev
            .read_at(gdt_block as u64 * block_size as u64, &mut gdt)?;
        for g in 0..ngroups as usize {
            let d = &gdt[g * 32..];
            fs.groups.push(Group {
                block_bitmap: rd32(d, 0),
                inode_bitmap: rd32(d, 4),
                inode_table: rd32(d, 8),
                free_blocks: rd16(d, 12),
                free_inodes: rd16(d, 14),
                used_dirs: rd16(d, 16),
            });
        }
        Ok(fs)
    }

    pub fn device(&mut self) -> &mut D {
        &mut self.dev
    }

    pub fn into_device(self) -> D {
        self.dev
    }

    pub fn statfs(&self) -> StatFs {
        StatFs {
            block_size: self.block_size,
            blocks: self.blocks_count,
            free_blocks: rd32(&self.sb, 12),
            inodes: self.inodes_count,
            free_inodes: rd32(&self.sb, 16),
        }
    }

    // ---- raw blocks ----

    fn block_off(&self, b: u32) -> u64 {
        b as u64 * self.block_size as u64
    }

    pub fn read_block(&mut self, b: u32, buf: &mut [u8]) -> Result<()> {
        if b >= self.blocks_count {
            return Err(Error::Corrupt);
        }
        let off = self.block_off(b);
        self.dev.read_at(off, buf)
    }

    fn write_block(&mut self, b: u32, buf: &[u8]) -> Result<()> {
        if b >= self.blocks_count {
            return Err(Error::Corrupt);
        }
        let off = self.block_off(b);
        self.dev.write_at(off, buf)
    }

    fn zero_block(&mut self, b: u32) -> Result<()> {
        let z = vec![0u8; self.block_size as usize];
        self.write_block(b, &z)
    }

    fn write_super(&mut self) -> Result<()> {
        wr32(&mut self.sb, 48, self.now); // s_wtime
        let sb = self.sb;
        self.dev.write_at(1024, &sb)
    }

    fn write_group(&mut self, g: usize) -> Result<()> {
        let per_block = self.block_size as usize / 32;
        let blk = self.first_data_block as usize + 1 + g / per_block;
        let mut buf = vec![0u8; self.block_size as usize];
        self.read_block(blk as u32, &mut buf)?;
        let o = (g % per_block) * 32;
        let gr = self.groups[g];
        wr32(&mut buf, o, gr.block_bitmap);
        wr32(&mut buf, o + 4, gr.inode_bitmap);
        wr32(&mut buf, o + 8, gr.inode_table);
        wr16(&mut buf, o + 12, gr.free_blocks);
        wr16(&mut buf, o + 14, gr.free_inodes);
        wr16(&mut buf, o + 16, gr.used_dirs);
        self.write_block(blk as u32, &buf)
    }

    fn adjust_free(&mut self, blocks: i32, inodes: i32) -> Result<()> {
        let fb = rd32(&self.sb, 12) as i64 + blocks as i64;
        let fi = rd32(&self.sb, 16) as i64 + inodes as i64;
        wr32(&mut self.sb, 12, fb.max(0) as u32);
        wr32(&mut self.sb, 16, fi.max(0) as u32);
        self.write_super()
    }

    // ---- inodes ----

    fn inode_loc(&self, ino: u32) -> Result<(u64, usize)> {
        if ino == 0 || ino > self.inodes_count {
            return Err(Error::Corrupt);
        }
        let g = ((ino - 1) / self.inodes_per_group) as usize;
        let idx = (ino - 1) % self.inodes_per_group;
        let off = self.block_off(self.groups[g].inode_table) + idx as u64 * self.inode_size as u64;
        Ok((off, self.inode_size as usize))
    }

    pub fn read_inode(&mut self, ino: u32) -> Result<Inode> {
        let (off, _) = self.inode_loc(ino)?;
        // Read the containing 512-byte sector.
        let sector = off & !511;
        let mut buf = [0u8; 512];
        self.dev.read_at(sector, &mut buf)?;
        let o = (off - sector) as usize;
        Ok(Inode::parse(&buf[o..o + 128]))
    }

    pub fn write_inode(&mut self, ino: u32, inode: &Inode) -> Result<()> {
        let (off, _) = self.inode_loc(ino)?;
        let sector = off & !511;
        let mut buf = [0u8; 512];
        self.dev.read_at(sector, &mut buf)?;
        let o = (off - sector) as usize;
        buf[o..o + 128].copy_from_slice(&inode.serialize());
        self.dev.write_at(sector, &buf)
    }

    // ---- allocation ----

    fn alloc_bit(&mut self, bitmap_block: u32, limit: u32) -> Result<Option<u32>> {
        let mut buf = vec![0u8; self.block_size as usize];
        self.read_block(bitmap_block, &mut buf)?;
        for i in 0..limit {
            let (byte, bit) = ((i / 8) as usize, i % 8);
            if buf[byte] & (1 << bit) == 0 {
                buf[byte] |= 1 << bit;
                self.write_block(bitmap_block, &buf)?;
                return Ok(Some(i));
            }
        }
        Ok(None)
    }

    fn free_bit(&mut self, bitmap_block: u32, i: u32) -> Result<bool> {
        let mut buf = vec![0u8; self.block_size as usize];
        self.read_block(bitmap_block, &mut buf)?;
        let (byte, bit) = ((i / 8) as usize, i % 8);
        let was = buf[byte] & (1 << bit) != 0;
        buf[byte] &= !(1 << bit);
        self.write_block(bitmap_block, &buf)?;
        Ok(was)
    }

    fn group_blocks(&self, g: usize) -> u32 {
        let start = self.first_data_block + g as u32 * self.blocks_per_group;
        (self.blocks_count - start).min(self.blocks_per_group)
    }

    /// Allocates a zeroed block, preferring group `goal`.
    fn alloc_block(&mut self, goal: usize) -> Result<u32> {
        let n = self.groups.len();
        for k in 0..n {
            let g = (goal + k) % n;
            if self.groups[g].free_blocks == 0 {
                continue;
            }
            let limit = self.group_blocks(g);
            if let Some(i) = self.alloc_bit(self.groups[g].block_bitmap, limit)? {
                self.groups[g].free_blocks -= 1;
                self.write_group(g)?;
                self.adjust_free(-1, 0)?;
                let b = self.first_data_block + g as u32 * self.blocks_per_group + i;
                self.zero_block(b)?;
                return Ok(b);
            }
        }
        Err(Error::NoSpace)
    }

    fn free_block(&mut self, b: u32) -> Result<()> {
        if b < self.first_data_block || b >= self.blocks_count {
            return Err(Error::Corrupt);
        }
        let rel = b - self.first_data_block;
        let g = (rel / self.blocks_per_group) as usize;
        if self.free_bit(self.groups[g].block_bitmap, rel % self.blocks_per_group)? {
            self.groups[g].free_blocks += 1;
            self.write_group(g)?;
            self.adjust_free(1, 0)?;
        }
        Ok(())
    }

    fn alloc_inode(&mut self, dir: bool, goal: usize) -> Result<u32> {
        let n = self.groups.len();
        let first_ino = if rd32(&self.sb, 76) >= 1 {
            rd32(&self.sb, 84)
        } else {
            11
        };
        for k in 0..n {
            let g = (goal + k) % n;
            if self.groups[g].free_inodes == 0 {
                continue;
            }
            let mut buf = vec![0u8; self.block_size as usize];
            self.read_block(self.groups[g].inode_bitmap, &mut buf)?;
            for i in 0..self.inodes_per_group {
                let ino = g as u32 * self.inodes_per_group + i + 1;
                if ino < first_ino {
                    continue;
                }
                let (byte, bit) = ((i / 8) as usize, i % 8);
                if buf[byte] & (1 << bit) == 0 {
                    buf[byte] |= 1 << bit;
                    self.write_block(self.groups[g].inode_bitmap, &buf)?;
                    self.groups[g].free_inodes -= 1;
                    if dir {
                        self.groups[g].used_dirs += 1;
                    }
                    self.write_group(g)?;
                    self.adjust_free(0, -1)?;
                    return Ok(ino);
                }
            }
        }
        Err(Error::NoSpace)
    }

    fn free_inode(&mut self, ino: u32, dir: bool) -> Result<()> {
        let g = ((ino - 1) / self.inodes_per_group) as usize;
        if self.free_bit(
            self.groups[g].inode_bitmap,
            (ino - 1) % self.inodes_per_group,
        )? {
            self.groups[g].free_inodes += 1;
            if dir {
                self.groups[g].used_dirs = self.groups[g].used_dirs.saturating_sub(1);
            }
            self.write_group(g)?;
            self.adjust_free(0, 1)?;
        }
        Ok(())
    }

    fn group_of(&self, ino: u32) -> usize {
        ((ino - 1) / self.inodes_per_group) as usize
    }

    // ---- block mapping ----

    fn ptrs_per_block(&self) -> u32 {
        self.block_size / 4
    }

    fn read_ptr(&mut self, table: u32, i: u32) -> Result<u32> {
        let off = self.block_off(table) + i as u64 * 4;
        let sector = off & !511;
        let mut buf = [0u8; 512];
        self.dev.read_at(sector, &mut buf)?;
        Ok(rd32(&buf, (off - sector) as usize))
    }

    fn write_ptr(&mut self, table: u32, i: u32, v: u32) -> Result<()> {
        let off = self.block_off(table) + i as u64 * 4;
        let sector = off & !511;
        let mut buf = [0u8; 512];
        self.dev.read_at(sector, &mut buf)?;
        wr32(&mut buf, (off - sector) as usize, v);
        self.dev.write_at(sector, &buf)
    }

    /// Path of table indices to logical block `lb`: (root slot, indices).
    fn block_path(&self, lb: u32) -> Result<(usize, Vec<u32>)> {
        let p = self.ptrs_per_block();
        if lb < 12 {
            return Ok((lb as usize, Vec::new()));
        }
        let lb = lb - 12;
        if lb < p {
            return Ok((12, vec![lb]));
        }
        let lb = lb - p;
        if lb < p * p {
            return Ok((13, vec![lb / p, lb % p]));
        }
        let lb = lb - p * p;
        if (lb as u64) < (p as u64).pow(3) {
            return Ok((14, vec![lb / (p * p), (lb / p) % p, lb % p]));
        }
        Err(Error::TooBig)
    }

    /// Physical block of logical block `lb`, allocating if `alloc`.
    fn bmap(&mut self, ino: u32, inode: &mut Inode, lb: u32, alloc: bool) -> Result<Option<u32>> {
        let (slot, path) = self.block_path(lb)?;
        let sectors = self.block_size / 512;
        let goal = self.group_of(ino);
        let mut cur = inode.block[slot];
        if cur == 0 {
            if !alloc {
                return Ok(None);
            }
            cur = self.alloc_block(goal)?;
            inode.block[slot] = cur;
            inode.blocks += sectors;
        }
        for &idx in &path {
            let next = self.read_ptr(cur, idx)?;
            if next == 0 {
                if !alloc {
                    return Ok(None);
                }
                let nb = self.alloc_block(goal)?;
                self.write_ptr(cur, idx, nb)?;
                inode.blocks += sectors;
                cur = nb;
            } else {
                cur = next;
            }
        }
        Ok(Some(cur))
    }

    /// Frees entries `from..` of a table tree of depth `level` rooted at
    /// `table`. Returns whether the whole table is now empty.
    fn free_tree(&mut self, table: u32, level: u32, from: u64, inode: &mut Inode) -> Result<bool> {
        let p = self.ptrs_per_block() as u64;
        let span = p.pow(level - 1);
        let sectors = self.block_size / 512;
        let mut empty = true;
        for i in 0..p {
            let child = self.read_ptr(table, i as u32)?;
            if child == 0 {
                continue;
            }
            let start = i * span;
            if start + span <= from {
                empty = false;
                continue;
            }
            let freed = if level == 1 {
                true
            } else {
                self.free_tree(child, level - 1, from.saturating_sub(start), inode)?
            };
            if freed {
                self.free_block(child)?;
                inode.blocks = inode.blocks.saturating_sub(sectors);
                self.write_ptr(table, i as u32, 0)?;
            } else {
                empty = false;
            }
        }
        Ok(empty)
    }

    /// Frees all data blocks at logical index `>= keep`.
    fn free_blocks_from(&mut self, inode: &mut Inode, keep: u32) -> Result<()> {
        let sectors = self.block_size / 512;
        for i in (keep.min(12) as usize)..12 {
            if inode.block[i] != 0 {
                self.free_block(inode.block[i])?;
                inode.block[i] = 0;
                inode.blocks = inode.blocks.saturating_sub(sectors);
            }
        }
        let p = self.ptrs_per_block() as u64;
        let mut base = 12u64;
        for (slot, level) in [(12usize, 1u32), (13, 2), (14, 3)] {
            let span = p.pow(level);
            let t = inode.block[slot];
            if t != 0 {
                let from = (keep as u64).saturating_sub(base);
                if from < span && self.free_tree(t, level, from, inode)? {
                    self.free_block(t)?;
                    inode.blocks = inode.blocks.saturating_sub(sectors);
                    inode.block[slot] = 0;
                }
            }
            base += span;
        }
        Ok(())
    }

    // ---- file data ----

    pub fn read(&mut self, ino: u32, off: u64, buf: &mut [u8]) -> Result<usize> {
        let mut inode = self.read_inode(ino)?;
        let size = inode.size as u64;
        if off >= size {
            return Ok(0);
        }
        let len = (buf.len() as u64).min(size - off) as usize;
        let bs = self.block_size as u64;
        let mut done = 0;
        let mut blockbuf = vec![0u8; bs as usize];
        while done < len {
            let pos = off + done as u64;
            let lb = (pos / bs) as u32;
            let bo = (pos % bs) as usize;
            let n = (bs as usize - bo).min(len - done);
            match self.bmap(ino, &mut inode, lb, false)? {
                Some(pb) => {
                    if bo == 0 && n == bs as usize {
                        self.read_block(pb, &mut buf[done..done + n])?;
                    } else {
                        self.read_block(pb, &mut blockbuf)?;
                        buf[done..done + n].copy_from_slice(&blockbuf[bo..bo + n]);
                    }
                }
                None => buf[done..done + n].fill(0), // hole
            }
            done += n;
        }
        Ok(len)
    }

    pub fn write(&mut self, ino: u32, off: u64, data: &[u8]) -> Result<usize> {
        let mut inode = self.read_inode(ino)?;
        let end = off + data.len() as u64;
        if end > u32::MAX as u64 {
            return Err(Error::TooBig);
        }
        let bs = self.block_size as u64;
        let mut done = 0;
        let mut blockbuf = vec![0u8; bs as usize];
        let mut result = Ok(());
        while done < data.len() {
            let pos = off + done as u64;
            let lb = (pos / bs) as u32;
            let bo = (pos % bs) as usize;
            let n = (bs as usize - bo).min(data.len() - done);
            let pb = match self.bmap(ino, &mut inode, lb, true) {
                Ok(Some(b)) => b,
                Ok(None) => unreachable!(),
                Err(e) => {
                    result = Err(e);
                    break;
                }
            };
            if bo == 0 && n == bs as usize {
                self.write_block(pb, &data[done..done + n])?;
            } else {
                self.read_block(pb, &mut blockbuf)?;
                blockbuf[bo..bo + n].copy_from_slice(&data[done..done + n]);
                self.write_block(pb, &blockbuf)?;
            }
            done += n;
        }
        let new_end = off + done as u64;
        if new_end > inode.size as u64 {
            inode.size = new_end as u32;
        }
        inode.mtime = self.now;
        inode.ctime = self.now;
        self.write_inode(ino, &inode)?;
        if done == 0 {
            result?;
        }
        Ok(done)
    }

    pub fn truncate(&mut self, ino: u32, len: u64) -> Result<()> {
        let mut inode = self.read_inode(ino)?;
        if inode.is_dir() {
            return Err(Error::IsDir);
        }
        if len > u32::MAX as u64 {
            return Err(Error::TooBig);
        }
        let bs = self.block_size as u64;
        if len < inode.size as u64 {
            let keep = len.div_ceil(bs) as u32;
            self.free_blocks_from(&mut inode, keep)?;
            // Zero the tail of the last kept block.
            if !len.is_multiple_of(bs) {
                if let Some(pb) = self.bmap(ino, &mut inode, (len / bs) as u32, false)? {
                    let mut b = vec![0u8; bs as usize];
                    self.read_block(pb, &mut b)?;
                    b[(len % bs) as usize..].fill(0);
                    self.write_block(pb, &b)?;
                }
            }
        }
        inode.size = len as u32;
        inode.mtime = self.now;
        inode.ctime = self.now;
        self.write_inode(ino, &inode)
    }

    // ---- directories ----

    fn dir_block_count(&self, inode: &Inode) -> u32 {
        inode.size / self.block_size
    }

    /// Calls `f(block_index, block_bytes)` for each directory block; `f`
    /// returns `Some(r)` to stop early.
    fn scan_dir<R>(
        &mut self,
        ino: u32,
        mut f: impl FnMut(&mut Self, u32, u32, &mut Vec<u8>) -> Result<Option<R>>,
    ) -> Result<Option<R>> {
        let mut inode = self.read_inode(ino)?;
        if !inode.is_dir() {
            return Err(Error::NotDir);
        }
        let mut buf = vec![0u8; self.block_size as usize];
        for lb in 0..self.dir_block_count(&inode) {
            let Some(pb) = self.bmap(ino, &mut inode, lb, false)? else {
                continue;
            };
            self.read_block(pb, &mut buf)?;
            if let Some(r) = f(self, lb, pb, &mut buf)? {
                return Ok(Some(r));
            }
        }
        Ok(None)
    }

    /// Iterates entries within one block: (offset, ino, rec_len, name, type).
    fn entries(buf: &[u8]) -> Vec<(usize, u32, usize, &[u8], u8)> {
        let mut out = Vec::new();
        let mut o = 0;
        while o + 8 <= buf.len() {
            let ino = rd32(buf, o);
            let rec = rd16(buf, o + 4) as usize;
            let nlen = buf[o + 6] as usize;
            let ty = buf[o + 7];
            if rec < 8 || o + rec > buf.len() || 8 + nlen > rec {
                break;
            }
            out.push((o, ino, rec, &buf[o + 8..o + 8 + nlen], ty));
            o += rec;
        }
        out
    }

    pub fn lookup(&mut self, dir: u32, name: &str) -> Result<u32> {
        let r = self.scan_dir(dir, |_, _, _, buf| {
            Ok(Self::entries(buf)
                .into_iter()
                .find(|e| e.1 != 0 && e.3 == name.as_bytes())
                .map(|e| e.1))
        })?;
        r.ok_or(Error::NotFound)
    }

    /// All entries except `.` and `..`.
    pub fn readdir(&mut self, dir: u32) -> Result<Vec<DirEntry>> {
        let mut out = Vec::new();
        let filetype = self.filetype;
        self.scan_dir::<()>(dir, |fs, _, _, buf| {
            for (_, ino, _, name, ty) in Self::entries(buf) {
                if ino == 0 || name == b"." || name == b".." {
                    continue;
                }
                let kind = if filetype {
                    ty
                } else {
                    ftype_of_mode(fs.read_inode(ino)?.mode)
                };
                out.push(DirEntry {
                    name: String::from_utf8_lossy(name).into_owned(),
                    ino,
                    kind,
                });
            }
            Ok(None)
        })?;
        Ok(out)
    }

    fn add_entry(&mut self, dir: u32, name: &str, ino: u32, kind: u8) -> Result<()> {
        if name.len() > 255 {
            return Err(Error::NameTooLong);
        }
        if name.is_empty() || name.contains('/') {
            return Err(Error::Invalid);
        }
        let need = (8 + name.len()).next_multiple_of(4);
        let ty = if self.filetype { kind } else { 0 };
        let write_entry = |buf: &mut [u8], o: usize, rec: usize| {
            wr32(buf, o, ino);
            wr16(buf, o + 4, rec as u16);
            buf[o + 6] = name.len() as u8;
            buf[o + 7] = ty;
            buf[o + 8..o + 8 + name.len()].copy_from_slice(name.as_bytes());
        };
        let done = self.scan_dir(dir, |fs, _, pb, buf| {
            for (o, eino, rec, ename, _) in Self::entries(buf) {
                let used = if eino == 0 {
                    0
                } else {
                    (8 + ename.len()).next_multiple_of(4)
                };
                if rec - used >= need {
                    if eino == 0 {
                        write_entry(buf, o, rec);
                    } else {
                        wr16(buf, o + 4, used as u16);
                        write_entry(buf, o + used, rec - used);
                    }
                    fs.write_block(pb, buf)?;
                    return Ok(Some(()));
                }
            }
            Ok(None)
        })?;
        if done.is_some() {
            return Ok(());
        }
        // Append a new block.
        let mut inode = self.read_inode(dir)?;
        let lb = self.dir_block_count(&inode);
        let pb = self.bmap(dir, &mut inode, lb, true)?.unwrap();
        let mut buf = vec![0u8; self.block_size as usize];
        write_entry(&mut buf, 0, self.block_size as usize);
        self.write_block(pb, &buf)?;
        inode.size += self.block_size;
        inode.mtime = self.now;
        self.write_inode(dir, &inode)
    }

    fn remove_entry(&mut self, dir: u32, name: &str) -> Result<u32> {
        let r = self.scan_dir(dir, |fs, _, pb, buf| {
            let ents = Self::entries(buf);
            for (k, &(o, ino, rec, ename, _)) in ents.iter().enumerate() {
                if ino != 0 && ename == name.as_bytes() {
                    if k > 0 {
                        let (po, _, prec, _, _) = ents[k - 1];
                        wr16(buf, po + 4, (prec + rec) as u16);
                    } else {
                        wr32(buf, o, 0);
                    }
                    fs.write_block(pb, buf)?;
                    return Ok(Some(ino));
                }
            }
            Ok(None)
        })?;
        r.ok_or(Error::NotFound)
    }

    /// Changes the inode an existing entry points to (used by rename).
    fn set_entry(&mut self, dir: u32, name: &str, new_ino: u32, kind: u8) -> Result<()> {
        let filetype = self.filetype;
        let r = self.scan_dir(dir, |fs, _, pb, buf| {
            for (o, ino, _, ename, _) in Self::entries(buf) {
                if ino != 0 && ename == name.as_bytes() {
                    wr32(buf, o, new_ino);
                    if filetype {
                        buf[o + 7] = kind;
                    }
                    fs.write_block(pb, buf)?;
                    return Ok(Some(()));
                }
            }
            Ok(None)
        })?;
        r.ok_or(Error::NotFound)
    }

    fn dir_is_empty(&mut self, dir: u32) -> Result<bool> {
        Ok(self.readdir(dir)?.is_empty())
    }

    // ---- namespace operations ----

    /// Creates a file, directory, device node or FIFO.
    pub fn create(
        &mut self,
        dir: u32,
        name: &str,
        mode: u16,
        uid: u16,
        gid: u16,
        rdev: u32,
    ) -> Result<u32> {
        if self.lookup(dir, name).is_ok() {
            return Err(Error::Exists);
        }
        let is_dir = mode & S_IFMT == S_IFDIR;
        let ino = self.alloc_inode(is_dir, self.group_of(dir))?;
        let mut inode = Inode::empty(mode, uid, gid, self.now);
        inode.links = 1;
        if matches!(mode & S_IFMT, S_IFCHR | S_IFBLK) {
            inode.block[0] = rdev;
        }
        self.write_inode(ino, &inode)?;
        if is_dir {
            inode.links = 2;
            let pb = self.bmap(ino, &mut inode, 0, true)?.unwrap();
            let mut buf = vec![0u8; self.block_size as usize];
            let ty = if self.filetype { 2 } else { 0 };
            wr32(&mut buf, 0, ino);
            wr16(&mut buf, 4, 12);
            buf[6] = 1;
            buf[7] = ty;
            buf[8] = b'.';
            wr32(&mut buf, 12, dir);
            wr16(&mut buf, 16, (self.block_size - 12) as u16);
            buf[18] = 2;
            buf[19] = ty;
            buf[20] = b'.';
            buf[21] = b'.';
            self.write_block(pb, &buf)?;
            inode.size = self.block_size;
            self.write_inode(ino, &inode)?;
            let mut parent = self.read_inode(dir)?;
            parent.links += 1;
            self.write_inode(dir, &parent)?;
        }
        if let Err(e) = self.add_entry(dir, name, ino, ftype_of_mode(mode)) {
            let mut i = self.read_inode(ino)?;
            self.free_blocks_from(&mut i, 0)?;
            self.free_inode(ino, is_dir)?;
            return Err(e);
        }
        Ok(ino)
    }

    pub fn symlink(
        &mut self,
        dir: u32,
        name: &str,
        target: &str,
        uid: u16,
        gid: u16,
    ) -> Result<u32> {
        if self.lookup(dir, name).is_ok() {
            return Err(Error::Exists);
        }
        if target.len() >= self.block_size as usize {
            return Err(Error::NameTooLong);
        }
        let ino = self.alloc_inode(false, self.group_of(dir))?;
        let mut inode = Inode::empty(S_IFLNK | 0o777, uid, gid, self.now);
        inode.links = 1;
        inode.size = target.len() as u32;
        if target.len() < 60 {
            // Fast symlink: stored in the block pointers.
            let mut raw = [0u8; 60];
            raw[..target.len()].copy_from_slice(target.as_bytes());
            for i in 0..15 {
                inode.block[i] = rd32(&raw, i * 4);
            }
            self.write_inode(ino, &inode)?;
        } else {
            self.write_inode(ino, &inode)?;
            self.write(ino, 0, target.as_bytes())?;
        }
        self.add_entry(dir, name, ino, 7)?;
        Ok(ino)
    }

    pub fn readlink(&mut self, ino: u32) -> Result<String> {
        let inode = self.read_inode(ino)?;
        if inode.kind() != S_IFLNK {
            return Err(Error::Invalid);
        }
        let len = inode.size as usize;
        if len < 60 && inode.blocks == 0 {
            let mut raw = [0u8; 60];
            for i in 0..15 {
                wr32(&mut raw, i * 4, inode.block[i]);
            }
            return Ok(String::from_utf8_lossy(&raw[..len]).into_owned());
        }
        let mut buf = vec![0u8; len];
        self.read(ino, 0, &mut buf)?;
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    pub fn link(&mut self, dir: u32, name: &str, ino: u32) -> Result<()> {
        let mut inode = self.read_inode(ino)?;
        if inode.is_dir() {
            return Err(Error::IsDir);
        }
        if self.lookup(dir, name).is_ok() {
            return Err(Error::Exists);
        }
        self.add_entry(dir, name, ino, ftype_of_mode(inode.mode))?;
        inode.links += 1;
        inode.ctime = self.now;
        self.write_inode(ino, &inode)
    }

    /// Drops one link; frees the inode when none remain.
    fn drop_link(&mut self, ino: u32) -> Result<()> {
        let mut inode = self.read_inode(ino)?;
        let dir = inode.is_dir();
        inode.links = inode.links.saturating_sub(if dir { 2 } else { 1 });
        if inode.links == 0 {
            if inode.kind() != S_IFLNK || inode.blocks != 0 {
                self.free_blocks_from(&mut inode, 0)?;
            }
            inode.dtime = self.now;
            inode.size = 0;
            inode.block = [0; 15];
            self.write_inode(ino, &inode)?;
            self.free_inode(ino, dir)?;
        } else {
            inode.ctime = self.now;
            self.write_inode(ino, &inode)?;
        }
        Ok(())
    }

    pub fn unlink(&mut self, dir: u32, name: &str) -> Result<()> {
        let ino = self.lookup(dir, name)?;
        if self.read_inode(ino)?.is_dir() {
            return Err(Error::IsDir);
        }
        self.remove_entry(dir, name)?;
        self.drop_link(ino)
    }

    pub fn rmdir(&mut self, dir: u32, name: &str) -> Result<()> {
        if name == "." || name == ".." {
            return Err(Error::Invalid);
        }
        let ino = self.lookup(dir, name)?;
        if !self.read_inode(ino)?.is_dir() {
            return Err(Error::NotDir);
        }
        if !self.dir_is_empty(ino)? {
            return Err(Error::NotEmpty);
        }
        self.remove_entry(dir, name)?;
        self.drop_link(ino)?;
        let mut parent = self.read_inode(dir)?;
        parent.links = parent.links.saturating_sub(1);
        parent.mtime = self.now;
        self.write_inode(dir, &parent)
    }

    /// Moves `odir/oname` to `ndir/nname`, replacing a compatible target.
    pub fn rename(&mut self, odir: u32, oname: &str, ndir: u32, nname: &str) -> Result<()> {
        let ino = self.lookup(odir, oname)?;
        let inode = self.read_inode(ino)?;
        let is_dir = inode.is_dir();
        let kind = ftype_of_mode(inode.mode);
        match self.lookup(ndir, nname) {
            Ok(existing) if existing == ino => return Ok(()),
            Ok(existing) => {
                let e = self.read_inode(existing)?;
                match (is_dir, e.is_dir()) {
                    (true, false) => return Err(Error::NotDir),
                    (false, true) => return Err(Error::IsDir),
                    (true, true) if !self.dir_is_empty(existing)? => return Err(Error::NotEmpty),
                    _ => {}
                }
                self.set_entry(ndir, nname, ino, kind)?;
                self.drop_link(existing)?;
                if e.is_dir() {
                    let mut p = self.read_inode(ndir)?;
                    p.links = p.links.saturating_sub(1);
                    self.write_inode(ndir, &p)?;
                }
            }
            Err(Error::NotFound) => self.add_entry(ndir, nname, ino, kind)?,
            Err(e) => return Err(e),
        }
        self.remove_entry(odir, oname)?;
        if is_dir && odir != ndir {
            // Fix "..", and the parents' link counts.
            self.set_entry(ino, "..", ndir, 2)?;
            let mut op = self.read_inode(odir)?;
            op.links = op.links.saturating_sub(1);
            self.write_inode(odir, &op)?;
            let mut np = self.read_inode(ndir)?;
            np.links += 1;
            self.write_inode(ndir, &np)?;
        }
        Ok(())
    }

    pub fn set_attr(
        &mut self,
        ino: u32,
        mode: Option<u16>,
        uid: Option<u16>,
        gid: Option<u16>,
        mtime: Option<u32>,
    ) -> Result<()> {
        let mut i = self.read_inode(ino)?;
        if let Some(m) = mode {
            i.mode = (i.mode & S_IFMT) | (m & 0o7777);
        }
        if let Some(u) = uid {
            i.uid = u;
        }
        if let Some(g) = gid {
            i.gid = g;
        }
        if let Some(t) = mtime {
            i.mtime = t;
        }
        i.ctime = self.now;
        self.write_inode(ino, &i)
    }

    /// Resolves an absolute path (no symlink following); for tools/tests.
    pub fn resolve(&mut self, path: &str) -> Result<u32> {
        let mut ino = ROOT_INO;
        for c in path.split('/').filter(|c| !c.is_empty()) {
            ino = self.lookup(ino, c)?;
        }
        Ok(ino)
    }

    /// Creates every directory along `path` (absolute); returns the last.
    pub fn mkdir_p(&mut self, path: &str, mode: u16) -> Result<u32> {
        let mut ino = ROOT_INO;
        for c in path.split('/').filter(|c| !c.is_empty()) {
            ino = match self.lookup(ino, c) {
                Ok(i) => i,
                Err(Error::NotFound) => self.create(ino, c, S_IFDIR | mode, 0, 0, 0)?,
                Err(e) => return Err(e),
            };
        }
        Ok(ino)
    }
}

#[cfg(test)]
mod tests;
