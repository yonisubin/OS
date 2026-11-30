//! US keyboard layout: characters to Linux key codes.

pub const KEY_ESC: u16 = 1;
pub const KEY_BACKSPACE: u16 = 14;
pub const KEY_TAB: u16 = 15;
pub const KEY_ENTER: u16 = 28;
pub const KEY_LEFTCTRL: u16 = 29;
pub const KEY_LEFTSHIFT: u16 = 42;
pub const KEY_LEFTALT: u16 = 56;
pub const KEY_SPACE: u16 = 57;

const ROWS: [(&str, &str, u16); 4] = [
    ("1234567890-=", "!@#$%^&*()_+", 2),
    ("qwertyuiop[]", "QWERTYUIOP{}", 16),
    ("asdfghjkl;'`", "ASDFGHJKL:\"~", 30),
    ("\\zxcvbnm,./", "|ZXCVBNM<>?", 43),
];

/// The key code for `c` and whether Shift is needed.
pub fn char_to_key(c: char) -> Option<(u16, bool)> {
    match c {
        '\n' | '\r' => return Some((KEY_ENTER, false)),
        '\t' => return Some((KEY_TAB, false)),
        ' ' => return Some((KEY_SPACE, false)),
        '\x08' | '\x7f' => return Some((KEY_BACKSPACE, false)),
        '\x1b' => return Some((KEY_ESC, false)),
        _ => {}
    }
    for (plain, shifted, first) in ROWS {
        if let Some(i) = plain.chars().position(|p| p == c) {
            return Some((first + i as u16, false));
        }
        if let Some(i) = shifted.chars().position(|p| p == c) {
            return Some((first + i as u16, true));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout() {
        assert_eq!(char_to_key('a'), Some((30, false)));
        assert_eq!(char_to_key('A'), Some((30, true)));
        assert_eq!(char_to_key('1'), Some((2, false)));
        assert_eq!(char_to_key('='), Some((13, false)));
        assert_eq!(char_to_key('q'), Some((16, false)));
        assert_eq!(char_to_key(']'), Some((27, false)));
        assert_eq!(char_to_key('`'), Some((41, false)));
        assert_eq!(char_to_key('|'), Some((43, true)));
        assert_eq!(char_to_key('z'), Some((44, false)));
        assert_eq!(char_to_key('/'), Some((53, false)));
        assert_eq!(char_to_key('?'), Some((53, true)));
        assert_eq!(char_to_key('\n'), Some((KEY_ENTER, false)));
        assert_eq!(char_to_key('é'), None);
    }
}
