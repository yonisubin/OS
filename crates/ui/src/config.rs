//! Settings files and the appearance they describe.
//!
//! Settings are INI text: `[section]` headers and `key = value` lines, `#`
//! or `;` comments. A user's file overrides the system defaults key by
//! key ([`Ini::merge`]). [`Appearance`] turns the `[appearance]`, `[mouse]`
//! and `[clock]` sections into a [`Theme`] and the desktop's options.

use crate::Theme;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use gfx::{rgb, Color};

/// An INI document. Section and key order is kept, so a file written back
/// keeps its layout (comments are dropped).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ini {
    pub sections: Vec<(String, Vec<(String, String)>)>,
}

impl Ini {
    pub fn parse(text: &str) -> Ini {
        let mut ini = Ini::default();
        let mut cur = String::new();
        for line in text.lines() {
            let l = line.trim();
            if l.is_empty() || l.starts_with('#') || l.starts_with(';') {
                continue;
            }
            if let Some(name) = l.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
                cur = name.trim().to_ascii_lowercase();
                ini.section_mut(&cur);
                continue;
            }
            if let Some((k, v)) = l.split_once('=') {
                ini.set(&cur, k.trim(), v.trim());
            }
        }
        ini
    }

    fn section_mut(&mut self, name: &str) -> &mut Vec<(String, String)> {
        let i = match self.sections.iter().position(|s| s.0 == name) {
            Some(i) => i,
            None => {
                self.sections.push((name.to_string(), Vec::new()));
                self.sections.len() - 1
            }
        };
        &mut self.sections[i].1
    }

    pub fn get(&self, section: &str, key: &str) -> Option<&str> {
        self.sections
            .iter()
            .find(|s| s.0 == section)?
            .1
            .iter()
            .find(|kv| kv.0 == key)
            .map(|kv| kv.1.as_str())
    }

    pub fn get_or<'a>(&'a self, section: &str, key: &str, default: &'a str) -> &'a str {
        self.get(section, key).unwrap_or(default)
    }

    pub fn get_bool(&self, section: &str, key: &str, default: bool) -> bool {
        match self.get(section, key).map(|v| v.to_ascii_lowercase()) {
            Some(v) if ["1", "yes", "true", "on"].contains(&v.as_str()) => true,
            Some(v) if ["0", "no", "false", "off"].contains(&v.as_str()) => false,
            _ => default,
        }
    }

    pub fn get_int(&self, section: &str, key: &str, default: i64) -> i64 {
        self.get(section, key)
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    }

    pub fn set(&mut self, section: &str, key: &str, value: &str) {
        let s = self.section_mut(section);
        match s.iter_mut().find(|kv| kv.0 == key) {
            Some(kv) => kv.1 = value.to_string(),
            None => s.push((key.to_string(), value.to_string())),
        }
    }

    pub fn remove(&mut self, section: &str, key: &str) {
        if let Some(s) = self.sections.iter_mut().find(|s| s.0 == section) {
            s.1.retain(|kv| kv.0 != key);
        }
    }

    /// Takes every key of `other`, replacing values present in both.
    pub fn merge(&mut self, other: &Ini) {
        for (sec, kvs) in &other.sections {
            for (k, v) in kvs {
                self.set(sec, k, v);
            }
        }
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for (sec, kvs) in &self.sections {
            if kvs.is_empty() {
                continue;
            }
            if !out.is_empty() {
                out.push('\n');
            }
            if !sec.is_empty() {
                out.push_str(&format!("[{sec}]\n"));
            }
            for (k, v) in kvs {
                out.push_str(&format!("{k} = {v}\n"));
            }
        }
        out
    }
}

