//! File associations: which application opens a file, default
//! applications, opening files, and the recent-files list.
//!
//! A file's *type* is its lower-case extension (".txt"), or a class:
//! `inode/directory`, `application/x-executable`, `text/plain` (other
//! files that look like text) or `application/octet-stream`. Applications
//! declare the types they open (`Types=` in their `.app` file); the user's
//! choices are in `~/.config/rux/defaults` as `type=app-id` lines.

use crate::apps::{self, App};
use abi::mode::*;
use alloc::string::String;
use alloc::vec::Vec;
use ulib::prelude::*;

pub const DIRECTORY: &str = "inode/directory";
pub const EXECUTABLE: &str = "application/x-executable";
pub const TEXT: &str = "text/plain";
pub const BINARY: &str = "application/octet-stream";

fn home() -> String {
    String::from(env::var("HOME").unwrap_or("/"))
}

/// `~/.config/rux/NAME`, creating the directories.
pub fn config_path(name: &str) -> String {
    let dir = fs::join(&home(), ".config/rux");
    let _ = fs::mkdir(&fs::join(&home(), ".config"), 0o755);
    let _ = fs::mkdir(&dir, 0o755);
    fs::join(&dir, name)
}

/// The extension of a file name, lower case with the dot ("" if none).
pub use ui::files::extension;

/// Whether the start of a file looks like text.
fn looks_like_text(path: &str) -> bool {
    let Ok(f) = ulib::fs::File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 512];
    let n = f.read(&mut buf).unwrap_or(0);
    ui::files::looks_like_text(&buf[..n])
}

/// The types of a file, most specific first: its extension, then its
/// class.
pub fn file_types(path: &str) -> Vec<String> {
    let st = fs::stat(path).ok();
    let mode = st.map_or(0, |s| s.mode);
    if mode & S_IFMT == S_IFDIR {
        return vec![String::from(DIRECTORY)];
    }
    let mut t = Vec::new();
    let ext = extension(path);
    if !ext.is_empty() {
        t.push(ext);
    }
    if mode & S_IFMT == S_IFREG && mode & 0o111 != 0 {
        t.push(String::from(EXECUTABLE));
    } else if looks_like_text(path) {
        t.push(String::from(TEXT));
    } else {
        t.push(String::from(BINARY));
    }
    t
}

/// The user's default applications: (type, app id).
pub fn defaults() -> Vec<(String, String)> {
    let text = fs::read(&config_path("defaults")).unwrap_or_default();
    String::from_utf8_lossy(&text)
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(t, a)| (String::from(t.trim()), String::from(a.trim())))
        .collect()
}

/// Makes `app_id` the default for `ty`.
pub fn set_default(ty: &str, app_id: &str) -> SysResult<()> {
    let mut d = defaults();
    d.retain(|(t, _)| t != ty);
    d.push((String::from(ty), String::from(app_id)));
    let mut out = String::new();
    for (t, a) in d {
        out.push_str(&format!("{t}={a}\n"));
    }
    fs::write(&config_path("defaults"), out.as_bytes())
}

/// Applications that open a file, the default first.
pub fn apps_for(path: &str) -> Vec<App> {
    let types = file_types(path);
    let all = apps::installed();
    let mut out: Vec<App> = Vec::new();
    // The user's choice for the most specific type that has one.
    let defs = defaults();
    for t in &types {
        if let Some((_, id)) = defs.iter().find(|(dt, _)| dt == t) {
            if let Some(a) = all.iter().find(|a| &a.id == id) {
                out.push(a.clone());
                break;
            }
        }
    }
    for t in &types {
        for a in &all {
            if a.types.iter().any(|x| x == t) && !out.iter().any(|o| o.id == a.id) {
                out.push(a.clone());
            }
        }
    }
    out
}

pub fn default_app(path: &str) -> Option<App> {
    apps_for(path).into_iter().next()
}

/// Opens a file with its default application (programs run in a
/// terminal).
pub fn open(path: &str) -> Result<(), String> {
    match default_app(path) {
        Some(a) => open_with(&a, path),
        None => Err(format!(
            "{}: no application opens this file",
            fs::basename(path)
        )),
    }
}

pub fn open_with(app: &App, path: &str) -> Result<(), String> {
    if path_is_file(path) {
        add_recent(path);
    }
    crate::spawn(&app.path, &[path])
        .map(|_| ())
        .map_err(|e| format!("{}: {e}", app.name))
}

fn path_is_file(path: &str) -> bool {
    fs::stat(path).is_ok_and(|s| s.mode & S_IFMT == S_IFREG)
}

// ---- recent files ----

const RECENT_MAX: usize = 20;

fn recent_path() -> String {
    let base = fs::join(&home(), ".local");
    let _ = fs::mkdir(&base, 0o755);
    let share = fs::join(&base, "share");
    let _ = fs::mkdir(&share, 0o755);
    fs::join(&share, "recent")
}

/// Recently opened files, newest first (only those that still exist).
pub fn recent() -> Vec<String> {
    let text = fs::read(&recent_path()).unwrap_or_default();
    String::from_utf8_lossy(&text)
        .lines()
        .filter(|l| !l.is_empty() && fs::exists(l))
        .map(String::from)
        .collect()
}

/// Puts a file at the top of the recent list.
pub fn add_recent(path: &str) {
    let path = if path.starts_with('/') {
        String::from(path)
    } else {
        fs::join(&fs::getcwd().unwrap_or_else(|_| String::from("/")), path)
    };
    let mut list = recent();
    list.retain(|p| *p != path);
    list.insert(0, path);
    list.truncate(RECENT_MAX);
    let mut out = String::new();
    for p in list {
        out.push_str(&p);
        out.push('\n');
    }
    let _ = fs::write(&recent_path(), out.as_bytes());
}
