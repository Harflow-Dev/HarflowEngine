//! Text helpers shared by the ctl layers.

/// Python's `repr` of a string. ASCII and Latin-1 controls, the separators and format
/// characters listed in `NON_PRINTABLE` and the private-use area are escaped as Python does
/// (`\xNN`, `\uNNNN`, `\UNNNNNNNN`). Unassigned code points and the rarer format
/// characters are not tabulated and stay literal, which differs from `str.isprintable`.
pub fn py_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(quote);
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if is_non_printable(c) => escape(&mut out, c),
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// Non-ASCII code points that `str.isprintable` rejects, as inclusive ranges: C1 controls,
/// no-break space, soft hyphen, Arabic/Mongolian format characters, the general-punctuation
/// spaces, separators and format characters, the ideographic space, the zero-width
/// no-break space, the interlinear annotation characters and the private-use areas.
const NON_PRINTABLE: [(u32, u32); 20] = [
    (0x80, 0xa0),
    (0xad, 0xad),
    (0x600, 0x605),
    (0x61c, 0x61c),
    (0x6dd, 0x6dd),
    (0x1680, 0x1680),
    (0x180e, 0x180e),
    (0x2000, 0x200f),
    (0x2028, 0x202f),
    (0x205f, 0x2064),
    (0x2066, 0x206f),
    (0x3000, 0x3000),
    (0xe000, 0xf8ff),
    (0xfeff, 0xfeff),
    (0xfff9, 0xfffb),
    (0xf0000, 0xffffd),
    (0x100000, 0x10fffd),
    (0xe0001, 0xe0001),
    (0xe0020, 0xe007f),
    (0x110bd, 0x110bd),
];

fn is_non_printable(c: char) -> bool {
    let code = c as u32;
    code < 0x20
        || code == 0x7f
        || NON_PRINTABLE
            .iter()
            .any(|(low, high)| (*low..=*high).contains(&code))
}

fn escape(out: &mut String, c: char) {
    let code = c as u32;
    let (marker, width) = if code <= 0xff {
        ('x', 2)
    } else if code <= 0xffff {
        ('u', 4)
    } else {
        ('U', 8)
    };
    out.push('\\');
    out.push(marker);
    let digits = hex(code);
    for _ in digits.len()..width {
        out.push('0');
    }
    out.push_str(&digits);
}

fn hex(mut code: u32) -> String {
    let mut digits = Vec::new();
    while code > 0 {
        digits.push(char::from_digit(code % 16, 16).unwrap_or('0'));
        code /= 16;
    }
    if digits.is_empty() {
        digits.push('0');
    }
    digits.iter().rev().collect()
}