/// "#rrggbb" (or "rrggbb") to a colour.
pub fn parse_color(s: &str) -> Option<Color> {
    let h = s.trim().trim_start_matches('#');
    if h.len() != 6 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some(rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

pub fn color_text(c: Color) -> String {
    format!("#{:06x}", c & 0xff_ffff)
}

fn channels(c: Color) -> (u32, u32, u32) {
    ((c >> 16) & 0xff, (c >> 8) & 0xff, c & 0xff)
}

/// `a` mixed with `b`: `t` = 0 gives `a`, 255 gives `b`.
pub fn mix(a: Color, b: Color, t: u32) -> Color {
    let (ar, ag, ab) = channels(a);
    let (br, bg, bb) = channels(b);
    let m = |x: u32, y: u32| ((x * (255 - t) + y * t) / 255) as u8;
    rgb(m(ar, br), m(ag, bg), m(ab, bb))
}

/// Accent colours offered by the settings app.
pub const ACCENTS: [(&str, Color); 6] = [
    ("Blue", rgb(0x25, 0x63, 0xeb)),
    ("Teal", rgb(0x0d, 0x94, 0x88)),
    ("Green", rgb(0x16, 0xa3, 0x4a)),
    ("Orange", rgb(0xea, 0x58, 0x0c)),
    ("Red", rgb(0xdc, 0x26, 0x26)),
    ("Purple", rgb(0x7c, 0x3a, 0xed)),
];

/// Desktop backgrounds offered by the settings app: (name, top, bottom).
pub const BACKDROPS: [(&str, Color, Color); 5] = [
    ("Night", rgb(0x1d, 0x3b, 0x6e), rgb(0x0b, 0x15, 0x2b)),
    ("Forest", rgb(0x1f, 0x5c, 0x45), rgb(0x0a, 0x24, 0x1b)),
    ("Dusk", rgb(0x6b, 0x3a, 0x7a), rgb(0x1c, 0x10, 0x2b)),
    ("Slate", rgb(0x4a, 0x55, 0x63), rgb(0x1c, 0x21, 0x28)),
    ("Sand", rgb(0xc2, 0xa2, 0x76), rgb(0x6e, 0x55, 0x3a)),
];

impl Theme {
    /// This theme with another accent colour (and the colours derived
    /// from it). High contrast keeps its own.
    pub fn with_accent(mut self, accent: Color) -> Theme {
        if self.name == "contrast" {
            return self;
        }
        self.accent = accent;
        let (r, g, b) = channels(accent);
        // Black or white text, whichever reads better on the accent.
        self.on_accent = if r * 299 + g * 587 + b * 114 > 160_000 {
            rgb(0, 0, 0)
        } else {
            rgb(0xff, 0xff, 0xff)
        };
        let (soft, sel) = if self.dark { (70, 100) } else { (40, 60) };
        self.accent_soft = mix(self.window, accent, soft);
        self.selection = mix(self.field, accent, sel);
        self.focus_ring = mix(accent, rgb(0xff, 0xff, 0xff), 70);
        self
    }

    /// Roomier controls (`"comfortable"`) or tighter ones (`"compact"`).
    pub fn with_density(mut self, density: &str) -> Theme {
        match density {
            "compact" => {
                self.row_h -= 2;
                self.control_h -= 4;
                self.pad -= 2;
                self.spacing -= 2;
            }
            "comfortable" => {
                self.row_h += 4;
                self.control_h += 6;
                self.pad += 2;
                self.spacing += 2;
            }
            _ => {}
        }
        self
    }
}

/// What the desktop looks like and how it behaves, from the settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Appearance {
    /// "light", "dark" or "contrast".
    pub theme: String,
    pub accent: Option<Color>,
    /// "normal", "compact" or "comfortable".
    pub density: String,
    /// A picture file, or empty for the gradient.
    pub wallpaper: String,
    pub backdrop: (Color, Color),
    pub show_icons: bool,
    pub clock_24h: bool,
    pub clock_seconds: bool,
    pub double_click_ms: u32,
    pub left_handed: bool,
    pub natural_scroll: bool,
}

impl Appearance {
    pub fn from_ini(ini: &Ini) -> Appearance {
        let backdrop = match ini.get("appearance", "backdrop") {
            Some(v) => {
                let mut it = v.split_whitespace().filter_map(parse_color);
                match (it.next(), it.next()) {
                    (Some(a), Some(b)) => (a, b),
                    (Some(a), None) => (a, a),
                    _ => (BACKDROPS[0].1, BACKDROPS[0].2),
                }
            }
            None => (BACKDROPS[0].1, BACKDROPS[0].2),
        };
        Appearance {
            theme: ini.get_or("appearance", "theme", "light").to_string(),
            accent: ini.get("appearance", "accent").and_then(parse_color),
            density: ini.get_or("appearance", "density", "normal").to_string(),
            wallpaper: ini.get_or("appearance", "wallpaper", "").to_string(),
            backdrop,
            show_icons: ini.get_bool("desktop", "icons", true),
            clock_24h: ini.get_bool("clock", "24h", true),
            clock_seconds: ini.get_bool("clock", "seconds", false),
            double_click_ms: ini
                .get_int("mouse", "double_click_ms", 400)
                .clamp(150, 1500) as u32,
            left_handed: ini.get_bool("mouse", "left_handed", false),
            natural_scroll: ini.get_bool("mouse", "natural_scroll", false),
        }
    }

    pub fn theme(&self) -> Theme {
        let t = Theme::named(&self.theme).with_density(&self.density);
        match self.accent {
            Some(a) => t.with_accent(a),
            None => t,
        }
    }

    /// "14:05" or "2:05 PM" (with seconds if asked).
    pub fn clock(&self, h: u32, m: u32, s: u32) -> String {
        let secs = if self.clock_seconds {
            format!(":{s:02}")
        } else {
            String::new()
        };
        if self.clock_24h {
            format!("{h:02}:{m:02}{secs}")
        } else {
            let h12 = if h.is_multiple_of(12) { 12 } else { h % 12 };
            format!("{h12}:{m:02}{secs} {}", if h < 12 { "AM" } else { "PM" })
        }
    }
}

impl Default for Appearance {
    fn default() -> Appearance {
        Appearance::from_ini(&Ini::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ini_parse_merge_write() {
        let sys = Ini::parse(
            "# defaults\n[Appearance]\ntheme = light\naccent=#2563eb\n\n[clock]\n24h=yes\n",
        );
        let user =
            Ini::parse("[appearance]\ntheme = dark\n; comment\n[mouse]\ndouble_click_ms = 600\n");
        let mut all = sys.clone();
        all.merge(&user);
        assert_eq!(all.get("appearance", "theme"), Some("dark"));
        assert_eq!(all.get("appearance", "accent"), Some("#2563eb"));
        assert!(all.get_bool("clock", "24h", false));
        assert_eq!(all.get_int("mouse", "double_click_ms", 0), 600);
        assert_eq!(all.get("nope", "x"), None);
        let text = all.to_text();
        assert_eq!(Ini::parse(&text), all);
        assert!(text.starts_with("[appearance]\ntheme = dark\n"));
        all.remove("appearance", "accent");
        assert_eq!(all.get("appearance", "accent"), None);
    }

    #[test]
    fn colors() {
        assert_eq!(parse_color("#ff8000"), Some(rgb(0xff, 0x80, 0)));
        assert_eq!(parse_color("00ff00"), Some(rgb(0, 0xff, 0)));
        assert_eq!(parse_color("#fff"), None);
        assert_eq!(parse_color("#gg0000"), None);
        assert_eq!(color_text(rgb(0x25, 0x63, 0xeb)), "#2563eb");
        assert_eq!(
            mix(rgb(0, 0, 0), rgb(255, 255, 255), 255),
            rgb(255, 255, 255)
        );
        assert_eq!(mix(rgb(0, 0, 0), rgb(255, 255, 255), 0), rgb(0, 0, 0));
    }

    #[test]
    fn appearance_to_theme() {
        let a = Appearance::default();
        assert_eq!(a.theme(), Theme::light());
        assert!(a.clock_24h && a.show_icons);
        assert_eq!(a.double_click_ms, 400);
        let ini = Ini::parse("[appearance]\ntheme=dark\naccent=#ea580c\ndensity=comfortable\nbackdrop=#112233 #445566\n[clock]\n24h=no\nseconds=yes\n");
        let a = Appearance::from_ini(&ini);
        let t = a.theme();
        assert!(t.dark);
        assert_eq!(t.accent, rgb(0xea, 0x58, 0x0c));
        assert_ne!(t.selection, Theme::dark().selection);
        assert_eq!(t.row_h, Theme::dark().row_h + 4);
        assert_eq!(a.backdrop, (rgb(0x11, 0x22, 0x33), rgb(0x44, 0x55, 0x66)));
        assert_eq!(a.clock(14, 5, 9), "2:05:09 PM");
        assert_eq!(a.clock(0, 0, 0), "12:00:00 AM");
        // A light accent gets dark text.
        let t = Theme::light().with_accent(rgb(0xff, 0xe0, 0x40));
        assert_eq!(t.on_accent, rgb(0, 0, 0));
        // High contrast keeps its colours.
        let hc = Theme::high_contrast();
        assert_eq!(hc.clone().with_accent(rgb(1, 2, 3)), hc);
    }
}
