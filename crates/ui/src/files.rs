//! Helpers for file managers and file dialogs that need no file system:
//! extensions, size text, numbered copy names, text sniffing, and the
//! `key=value` format of `.app`, `.trashinfo` and settings files.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The last path component.
pub fn basename(path: &str) -> &str {
    let p = path.trim_end_matches('/');
    match p.rfind('/') {
        Some(i) => &p[i + 1..],
        None => p,
    }
}

/// The extension of a file name, lower case with the dot ("" if none;
/// a leading dot, as in ".profile", is not an extension).
pub fn extension(name: &str) -> String {
    let base = basename(name);
    match base.rfind('.') {
        Some(i) if i > 0 => base[i..].to_ascii_lowercase(),
        _ => String::new(),
    }
}

/// Whether a file name has one of the extensions (given with or without
/// the dot, any case).
pub fn has_extension(name: &str, exts: &[&str]) -> bool {
    let e = extension(name);
    let e = e.trim_start_matches('.');
    !e.is_empty()
        && exts
            .iter()
            .any(|x| x.trim_start_matches('.').eq_ignore_ascii_case(e))
}

/// Whether a picture viewer can show the file.
pub fn is_image(name: &str) -> bool {
    has_extension(name, &["ppm", "pgm", "bmp", "png"])
}

/// "512 B", "1.5 KiB", "3.2 MiB".
pub fn human_size(n: u64) -> String {
    match n {
        0..=1023 => format!("{n} B"),
        1024..=1_048_575 => format!("{}.{} KiB", n / 1024, n % 1024 * 10 / 1024),
        _ => format!("{}.{} MiB", n >> 20, ((n & 0xfffff) * 10) >> 20),
    }
}

/// The `n`th name for a copy: "name.txt" -> "name (2).txt".
pub fn numbered_name(name: &str, n: u32) -> String {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    format!("{stem} ({n}){ext}")
}

/// Whether the start of a file looks like text: no NUL bytes and valid
/// UTF-8 (a character cut off at the end of the sample is allowed).
pub fn looks_like_text(sample: &[u8]) -> bool {
    let valid = match core::str::from_utf8(sample) {
        Ok(_) => true,
        Err(e) => e.error_len().is_none(),
    };
    !sample.contains(&0) && valid
}

/// The `key=value` lines of a text, trimmed; `#` comments, `[section]`
/// headers and other lines are skipped.
pub fn key_values(text: &str) -> Vec<(&str, &str)> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#') && !l.starts_with('['))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim(), v.trim()))
        .collect()
}

/// The value of `key` in a `key=value` text.
pub fn value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    key_values(text)
        .into_iter()
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_extensions() {
        assert_eq!(basename("/a/b/c.txt"), "c.txt");
        assert_eq!(basename("/a/b/"), "b");
        assert_eq!(extension("/x/Photo.PPM"), ".ppm");
        assert_eq!(extension(".profile"), "");
        assert_eq!(extension("/dir.d/file"), "");
        assert!(has_extension("a.Txt", &["txt", "md"]));
        assert!(has_extension("a.md", &[".md"]));
        assert!(!has_extension("README", &["txt"]));
        assert!(is_image("hills.ppm") && !is_image("notes.txt"));
        assert_eq!(numbered_name("notes.txt", 2), "notes (2).txt");
        assert_eq!(numbered_name("Folder", 3), "Folder (3)");
        assert_eq!(numbered_name(".hidden", 2), ".hidden (2)");
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1536), "1.5 KiB");
        assert_eq!(human_size(3 << 20), "3.0 MiB");
    }

    #[test]
    fn text_sniffing() {
        assert!(looks_like_text(b"hello\nworld"));
        assert!(!looks_like_text(b"\x7fELF\x00\x01"));
        // "é" cut after its first byte at the end of the sample.
        assert!(looks_like_text(&"caf\u{e9}".as_bytes()[..4]));
        assert!(!looks_like_text(b"\xff\xfeabc"));
    }

    #[test]
    fn key_value_files() {
        let t = "[Trash Info]\n# comment\nPath=/root/a b.txt\n DeletionDate = 2026-12-06T01:00:00\nnoise\n";
        assert_eq!(value(t, "Path"), Some("/root/a b.txt"));
        assert_eq!(value(t, "DeletionDate"), Some("2026-12-06T01:00:00"));
        assert_eq!(value(t, "Missing"), None);
        assert_eq!(key_values(t).len(), 2);
    }
}