/// Python's `str.strip()` set: `char::is_whitespace` plus the separators U+001C to U+001F.
pub fn py_is_blank(text: &str) -> bool {
    text.chars().all(py_is_whitespace)
}
/// Python `str.isspace` for one character (also the `re` `\s` set).
pub fn py_is_whitespace(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// Python `re` `\w` for `str`: alphanumeric (Unicode categories L and N) or `_`. Rust's
/// `char::is_alphanumeric` differs (it includes Other_Alphabetic marks), so this uses a generated table.
pub fn py_is_word(c: char) -> bool {
    let cp = c as u32;
    crate::text_word::WORD_RANGES
        .binary_search_by(|&(lo, hi)| {
            if cp < lo {
                std::cmp::Ordering::Greater
            } else if cp > hi {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;
    use crate::text_word::WORD_RANGES;

    /// Every code point for which CPython 3.11.15 (Unicode 14.0.0) `str.isspace()` is true.
    const PY_SPACE: &[u32] = &[
        0x9, 0xa, 0xb, 0xc, 0xd, 0x1c, 0x1d, 0x1e, 0x1f, 0x20, 0x85, 0xa0, 0x1680, 0x2000, 0x2001,
        0x2002, 0x2003, 0x2004, 0x2005, 0x2006, 0x2007, 0x2008, 0x2009, 0x200a, 0x2028, 0x2029,
        0x202f, 0x205f, 0x3000,
    ];
    /// `(code point, re.match(r"\w", chr(cp)) is not None)` from CPython 3.11.15.
    const PY_WORD: &[(u32, bool)] = &[
        (0x2f, false),
        (0x30, true),
        (0x39, true),
        (0x3a, false),
        (0x40, false),
        (0x41, true),
        (0x5a, true),
        (0x5b, false),
        (0x5e, false),
        (0x5f, true),
        (0x60, false),
        (0x61, true),
        (0x7a, true),
        (0x7b, false),
        (0xaa, true),
        (0xb2, true),
        (0xb5, true),
        (0xb7, false),
        (0xba, true),
        (0xbc, true),
        (0xd7, false),
        (0xd8, true),
        (0xf7, false),
        (0xf8, true),
        (0x300, false),
        (0x37e, false),
        (0x387, false),
        (0x5be, false),
        (0x5d0, true),
        (0x660, true),
        (0x6dd, false),
        (0x903, false),
        (0x93e, false),
        (0x94d, false),
        (0x966, true),
        (0x1100, true),
        (0x2160, true),
        (0x2167, true),
        (0x2460, true),
        (0x24b6, false),
        (0x2c60, true),
        (0x3007, true),
        (0x3040, false),
        (0x3099, false),
        (0x4e00, true),
        (0x9fff, true),
        (0xac00, true),
        (0xd7a3, true),
        (0xe000, false),
        (0xff10, true),
        (0xff3f, false),
        (0xff21, true),
        (0xfe0f, false),
        (0x200b, false),
        (0x200d, false),
        (0x1f600, false),
        (0x1d7ce, true),
        (0x1e900, true),
        (0x20000, true),
        (0x2a6df, true),
        (0x2ebe0, true),
        (0x2f800, true),
        (0x2fa1d, true),
        (0x30000, true),
        (0x3134a, true),
        (0x3134b, false),
        (0xe0100, false),
        (0xfffff, false),
        (0x10ffff, false),
        (0x10000, true),
        (0x1f130, false),
        (0x2070, true),
        (0x2189, true),
        (0x3248, true),
        (0x1d400, true),
    ];

    fn ch(cp: u32) -> char {
        char::from_u32(cp).unwrap()
    }

    #[test]
    fn whitespace_matches_python_for_every_code_point() {
        for cp in 0..=0x10ffffu32 {
            let Some(c) = char::from_u32(cp) else {
                continue;
            };
            assert_eq!(py_is_whitespace(c), PY_SPACE.contains(&cp), "U+{cp:04X}");
        }
    }
    #[test]
    fn whitespace_named_cases() {
        for c in [
            '\t', '\n', '\u{b}', '\u{c}', '\r', '\u{1c}', '\u{1f}', ' ', '\u{85}', '\u{a0}',
            '\u{2003}', '\u{3000}',
        ] {
            assert!(py_is_whitespace(c), "{c:?}");
        }
        for c in [
            '\0', '\u{8}', '\u{e}', '\u{1b}', 'a', '0', '_', '\u{180e}', '\u{200b}', '\u{feff}',
            '\u{2060}',
        ] {
            assert!(!py_is_whitespace(c), "{c:?}");
        }
    }
    #[test]
    fn blank_text() {
        assert!(py_is_blank(""));
        assert!(py_is_blank(" \t\r\n"));
        assert!(py_is_blank("\u{1c}\u{1d}\u{1e}\u{1f}"));
        assert!(py_is_blank("\u{a0}\u{85}\u{2028}\u{3000}"));
        assert!(!py_is_blank("a"));
        assert!(!py_is_blank(" a "));
        assert!(!py_is_blank("\u{200b}"));
        assert!(!py_is_blank(" \u{0}"));
    }
    #[test]
    fn word_matches_python_samples() {
        for (cp, expected) in PY_WORD {
            assert_eq!(py_is_word(ch(*cp)), *expected, "U+{cp:04X}");
        }
    }
    #[test]
    fn word_ascii_is_alphanumeric_or_underscore() {
        for c in (0u8..128).map(char::from) {
            assert_eq!(
                py_is_word(c),
                c.is_ascii_alphanumeric() || c == '_',
                "{c:?}"
            );
        }
    }
    #[test]
    fn word_differs_from_rust_alphanumeric() {
        // Other_Alphabetic marks and circled letters are alphanumeric in Rust but not `\w`.
        for cp in [0x24b6u32, 0x903, 0x93e, 0x1f130] {
            assert!(!py_is_word(ch(cp)), "U+{cp:04X}");
        }
        assert!(ch(0x24b6).is_alphanumeric());
        // `_` is a word character in Python but not alphanumeric in Rust.
        assert!(py_is_word('_') && !'_'.is_alphanumeric());
    }
    #[test]
    fn word_table_is_sorted_disjoint_and_in_range() {
        assert!(!WORD_RANGES.is_empty());
        for (lo, hi) in WORD_RANGES.iter() {
            assert!(lo <= hi, "{lo:#x}..{hi:#x}");
            assert!(*hi <= 0x10ffff);
        }
        for pair in WORD_RANGES.windows(2) {
            let (_, prev_hi) = pair[0];
            let (next_lo, _) = pair[1];
            // Adjacent ranges would have been merged by the generator.
            assert!(prev_hi + 1 < next_lo, "{pair:x?}");
        }
    }
    #[test]
    fn word_table_edges_are_exact_for_every_range() {
        for (lo, hi) in WORD_RANGES.iter() {
            for cp in [*lo, *hi, (*lo + *hi) / 2] {
                if let Some(c) = char::from_u32(cp) {
                    assert!(py_is_word(c), "inside U+{cp:04X}");
                }
            }
            if let Some(c) = lo.checked_sub(1).and_then(char::from_u32) {
                assert!(!py_is_word(c), "below U+{lo:04X}");
            }
            if let Some(c) = char::from_u32(hi + 1) {
                assert!(!py_is_word(c), "above U+{hi:04X}");
            }
        }
    }
    #[test]
    fn word_is_false_past_the_last_range() {
        assert!(py_is_word(ch(0x3134a)));
        assert!(!py_is_word(ch(0x3134b)));
        assert!(!py_is_word(char::MAX));
        assert!(!py_is_word('\u{e000}'));
    }
}
