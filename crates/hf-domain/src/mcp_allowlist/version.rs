//! OpenCode's `--version` line: Python's `(?:^|\s)v?(\d+)\.` search and the `>= 2` test.
use crate::setup::pystr::{is_space, strip};

/// What the major version of the stripped output says; `None` when no version is found. A major
/// of any size counts, as Python integers do.
pub fn major_is_two_or_more(stdout: &str) -> Option<bool> {
    let text = strip(stdout);
    let boundaries = std::iter::once(0).chain(
        text.char_indices()
            .filter(|(_, c)| is_space(*c))
            .map(|(at, c)| at + c.len_utf8()),
    );
    for start in boundaries {
        let rest = &text[start..];
        let rest = rest.strip_prefix('v').unwrap_or(rest);
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && rest[digits..].starts_with('.') {
            let trimmed = rest[..digits].trim_start_matches('0');
            let first = trimmed.as_bytes().first();
            return Some(trimmed.len() > 1 || first.is_some_and(|d| *d >= b'2'));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::major_is_two_or_more as major;

    #[test]
    fn reads_the_first_version_after_a_boundary() {
        for (text, want) in [
            ("1.18.34", Some(false)),
            ("v1.2", Some(false)),
            ("opencode v0.9.1", Some(false)),
            ("\n  1.5.0\n", Some(false)),
            ("2.0.1", Some(true)),
            ("10.0", Some(true)),
            ("foo\nv3.1", Some(true)),
            ("00.1", Some(false)),
            ("99999999999999999999999.1", Some(true)),
            ("1", None),
            ("unknown", None),
            ("x1.2", None),
            ("", None),
        ] {
            assert_eq!(major(text), want, "{text:?}");
        }
    }
}
