//! Linux key codes to characters (US layout).

/// (unshifted, shifted) characters for key codes 0..=57.
const MAP: [(u8, u8); 58] = [
    (0, 0),
    (0x1b, 0x1b),
    (b'1', b'!'),
    (b'2', b'@'),
    (b'3', b'#'),
    (b'4', b'$'),
    (b'5', b'%'),
    (b'6', b'^'),
    (b'7', b'&'),
    (b'8', b'*'),
    (b'9', b'('),
    (b'0', b')'),
    (b'-', b'_'),
    (b'=', b'+'),
    (8, 8),
    (b'\t', b'\t'),
    (b'q', b'Q'),
    (b'w', b'W'),
    (b'e', b'E'),
    (b'r', b'R'),
    (b't', b'T'),
    (b'y', b'Y'),
    (b'u', b'U'),
    (b'i', b'I'),
    (b'o', b'O'),
    (b'p', b'P'),
    (b'[', b'{'),
    (b']', b'}'),
    (b'\n', b'\n'),
    (0, 0),
    (b'a', b'A'),
    (b's', b'S'),
    (b'd', b'D'),
    (b'f', b'F'),
    (b'g', b'G'),
    (b'h', b'H'),
    (b'j', b'J'),
    (b'k', b'K'),
    (b'l', b'L'),
    (b';', b':'),
    (b'\'', b'"'),
    (b'`', b'~'),
    (0, 0),
    (b'\\', b'|'),
    (b'z', b'Z'),
    (b'x', b'X'),
    (b'c', b'C'),
    (b'v', b'V'),
    (b'b', b'B'),
    (b'n', b'N'),
    (b'm', b'M'),
    (b',', b'<'),
    (b'.', b'>'),
    (b'/', b'?'),
    (0, 0),
    (b'*', b'*'),
    (0, 0),
    (b' ', b' '),
];

/// The character for `code` with Shift and Caps Lock state, if any.
/// Enter gives '\n', Backspace 0x08, Tab '\t', Esc 0x1b.
pub fn to_char(code: u16, shift: bool, caps: bool) -> Option<char> {
    let &(lo, hi) = MAP.get(code as usize)?;
    if lo == 0 {
        return None;
    }
    let letter = lo.is_ascii_lowercase();
    let upper = if letter { shift != caps } else { shift };
    Some((if upper { hi } else { lo }) as char)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn us_layout() {
        assert_eq!(to_char(30, false, false), Some('a'));
        assert_eq!(to_char(30, true, false), Some('A'));
        assert_eq!(to_char(30, false, true), Some('A'));
        assert_eq!(to_char(30, true, true), Some('a'));
        assert_eq!(to_char(2, true, true), Some('!'));
        assert_eq!(to_char(53, false, false), Some('/'));
        assert_eq!(to_char(43, true, false), Some('|'));
        assert_eq!(to_char(28, false, false), Some('\n'));
        assert_eq!(to_char(57, false, false), Some(' '));
        assert_eq!(to_char(42, false, false), None);
        assert_eq!(to_char(200, false, false), None);
    }
}
