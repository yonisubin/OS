//! Settings files: `/etc/xdg-rux/NAME.conf` (system defaults) overridden
//! by `~/.config/rux/NAME.conf` (the user's choices). The desktop's look
//! and behaviour live in `desktop.conf` (see `ui::config::Appearance`).
//!
//! A program that changes settings saves the user's file and calls
//! [`changed`]: the window server re-reads them and tells every client
//! (`Msg::ConfigChanged`), and `UiWindow`s re-theme themselves.

use crate::Display;
use alloc::string::String;
use ui::config::{Appearance, Ini};
use ulib::prelude::*;

pub const SYSTEM_DIR: &str = "/etc/xdg-rux";
/// The desktop settings file's name.
pub const DESKTOP: &str = "desktop";

fn read_ini(path: &str) -> Ini {
    fs::read(path)
        .map(|b| Ini::parse(&String::from_utf8_lossy(&b)))
        .unwrap_or_default()
}

/// The user's file for `name` (created directories on demand).
pub fn user_path(name: &str) -> String {
    crate::assoc::config_path(&format!("{name}.conf"))
}

/// The system defaults merged with the user's settings.
pub fn load(name: &str) -> Ini {
    let mut ini = read_ini(&fs::join(SYSTEM_DIR, &format!("{name}.conf")));
    ini.merge(&read_ini(&user_path(name)));
    ini
}

/// The user's own settings only (to change and save back).
pub fn load_user(name: &str) -> Ini {
    read_ini(&user_path(name))
}

pub fn save_user(name: &str, ini: &Ini) -> SysResult<()> {
    fs::write(&user_path(name), ini.to_text().as_bytes())
}

/// The desktop's appearance from `desktop.conf`.
pub fn appearance() -> Appearance {
    Appearance::from_ini(&load(DESKTOP))
}

/// Sets one value in the user's file for `name`.
pub fn set(name: &str, section: &str, key: &str, value: &str) -> SysResult<()> {
    let mut ini = load_user(name);
    ini.set(section, key, value);
    save_user(name, &ini)
}

/// Removes one value from the user's file (back to the default).
pub fn unset(name: &str, section: &str, key: &str) -> SysResult<()> {
    let mut ini = load_user(name);
    ini.remove(section, key);
    save_user(name, &ini)
}

/// Tells the window server (and through it every program) that settings
/// changed.
pub fn changed(d: &mut Display) {
    let _ = d.send(&wsproto::Msg::ReloadConfig);
}
