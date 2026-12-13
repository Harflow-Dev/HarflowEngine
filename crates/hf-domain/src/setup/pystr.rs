//! Python `str` behaviour on text that setup prints: whitespace, line breaks and first lines.

/// The characters `str.isspace` accepts, which differ from Rust's `White_Space` at U+001C to U+001F.
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// `str.strip()`.
pub fn strip(text: &str) -> &str {
    text.trim_matches(is_space)
}

fn is_line_break(c: char) -> bool {
    "\n\r\u{b}\u{c}\u{1c}\u{1d}\u{1e}\u{85}\u{2028}\u{2029}".contains(c)
}

/// `str.splitlines()`: the segments between Python's line breaks. Unlike Python it yields an extra
/// empty segment for `\r\n` (a break after each character) and for a trailing break. That is
/// harmless to the callers, which compare whole lines against non-empty text.
pub fn splitlines(text: &str) -> Vec<&str> {
    text.split(is_line_break).collect()
}

/// `str(exc).strip().splitlines()[0]`, the text of one table row; empty text stays empty.
pub fn first_line(text: &str) -> String {
    strip(text)
        .split(is_line_break)
        .next()
        .unwrap_or("")
        .to_owned()
}

/// `RunResult.tail`: the stripped text, or an ellipsis and its last 600 characters.
pub fn tail(text: &str) -> String {
    let stripped = strip(text);
    let count = stripped.chars().count();
    if count <= 600 {
        return stripped.to_owned();
    }
    let kept: String = stripped.chars().skip(count - 600).collect();
    ["\u{2026}", &kept].concat()
}

/// Text mode reading: `\r\n` and a lone `\r` both become `\n`.
pub fn universal_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn hex_byte(byte: u8) -> String {
    let digits = "0123456789abcdef".as_bytes();
    let pair = [
        char::from(digits[usize::from(byte >> 4)]),
        char::from(digits[usize::from(byte & 15)]),
    ];
    pair.iter().collect()
}

/// Python's `UnicodeDecodeError` text for bytes that are not UTF-8, or `None` when they are.
pub fn utf8_error_text(bytes: &[u8]) -> Option<String> {
    let error = String::from_utf8(bytes.to_vec()).err()?.utf8_error();
    let at = error.valid_up_to();
    let byte = bytes[at];
    let reason = if error.error_len().is_none() {
        "unexpected end of data"
    } else if (0x80..=0xc1).contains(&byte) || byte >= 0xf5 {
        "invalid start byte"
    } else {
        "invalid continuation byte"
    };
    Some(
        [
            "'utf-8' codec can't decode byte 0x",
            &hex_byte(byte),
            " in position ",
            &at.to_string(),
            ": ",
            reason,
        ]
        .concat(),
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn first_line_strips_then_splits() {
        assert_eq!(first_line("  a\nb "), "a");
        assert_eq!(first_line("\u{1c}x\u{2028}y"), "x");
        assert_eq!(first_line(""), "");
    }

    #[test]
    fn decode_error_text_follows_python() {
        assert_eq!(utf8_error_text(b"ok"), None);
        assert_eq!(
            utf8_error_text(b"a\xff").as_deref(),
            Some("'utf-8' codec can't decode byte 0xff in position 1: invalid start byte")
        );
        assert_eq!(
            utf8_error_text(b"\xe2\x28\xa1").as_deref(),
            Some("'utf-8' codec can't decode byte 0xe2 in position 0: invalid continuation byte")
        );
        assert_eq!(
            utf8_error_text(b"ab\xe2\x82").as_deref(),
            Some("'utf-8' codec can't decode byte 0xe2 in position 2: unexpected end of data")
        );
    }

    #[test]
    fn newlines_are_universal() {
        assert_eq!(universal_newlines("a\r\nb\rc\n"), "a\nb\nc\n");
    }

    #[test]
    fn tail_keeps_the_last_600_characters() {
        assert_eq!(tail(" ab \n"), "ab");
        let long = "x".repeat(601);
        let got = tail(&long);
        assert_eq!(got.chars().count(), 601);
        assert!(got.starts_with('…'));
    }
}
