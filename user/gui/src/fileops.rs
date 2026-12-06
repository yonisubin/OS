//! File operations for the file manager and the desktop: recursive copy
//! and move, delete, unique names, and the Trash (the freedesktop.org
//! layout: `~/.local/share/Trash/{files,info}`, with a `.trashinfo` file
//! giving each item's original path and deletion date).

use abi::mode::*;
use alloc::string::String;
use alloc::vec::Vec;
use ulib::prelude::*;

/// What to do when the destination exists.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Conflict {
    Replace,
    Skip,
    /// Copy under a new name ("name (2).txt").
    KeepBoth,
    Cancel,
}

fn err(path: &str, e: impl core::fmt::Display) -> String {
    format!("{}: {e}", fs::basename(path))
}

/// "name.txt" -> "name (2).txt", the first that does not exist.
pub fn unique_name(dir: &str, name: &str) -> String {
    for n in 2.. {
        let cand = ui::files::numbered_name(name, n);
        if !fs::exists(&fs::join(dir, &cand)) {
            return cand;
        }
    }
    String::from(name)
}

/// Whether `inner` is `outer` or inside it.
pub fn is_within(inner: &str, outer: &str) -> bool {
    inner == outer || inner.starts_with(&format!("{}/", outer.trim_end_matches('/')))
}

/// Copies a file, directory tree or symbolic link.
pub fn copy_tree(from: &str, to: &str) -> Result<u64, String> {
    let st = fs::lstat(from).map_err(|e| err(from, e))?;
    match st.mode & S_IFMT {
        S_IFDIR => {
            if is_within(to, from) {
                return Err(err(from, "cannot copy a folder into itself"));
            }
            fs::mkdir(to, st.mode & 0o7777).map_err(|e| err(to, e))?;
            let mut n = 0;
            for e in fs::read_dir(from).map_err(|e| err(from, e))? {
                if e.name == "." || e.name == ".." {
                    continue;
                }
                n += copy_tree(&fs::join(from, &e.name), &fs::join(to, &e.name))?;
            }
            Ok(n)
        }
        S_IFLNK => {
            let t = fs::read_link(from).map_err(|e| err(from, e))?;
            fs::symlink(&t, to).map_err(|e| err(to, e))?;
            Ok(0)
        }
        S_IFREG => {
            let data = fs::read(from).map_err(|e| err(from, e))?;
            fs::write(to, &data).map_err(|e| err(to, e))?;
            let _ = fs::chmod(to, st.mode & 0o7777);
            Ok(data.len() as u64)
        }
        _ => Err(err(from, "special files cannot be copied")),
    }
}

/// Deletes a file or a whole directory tree.
pub fn remove_tree(path: &str) -> Result<(), String> {
    let st = fs::lstat(path).map_err(|e| err(path, e))?;
    if st.mode & S_IFMT == S_IFDIR {
        for e in fs::read_dir(path).map_err(|e| err(path, e))? {
            if e.name != "." && e.name != ".." {
                remove_tree(&fs::join(path, &e.name))?;
            }
        }
        fs::remove_dir(path).map_err(|e| err(path, e))
    } else {
        fs::remove_file(path).map_err(|e| err(path, e))
    }
}

/// Moves by renaming, or by copying and deleting across file systems.
pub fn move_tree(from: &str, to: &str) -> Result<(), String> {
    if is_within(to, from) {
        return Err(err(from, "cannot move a folder into itself"));
    }
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) if e.0 == abi::errno::EXDEV => {
            copy_tree(from, to)?;
            remove_tree(from)
        }
        Err(e) => Err(err(from, e)),
    }
}

/// The total size and number of files under a path.
pub fn tree_size(path: &str) -> (u64, u64) {
    let Ok(st) = fs::lstat(path) else {
        return (0, 0);
    };
    if st.mode & S_IFMT != S_IFDIR {
        return (st.size, 1);
    }
    let mut acc = (0, 0);
    for e in fs::read_dir(path).unwrap_or_default() {
        if e.name != "." && e.name != ".." {
            let (s, n) = tree_size(&fs::join(path, &e.name));
            acc.0 += s;
            acc.1 += n;
        }
    }
    acc
}

// ---- Trash ----

