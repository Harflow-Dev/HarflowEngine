#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! `py_is_blank` is Python's `str.strip()` emptiness test, including the U+001C-U+001F separators.
use hf_domain::text::py_is_blank;

#[test]
fn empty_and_ascii_whitespace_are_blank() {
    for text in ["", " ", "  \t\r\n", "\u{b}\u{c}", " \n \n "] {
        assert!(py_is_blank(text), "{text:?}");
    }
}

#[test]
fn file_group_record_and_unit_separators_are_blank() {
    for code in 0x1c..=0x1f_u32 {
        let c = char::from_u32(code).unwrap();
        assert!(py_is_blank(&c.to_string()), "U+{code:04X}");
        assert!(py_is_blank(&format!(" {c}\t{c}")), "U+{code:04X} mixed");
    }
    assert!(py_is_blank("\u{1f}\u{1e}\u{1d}\u{1c}"));
    // The neighbours of the range are not whitespace.
    for code in [0x1b_u32, 0x20 + 1] {
        assert!(
            !py_is_blank(&char::from_u32(code).unwrap().to_string()),
            "U+{code:04X}"
        );
    }
}

#[test]
fn unicode_spaces_are_blank_and_zero_width_characters_are_not() {
    for text in [
        "\u{a0}",
        "\u{85}",
        "\u{1680}",
        "\u{2000}\u{200a}",
        "\u{2028}\u{2029}",
        "\u{202f}",
        "\u{205f}",
        "\u{3000}",
    ] {
        assert!(py_is_blank(text), "{text:?}");
    }
    // `str.strip()` keeps U+200B and U+FEFF, so these prompts are not empty.
    for text in ["\u{200b}", "\u{feff}", " \u{200b} "] {
        assert!(!py_is_blank(text), "{text:?}");
    }
}

#[test]
fn any_visible_character_makes_the_text_not_blank() {
    for text in ["a", " a ", "\u{1c}x\u{1f}", "\0", "\u{7f}", "\u{1f600}"] {
        assert!(!py_is_blank(text), "{text:?}");
    }
}
