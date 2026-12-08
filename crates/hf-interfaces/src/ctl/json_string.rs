//! Decoding of a JSON string literal from bytes that `serde_json` has already accepted.

/// The text of the string literal that starts at `*at` (on its opening quote); `*at` moves past
/// the closing quote. `None` for anything a validated body cannot contain.
pub(super) fn decode(bytes: &[u8], at: &mut usize) -> Option<String> {
    if bytes.get(*at)? != &b'"' {
        return None;
    }
    *at += 1;
    let mut out: Vec<u8> = Vec::new();
    loop {
        let byte = *bytes.get(*at)?;
        *at += 1;
        match byte {
            b'"' => return String::from_utf8(out).ok(),
            b'\\' => {
                let escape = *bytes.get(*at)?;
                *at += 1;
                match escape {
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'b' => out.push(8),
                    b'f' => out.push(12),
                    b'u' => {
                        let mut buf = [0u8; 4];
                        out.extend_from_slice(unicode(bytes, at)?.encode_utf8(&mut buf).as_bytes());
                    }
                    other => out.push(other),
                }
            }
            other => out.push(other),
        }
    }
}

fn hex4(bytes: &[u8], at: &mut usize) -> Option<u32> {
    let digits = bytes.get(*at..*at + 4)?;
    *at += 4;
    u32::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()
}

/// The character of a `\u` escape (after the `u`), joining a surrogate pair.
fn unicode(bytes: &[u8], at: &mut usize) -> Option<char> {
    let first = hex4(bytes, at)?;
    if (0xD800..0xDC00).contains(&first) {
        if bytes.get(*at..*at + 2)? != b"\\u" {
            return None;
        }
        *at += 2;
        let second = hex4(bytes, at)?.checked_sub(0xDC00)?;
        return char::from_u32(0x10000 + ((first - 0xD800) << 10) + second);
    }
    char::from_u32(first)
}
