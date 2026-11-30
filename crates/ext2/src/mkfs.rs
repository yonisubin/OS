//! Creating new ext2 file systems.

use crate::*;

pub struct MkfsOptions<'a> {
    pub size_bytes: u64,
    /// 1024, 2048 or 4096.
    pub block_size: u32,
    /// Bytes of disk per inode.
    pub inode_ratio: u32,
    pub volume_name: &'a str,
    /// Creation time (seconds since the epoch).
    pub now: u32,
}

impl Default for MkfsOptions<'_> {
    fn default() -> Self {
        MkfsOptions {
            size_bytes: 32 << 20,
            block_size: 1024,
            inode_ratio: 4096,
            volume_name: "rux32",
            now: 0,
        }
    }
}

const INODE_SIZE: u32 = 128;
const FIRST_INO: u32 = 11;

/// Formats `dev` and returns the mounted, empty file system (with `/` and
/// `/lost+found`).
pub fn mkfs<D: BlockDevice>(mut dev: D, o: &MkfsOptions) -> Result<Ext2<D>> {
    let bs = o.block_size;
    if !matches!(bs, 1024 | 2048 | 4096) {
        return Err(Error::Invalid);
    }
    let log = match bs {
        1024 => 0,
        2048 => 1,
        _ => 2,
    };
    let first_data_block = if bs == 1024 { 1 } else { 0 };
    let bpg = bs * 8;
    let mut blocks_count = (o.size_bytes / bs as u64).min(u32::MAX as u64) as u32;
    let total_inodes_target = (o.size_bytes / o.inode_ratio as u64).max(64) as u32;

    let (ngroups, ipg, itb, gdt_blocks) = loop {
        let ngroups = (blocks_count - first_data_block).div_ceil(bpg);
        let per_table_block = bs / INODE_SIZE;
        let ipg = total_inodes_target
            .div_ceil(ngroups)
            .next_multiple_of(per_table_block)
            .clamp(per_table_block * 2, bs * 8);
        let itb = ipg * INODE_SIZE / bs;
        let gdt_blocks = (ngroups * 32).div_ceil(bs);
        let overhead = 1 + gdt_blocks + 2 + itb;
        let last_start = first_data_block + (ngroups - 1) * bpg;
        let last_size = blocks_count - last_start;
        if last_size < overhead + 16 {
            if ngroups == 1 {
                return Err(Error::NoSpace);
            }
            blocks_count = last_start;
            continue;
        }
        break (ngroups, ipg, itb, gdt_blocks);
    };
    let inodes_count = ipg * ngroups;
    let overhead = 1 + gdt_blocks + 2 + itb;

    // Group descriptors and bitmaps.
    let mut gdt = vec![0u8; (gdt_blocks * bs) as usize];
    let mut free_blocks_total = 0u32;
    let zero = vec![0u8; bs as usize];
    for g in 0..ngroups {
        let start = first_data_block + g * bpg;
        let gblocks = (blocks_count - start).min(bpg);
        let block_bitmap = start + 1 + gdt_blocks;
        let inode_bitmap = block_bitmap + 1;
        let inode_table = inode_bitmap + 1;
        let free = gblocks - overhead;
        free_blocks_total += free;
        let free_inodes = if g == 0 { ipg - (FIRST_INO - 1) } else { ipg };
        let d = &mut gdt[(g * 32) as usize..];
        wr32(d, 0, block_bitmap);
        wr32(d, 4, inode_bitmap);
        wr32(d, 8, inode_table);
        wr16(d, 12, free as u16);
        wr16(d, 14, free_inodes as u16);
        wr16(d, 16, 0);

        let mut bb = vec![0u8; bs as usize];
        for i in 0..bpg {
            if i < overhead || i >= gblocks {
                bb[(i / 8) as usize] |= 1 << (i % 8);
            }
        }
        dev.write_at(block_bitmap as u64 * bs as u64, &bb)?;
        let mut ib = vec![0u8; bs as usize];
        for i in 0..bs * 8 {
            let reserved = g == 0 && i < FIRST_INO - 1;
            if reserved || i >= ipg {
                ib[(i / 8) as usize] |= 1 << (i % 8);
            }
        }
        dev.write_at(inode_bitmap as u64 * bs as u64, &ib)?;
        for t in 0..itb {
            dev.write_at((inode_table + t) as u64 * bs as u64, &zero)?;
        }
    }

    // Superblock (primary and one backup per group).
    let mut sb = [0u8; 1024];
    wr32(&mut sb, 0, inodes_count);
    wr32(&mut sb, 4, blocks_count);
    wr32(&mut sb, 8, 0);
    wr32(&mut sb, 12, free_blocks_total);
    wr32(&mut sb, 16, inodes_count - (FIRST_INO - 1));
    wr32(&mut sb, 20, first_data_block);
    wr32(&mut sb, 24, log);
    wr32(&mut sb, 28, log);
    wr32(&mut sb, 32, bpg);
    wr32(&mut sb, 36, bpg);
    wr32(&mut sb, 40, ipg);
    wr32(&mut sb, 44, 0);
    wr32(&mut sb, 48, o.now);
    wr16(&mut sb, 52, 0);
    wr16(&mut sb, 54, 0xffff);
    wr16(&mut sb, 56, MAGIC);
    wr16(&mut sb, 58, 1); // clean
    wr16(&mut sb, 60, 1); // continue on errors
    wr32(&mut sb, 64, o.now);
    wr32(&mut sb, 76, 1); // dynamic revision
    wr32(&mut sb, 84, FIRST_INO);
    wr16(&mut sb, 88, INODE_SIZE as u16);
    wr32(&mut sb, 96, 0x2); // filetype
    let mut seed = o.now as u64 ^ 0x5275_7833_3200_0000;
    for i in 0..16 {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        sb[104 + i] = (seed >> 56) as u8;
    }
    let name = o.volume_name.as_bytes();
    let n = name.len().min(16);
    sb[120..120 + n].copy_from_slice(&name[..n]);

    for g in 0..ngroups {
        let start = first_data_block + g * bpg;
        let mut copy = sb;
        wr16(&mut copy, 90, g as u16);
        // The primary superblock is always at byte 1024; backups start
        // their group.
        let sb_off = if g == 0 {
            1024
        } else {
            start as u64 * bs as u64
        };
        dev.write_at(sb_off, &copy)?;
        dev.write_at((start + 1) as u64 * bs as u64, &gdt)?;
    }

    // Root directory and lost+found.
    let mut fs = Ext2::mount(dev)?;
    fs.now = o.now;
    let root_block = fs.alloc_block(0)?;
    let mut root = Inode::empty(S_IFDIR | 0o755, 0, 0, o.now);
    root.links = 2;
    root.size = bs;
    root.blocks = bs / 512;
    root.block[0] = root_block;
    let mut buf = vec![0u8; bs as usize];
    wr32(&mut buf, 0, ROOT_INO);
    wr16(&mut buf, 4, 12);
    buf[6] = 1;
    buf[7] = 2;
    buf[8] = b'.';
    wr32(&mut buf, 12, ROOT_INO);
    wr16(&mut buf, 16, (bs - 12) as u16);
    buf[18] = 2;
    buf[19] = 2;
    buf[20] = b'.';
    buf[21] = b'.';
    fs.write_block(root_block, &buf)?;
    fs.write_inode(ROOT_INO, &root)?;
    fs.groups[0].used_dirs += 1;
    fs.write_group(0)?;
    fs.create(ROOT_INO, "lost+found", S_IFDIR | 0o700, 0, 0, 0)?;
    Ok(fs)
}
