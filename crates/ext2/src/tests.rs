extern crate std;

use super::*;
use std::process::Command;

fn fresh(size_mb: u64) -> Ext2<Vec<u8>> {
    let dev = vec![0u8; (size_mb << 20) as usize];
    mkfs(
        dev,
        &MkfsOptions {
            size_bytes: size_mb << 20,
            now: 1_700_000_000,
            ..Default::default()
        },
    )
    .unwrap()
}

/// Runs `e2fsck -fn` on the image if e2fsprogs is installed.
fn fsck(fs: Ext2<Vec<u8>>) -> Ext2<Vec<u8>> {
    let img = fs.into_device();
    static N: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(std::format!("rux32-ext2-{}-{n}.img", std::process::id()));
    std::fs::write(&path, &img).unwrap();
    for bin in ["/sbin/e2fsck", "/usr/sbin/e2fsck"] {
        if std::path::Path::new(bin).exists() {
            let out = Command::new(bin).arg("-fn").arg(&path).output().unwrap();
            assert!(
                out.status.success(),
                "e2fsck failed:\n{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            break;
        }
    }
    let _ = std::fs::remove_file(&path);
    Ext2::mount(img).unwrap()
}

#[test]
fn mkfs_produces_valid_filesystem() {
    let mut fs = fresh(16);
    let names: Vec<String> = fs
        .readdir(ROOT_INO)
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(names, ["lost+found"]);
    fsck(fs);
}

#[test]
fn files_roundtrip_through_indirect_blocks() {
    let mut fs = fresh(16);
    let before = fs.statfs();
    let ino = fs
        .create(ROOT_INO, "big", S_IFREG | 0o644, 0, 0, 0)
        .unwrap();
    // 1 KiB blocks: 12 direct + 256 indirect = 268 KiB; 600 KiB needs the
    // double-indirect level too.
    let data: Vec<u8> = (0..600 * 1024u32).map(|i| (i * 7 % 251) as u8).collect();
    assert_eq!(fs.write(ino, 0, &data).unwrap(), data.len());
    let mut back = vec![0u8; data.len()];
    assert_eq!(fs.read(ino, 0, &mut back).unwrap(), data.len());
    assert_eq!(back, data);
    // Partial overwrite in the middle.
    fs.write(ino, 300_000, b"hello").unwrap();
    let mut five = [0u8; 5];
    fs.read(ino, 300_000, &mut five).unwrap();
    assert_eq!(&five, b"hello");
    // Survives a remount.
    let mut fs = fsck(fs);
    let ino = fs.lookup(ROOT_INO, "big").unwrap();
    assert_eq!(fs.read_inode(ino).unwrap().size as usize, data.len());
    // Truncate frees blocks, unlink frees everything.
    fs.truncate(ino, 1000).unwrap();
    let mut fs = fsck(fs);
    fs.unlink(ROOT_INO, "big").unwrap();
    let after = fs.statfs();
    assert_eq!(after.free_blocks, before.free_blocks);
    assert_eq!(after.free_inodes, before.free_inodes);
    fsck(fs);
}

#[test]
fn directories_links_symlinks_rename() {
    let mut fs = fresh(8);
    let d = fs.mkdir_p("/a/b/c", 0o755).unwrap();
    let f = fs.create(d, "f", S_IFREG | 0o600, 1000, 1000, 0).unwrap();
    fs.write(f, 0, b"content").unwrap();
    let b = fs.resolve("/a/b").unwrap();
    fs.link(b, "hard", f).unwrap();
    assert_eq!(fs.read_inode(f).unwrap().links, 2);
    fs.symlink(ROOT_INO, "short", "/a/b/c/f", 0, 0).unwrap();
    let long_target: String = core::iter::repeat_n('x', 100).collect();
    fs.symlink(ROOT_INO, "long", &long_target, 0, 0).unwrap();
    let s = fs.lookup(ROOT_INO, "short").unwrap();
    assert_eq!(fs.readlink(s).unwrap(), "/a/b/c/f");
    let l = fs.lookup(ROOT_INO, "long").unwrap();
    assert_eq!(fs.readlink(l).unwrap(), long_target);
    // Many entries force extra directory blocks.
    for i in 0..200 {
        fs.create(d, &std::format!("file-{i:03}"), S_IFREG | 0o644, 0, 0, 0)
            .unwrap();
    }
    assert_eq!(fs.readdir(d).unwrap().len(), 201);
    for i in (0..200).step_by(2) {
        fs.unlink(d, &std::format!("file-{i:03}")).unwrap();
    }
    assert_eq!(fs.readdir(d).unwrap().len(), 101);
    // Move a directory to another parent.
    let a = fs.resolve("/a").unwrap();
    fs.rename(b, "c", ROOT_INO, "moved").unwrap();
    assert!(fs.resolve("/a/b/c").is_err());
    let m = fs.resolve("/moved").unwrap();
    assert_eq!(fs.lookup(m, "..").unwrap(), ROOT_INO);
    assert_eq!(fs.rmdir(ROOT_INO, "moved"), Err(Error::NotEmpty));
    assert_eq!(fs.rmdir(b, "nonexistent"), Err(Error::NotFound));
    // Replace a file by rename.
    fs.create(a, "x", S_IFREG | 0o644, 0, 0, 0).unwrap();
    fs.create(a, "y", S_IFREG | 0o644, 0, 0, 0).unwrap();
    fs.rename(a, "x", a, "y").unwrap();
    assert!(fs.lookup(a, "x").is_err());
    // Device node.
    let dev = fs
        .create(ROOT_INO, "null", S_IFCHR | 0o666, 0, 0, (1 << 8) | 3)
        .unwrap();
    assert_eq!(fs.read_inode(dev).unwrap().rdev(), (1 << 8) | 3);
    fsck(fs);
}

#[test]
fn fills_up_and_reports_no_space() {
    let mut fs = fresh(2);
    let ino = fs
        .create(ROOT_INO, "fill", S_IFREG | 0o644, 0, 0, 0)
        .unwrap();
    let chunk = vec![0xabu8; 64 * 1024];
    let mut off = 0u64;
    loop {
        match fs.write(ino, off, &chunk) {
            Ok(n) if n == chunk.len() => off += n as u64,
            Ok(n) => {
                off += n as u64;
                break;
            }
            Err(Error::NoSpace) => break,
            Err(e) => panic!("{e:?}"),
        }
    }
    assert!(off > 1 << 20);
    assert_eq!(fs.statfs().free_blocks, 0);
    fs.unlink(ROOT_INO, "fill").unwrap();
    fsck(fs);
}

#[test]
fn larger_block_sizes() {
    for bs in [2048u32, 4096] {
        let size = 24u64 << 20;
        let mut fs = mkfs(
            vec![0u8; size as usize],
            &MkfsOptions {
                size_bytes: size,
                block_size: bs,
                now: 1_700_000_000,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(fs.block_size, bs);
        let ino = fs.create(ROOT_INO, "f", S_IFREG | 0o644, 0, 0, 0).unwrap();
        let data = vec![0x5au8; 3 << 20];
        fs.write(ino, 0, &data).unwrap();
        let mut fs = fsck(fs);
        let mut back = vec![0u8; data.len()];
        fs.read(ino, 0, &mut back).unwrap();
        assert_eq!(back, data);
    }
}