pub fn trash_dir() -> String {
    let home = String::from(env::var("HOME").unwrap_or("/"));
    let mut p = home;
    for part in [".local", "share", "Trash"] {
        p = fs::join(&p, part);
        let _ = fs::mkdir(&p, 0o700);
    }
    let _ = fs::mkdir(&fs::join(&p, "files"), 0o700);
    let _ = fs::mkdir(&fs::join(&p, "info"), 0o700);
    p
}

pub fn trash_files() -> String {
    fs::join(&trash_dir(), "files")
}

fn iso_now() -> String {
    let (y, mo, d, h, mi, s, _) = ulib::time::civil(ulib::time::now());
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}")
}

/// Moves a file or folder to the Trash; returns its name there.
pub fn trash(path: &str) -> Result<String, String> {
    let dir = trash_dir();
    let files = fs::join(&dir, "files");
    let base = fs::basename(path);
    let name = if fs::exists(&fs::join(&files, base)) {
        unique_name(&files, base)
    } else {
        String::from(base)
    };
    let abs = if path.starts_with('/') {
        String::from(path)
    } else {
        fs::join(&fs::getcwd().unwrap_or_default(), path)
    };
    let info = format!("[Trash Info]\nPath={abs}\nDeletionDate={}\n", iso_now());
    let info_path = fs::join(&fs::join(&dir, "info"), &format!("{name}.trashinfo"));
    fs::write(&info_path, info.as_bytes()).map_err(|e| err(path, e))?;
    if let Err(e) = move_tree(path, &fs::join(&files, &name)) {
        let _ = fs::remove_file(&info_path);
        return Err(e);
    }
    Ok(name)
}

/// An item in the Trash.
pub struct Trashed {
    /// Name in `Trash/files`.
    pub name: String,
    /// Where it came from.
    pub original: String,
    pub deleted: String,
}

pub fn trash_list() -> Vec<Trashed> {
    let dir = trash_dir();
    let mut out: Vec<Trashed> = fs::read_dir(&fs::join(&dir, "files"))
        .unwrap_or_default()
        .into_iter()
        .filter(|e| e.name != "." && e.name != "..")
        .map(|e| {
            let info = fs::read(&fs::join(
                &fs::join(&dir, "info"),
                &format!("{}.trashinfo", e.name),
            ))
            .unwrap_or_default();
            let info = String::from_utf8_lossy(&info).into_owned();
            let field = |k: &str| String::from(ui::files::value(&info, k).unwrap_or(""));
            Trashed {
                original: field("Path"),
                deleted: field("DeletionDate"),
                name: e.name,
            }
        })
        .collect();
    out.sort_by(|a, b| b.deleted.cmp(&a.deleted));
    out
}

/// Puts a trashed item back where it was (under a new name if taken).
pub fn restore(name: &str) -> Result<String, String> {
    let dir = trash_dir();
    let item = trash_list()
        .into_iter()
        .find(|t| t.name == name)
        .ok_or_else(|| err(name, "not in the Trash"))?;
    if item.original.is_empty() {
        return Err(err(name, "original location unknown"));
    }
    let parent = fs::dirname(&item.original);
    let _ = mkdir_all(parent);
    let mut dest = item.original.clone();
    if fs::exists(&dest) {
        dest = fs::join(parent, &unique_name(parent, fs::basename(&dest)));
    }
    move_tree(&fs::join(&fs::join(&dir, "files"), name), &dest)?;
    let _ = fs::remove_file(&fs::join(
        &fs::join(&dir, "info"),
        &format!("{name}.trashinfo"),
    ));
    Ok(dest)
}

/// Deletes everything in the Trash.
pub fn empty_trash() -> Result<usize, String> {
    let dir = trash_dir();
    let list = trash_list();
    for t in &list {
        remove_tree(&fs::join(&fs::join(&dir, "files"), &t.name))?;
        let _ = fs::remove_file(&fs::join(
            &fs::join(&dir, "info"),
            &format!("{}.trashinfo", t.name),
        ));
    }
    Ok(list.len())
}

/// Creates a directory and its parents.
pub fn mkdir_all(path: &str) -> SysResult<()> {
    if path.is_empty() || fs::is_dir(path) {
        return Ok(());
    }
    mkdir_all(fs::dirname(path))?;
    match fs::mkdir(path, 0o755) {
        Err(e) if e.0 != abi::errno::EEXIST => Err(e),
        _ => Ok(()),
    }
}
