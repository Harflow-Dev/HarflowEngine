//! JSONC reading for opencode's config: comments and trailing commas removed, every other
//! character kept, then ordinary JSON. Offsets in messages count characters, as Python's do.
use super::decode::json;
use hf_domain::setup::value::ConfigValue;

fn string_end(text: &[char], start: usize) -> Result<usize, String> {
    let mut at = start + 1;
    while at < text.len() {
        match text[at] {
            '\\' => at += 2,
            '"' => return Ok(at + 1),
            _ => at += 1,
        }
    }
    Err(format!("unterminated string at offset {start}"))
}

fn find(text: &[char], from: usize, needle: [char; 2]) -> Option<usize> {
    (from..text.len().saturating_sub(1))
        .find(|at| text[*at] == needle[0] && text[at + 1] == needle[1])
}

/// `text` without comments and trailing commas. A comma is trailing only when it follows a
/// value; after `{`, `[` or another comma it is kept so that the JSON reader rejects it.
pub fn strip(text: &str) -> Result<String, String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<String> = Vec::new();
    let (mut pending, mut previous): (Option<usize>, Option<char>) = (None, None);
    let mut at = usize::from(chars.first() == Some(&'\u{feff}'));
    while at < chars.len() {
        let ch = chars[at];
        let next = chars.get(at + 1).copied();
        if ch == '"' {
            let end = string_end(&chars, at)?;
            out.push(chars[at..end.min(chars.len())].iter().collect());
            (pending, previous, at) = (None, Some('"'), end);
        } else if ch == '/' && next == Some('/') {
            at = chars[at..]
                .iter()
                .position(|c| *c == '\n')
                .map_or(chars.len(), |found| at + found);
        } else if ch == '/' && next == Some('*') {
            let close = find(&chars, at + 2, ['*', '/'])
                .ok_or_else(|| format!("unterminated block comment at offset {at}"))?;
            out.push(" ".to_owned());
            at = close + 2;
        } else if matches!(ch, ' ' | '\t' | '\r' | '\n') {
            out.push(ch.to_string());
            at += 1;
        } else {
            if matches!(ch, '}' | ']')
                && let Some(index) = pending
            {
                out[index].clear();
            }
            let trailing_candidate = ch == ',' && !matches!(previous, None | Some('{' | '[' | ','));
            pending = trailing_candidate.then_some(out.len());
            previous = Some(ch);
            out.push(ch.to_string());
            at += 1;
        }
    }
    Ok(out.concat())
}

/// `jsonc.loads`: strip, then read as JSON. The error is the text inside the caller's parentheses.
pub fn loads(text: &str) -> Result<ConfigValue, String> {
    json(&strip(text)?)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn strips_comments_and_trailing_commas_outside_strings() {
        let input = "\u{feff}{ // c\n \"u\": \"https://x//y,}\", /* b */ \"a\": [1,2,],\n}";
        assert_eq!(
            strip(input).unwrap(),
            "{ \n \"u\": \"https://x//y,}\",   \"a\": [1,2]\n}"
        );
        assert_eq!(strip("1/**/2").unwrap(), "1 2");
    }

    #[test]
    fn malformed_commas_survive_for_the_json_reader() {
        assert_eq!(strip("{,}").unwrap(), "{,}");
        assert!(loads("{,}").is_err());
        assert_eq!(strip("[1,,]").unwrap(), "[1,,]");
    }

    #[test]
    fn reports_unterminated_constructs_with_character_offsets() {
        assert_eq!(
            strip("é \"abc").unwrap_err(),
            "unterminated string at offset 2"
        );
        assert_eq!(
            strip("é /* x").unwrap_err(),
            "unterminated block comment at offset 2"
        );
        assert_eq!(
            strip("\"a\\\"").unwrap_err(),
            "unterminated string at offset 0"
        );
    }
}
