//! A stored event body read as JSON, with the integers that `serde_json` would misread kept
//! apart. Without `arbitrary_precision`, serde types an integer token above `u64::MAX`, below
//! `i64::MIN`, or `-0` as a float, which prints in the wrong form. The body still parses to
//! serde's own `Value`, so every other value keeps its spelling; the misread tokens are listed
//! by JSON pointer with their exact digits, for the writers and sizers in `py_exact` to use.
//! The list is built only here, from the bytes serde accepted. No marker exists in the value.
use super::py_exact::{Exact, segment};
use serde_json::Value;
use std::collections::HashMap;

/// Deeper than serde accepts; the walk gives up (an empty list) rather than recurse further.
const MAX_DEPTH: usize = 130;
/// A run of this many digits may be an integer serde misreads.
const LONG_RUN: usize = 19;

pub(super) struct ExactBody {
    pub value: Value,
    /// Pointers are relative to `value`.
    pub exact: Vec<Exact>,
}

/// The body as serde reads it, plus its misread integers. `None` where serde rejects it.
pub(super) fn parse_body(bytes: &[u8]) -> Option<ExactBody> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    let exact = if may_misread(bytes) && has_float(&value) {
        Walk::new(bytes).misread().unwrap_or_default()
    } else {
        Vec::new()
    };
    Some(ExactBody { value, exact })
}

/// Keeps the entries whose pointer still holds a number in `within`.
pub(super) fn retain(exact: &mut Vec<Exact>, within: &Value) {
    exact.retain(|entry| matches!(within.pointer(&entry.pointer), Some(Value::Number(_))));
}

/// The entries of the object's own members, by key.
pub(super) fn top_level(exact: &[Exact]) -> HashMap<String, String> {
    exact
        .iter()
        .filter_map(|entry| {
            let key = entry.pointer.strip_prefix('/')?;
            (!key.contains('/')).then(|| {
                (
                    key.replace("~1", "/").replace("~0", "~"),
                    entry.text.clone(),
                )
            })
        })
        .collect()
}

/// A cheap, conservative test on the raw bytes (string contents included, so a false positive
/// only costs a walk): a run of 19 or more digits, or `-0` not followed by a digit or `.`.
fn may_misread(bytes: &[u8]) -> bool {
    let mut run = 0;
    for (at, byte) in bytes.iter().enumerate() {
        if byte.is_ascii_digit() {
            run += 1;
            if run >= LONG_RUN {
                return true;
            }
            continue;
        }
        run = 0;
        if *byte == b'-'
            && bytes.get(at + 1) == Some(&b'0')
            && !matches!(bytes.get(at + 2), Some(b'0'..=b'9' | b'.'))
        {
            return true;
        }
    }
    false
}

fn has_float(value: &Value) -> bool {
    match value {
        Value::Number(number) => number.is_f64(),
        Value::Array(items) => items.iter().any(has_float),
        Value::Object(map) => map.values().any(has_float),
        _ => false,
    }
}

/// Whether serde types this integer token as a float.
fn misread(negative: bool, digits: &str) -> bool {
    if negative {
        digits == "0" || format!("-{digits}").parse::<i64>().is_err()
    } else {
        digits.parse::<u64>().is_err()
    }
}

/// A single pass over bytes serde already accepted. Duplicate keys keep the last member, as
/// serde's map does, so the entries under an overwritten key are dropped.
struct Walk<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Walk<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    fn misread(mut self) -> Option<Vec<Exact>> {
        let mut found = Vec::new();
        self.value("", 0, &mut found)?;
        Some(found)
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn blanks(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    fn eat(&mut self, byte: u8) -> Option<()> {
        self.blanks();
        (self.peek() == Some(byte)).then(|| self.at += 1)
    }

    fn value(&mut self, path: &str, depth: usize, found: &mut Vec<Exact>) -> Option<()> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.blanks();
        match self.peek()? {
            b'{' => self.object(path, depth, found),
            b'[' => self.array(path, depth, found),
            b'"' => self.string().map(drop),
            b'-' | b'0'..=b'9' => self.number(path, found),
            _ => {
                while matches!(self.peek(), Some(b'a'..=b'z')) {
                    self.at += 1;
                }
                Some(())
            }
        }
    }

    fn array(&mut self, path: &str, depth: usize, found: &mut Vec<Exact>) -> Option<()> {
        self.at += 1;
        self.blanks();
        if self.peek() == Some(b']') {
            self.at += 1;
            return Some(());
        }
        for index in 0usize.. {
            self.value(&format!("{path}/{index}"), depth + 1, found)?;
            self.blanks();
            match self.peek()? {
                b',' => self.at += 1,
                b']' => {
                    self.at += 1;
                    return Some(());
                }
                _ => return None,
            }
        }
        None
    }

    fn object(&mut self, path: &str, depth: usize, found: &mut Vec<Exact>) -> Option<()> {
        self.at += 1;
        self.blanks();
        if self.peek() == Some(b'}') {
            self.at += 1;
            return Some(());
        }
        let mut members: HashMap<String, Vec<Exact>> = HashMap::new();
        loop {
            self.blanks();
            let key = self.string()?;
            self.eat(b':')?;
            let mut inner = Vec::new();
            self.value(&format!("{path}/{}", segment(&key)), depth + 1, &mut inner)?;
            members.insert(key, inner);
            self.blanks();
            match self.peek()? {
                b',' => self.at += 1,
                b'}' => {
                    self.at += 1;
                    break;
                }
                _ => return None,
            }
        }
        found.extend(members.into_values().flatten());
        Some(())
    }

    fn number(&mut self, path: &str, found: &mut Vec<Exact>) -> Option<()> {
        let start = self.at;
        while matches!(
            self.peek(),
            Some(b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')
        ) {
            self.at += 1;
        }
        let token = std::str::from_utf8(&self.bytes[start..self.at]).ok()?;
        if token.bytes().any(|byte| matches!(byte, b'.' | b'e' | b'E')) {
            return Some(());
        }
        let (negative, digits) = token
            .strip_prefix('-')
            .map_or((false, token), |rest| (true, rest));
        if misread(negative, digits) {
            let text = match (negative, digits) {
                (true, "0") => "0".to_string(),
                (true, _) => format!("-{digits}"),
                _ => digits.to_string(),
            };
            found.push(Exact {
                pointer: path.to_string(),
                text,
            });
        }
        Some(())
    }

    /// The decoded text of a string; surrogate pairs were validated by serde.
    fn string(&mut self) -> Option<String> {
        self.blanks();
        if self.peek()? != b'"' {
            return None;
        }
        self.at += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let byte = self.peek()?;
            self.at += 1;
            match byte {
                b'"' => return String::from_utf8(out).ok(),
                b'\\' => {
                    let escape = self.peek()?;
                    self.at += 1;
                    match escape {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'u' => {
                            let ch = self.unicode()?;
                            let mut buf = [0u8; 4];
                            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        }
                        other => out.push(other),
                    }
                }
                other => out.push(other),
            }
        }
    }

    fn hex4(&mut self) -> Option<u32> {
        let digits = self.bytes.get(self.at..self.at + 4)?;
        self.at += 4;
        u32::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()
    }

    fn unicode(&mut self) -> Option<char> {
        let first = self.hex4()?;
        if (0xD800..0xDC00).contains(&first) {
            if self.bytes.get(self.at..self.at + 2)? != b"\\u" {
                return None;
            }
            self.at += 2;
            let second = self.hex4()?;
            return char::from_u32(
                0x10000 + ((first - 0xD800) << 10) + (second.checked_sub(0xDC00)?),
            );
        }
        char::from_u32(first)
    }
}
