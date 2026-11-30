//! Building ext2 disk images from a list of files (used by `cargo xtask`).

use ext2::{Ext2, MkfsOptions, S_IFDIR, S_IFMT, S_IFREG};

/// A file to place in the image: (path, mode including type, contents).
pub type FileSpec = (String, u16, Vec<u8>);

/// Creates an ext2 image of `size_mb` MiB containing `files`.
pub fn build_image(size_mb: u64, files: &[FileSpec], now: u32) -> Result<Vec<u8>, String> {
    let size = size_mb << 20;
    let mut fs = ext2::mkfs(
        vec![0u8; size as usize],
        &MkfsOptions {
            size_bytes: size,
            now,
            ..Default::default()
        },
    )
    .map_err(|e| format!("mkfs: {e:?}"))?;
    for (path, mode, data) in files {
        add(&mut fs, path, *mode, data).map_err(|e| format!("{path}: {e:?}"))?;
    }
    // Standard directories.
    for d in [
        "/dev", "/proc", "/tmp", "/mnt", "/home", "/root", "/etc", "/bin",
    ] {
        fs.mkdir_p(d, 0o755).map_err(|e| format!("{d}: {e:?}"))?;
    }
    let tmp = fs.resolve("/tmp").unwrap();
    fs.set_attr(tmp, Some(0o1777), None, None, None).unwrap();
    let home = fs.resolve("/home").unwrap();
    if fs.lookup(home, "user").is_err() {
        fs.create(home, "user", S_IFDIR | 0o755, 1000, 1000, 0)
            .unwrap();
    }
    Ok(fs.into_device())
}

fn add(fs: &mut Ext2<Vec<u8>>, path: &str, mode: u16, data: &[u8]) -> ext2::Result<()> {
    let path = path.trim_start_matches('/');
    let (dir, name) = match path.rfind('/') {
        Some(i) => (&path[..i], &path[i + 1..]),
        None => ("", path),
    };
    let parent = fs.mkdir_p(dir, 0o755)?;
    if mode & S_IFMT == S_IFDIR {
        if fs.lookup(parent, name).is_err() {
            fs.create(parent, name, mode, 0, 0, 0)?;
        }
        return Ok(());
    }
    if mode & S_IFMT == ext2::S_IFLNK {
        if fs.lookup(parent, name).is_err() {
            let target = core::str::from_utf8(data).unwrap_or("");
            fs.symlink(parent, name, target, 0, 0)?;
        }
        return Ok(());
    }
    if let Ok(existing) = fs.lookup(parent, name) {
        fs.truncate(existing, 0)?;
        fs.write(existing, 0, data)?;
        return Ok(());
    }
    let ino = fs.create(parent, name, S_IFREG | (mode & 0o7777), 0, 0, 0)?;
    fs.write(ino, 0, data)?;
    Ok(())
}

/// Lists a directory in an image.
pub fn list(image: Vec<u8>, path: &str) -> Result<Vec<(String, u32)>, String> {
    let mut fs = Ext2::mount(image).map_err(|e| format!("{e:?}"))?;
    let ino = fs.resolve(path).map_err(|e| format!("{path}: {e:?}"))?;
    let mut out: Vec<(String, u32)> = fs
        .readdir(ino)
        .map_err(|e| format!("{e:?}"))?
        .into_iter()
        .map(|e| {
            let size = fs.read_inode(e.ino).map(|i| i.size).unwrap_or(0);
            (e.name, size)
        })
        .collect();
    out.sort();
    Ok(out)
}

/// Reads a file from an image.
pub fn cat(image: Vec<u8>, path: &str) -> Result<Vec<u8>, String> {
    let mut fs = Ext2::mount(image).map_err(|e| format!("{e:?}"))?;
    let ino = fs.resolve(path).map_err(|e| format!("{path}: {e:?}"))?;
    let size = fs.read_inode(ino).map_err(|e| format!("{e:?}"))?.size as usize;
    let mut buf = vec![0u8; size];
    fs.read(ino, 0, &mut buf).map_err(|e| format!("{e:?}"))?;
    Ok(buf)
}
