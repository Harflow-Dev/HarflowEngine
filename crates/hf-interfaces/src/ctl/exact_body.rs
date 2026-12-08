//! A stored event body read as JSON, with the integers that `serde_json` would misread kept
//! apart. Without `arbitrary_precision`, serde types an integer token above `u64::MAX`, below
//! `i64::MIN`, or `-0` as a float, which prints in the wrong form. The body still parses to
//! serde's own `Value`, so every other value keeps its spelling; the misread tokens are listed
//! by JSON pointer with their exact digits, for the writers and sizers in `py_exact` to use.
//! The list is built only here, from the bytes serde accepted. No marker exists in the value.
use super::{
    json_string,
    py_exact::{Exacts, Node, segment},
};
use serde_json::Value;
use std::collections::HashMap;

/// Deeper than serde accepts; the walk gives up (an empty set) rather than recurse further.
const MAX_DEPTH: usize = 130;
/// A run of this many digits may be an integer serde misreads.
const LONG_RUN: usize = 19;

pub(super) struct ExactBody {
    pub value: Value,
    /// Positions are relative to `value`.
    pub exact: Exacts,
}

/// The body as serde reads it, plus its misread integers. `None` where serde rejects it.
pub(super) fn parse_body(bytes: &[u8]) -> Option<ExactBody> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    let exact = if may_misread(bytes) && has_float(&value) {
        Walk::new(bytes).misread().unwrap_or_default()
    } else {
        Exacts::default()
    };
    Some(ExactBody { value, exact })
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

/// A single pass over bytes serde already accepted. It builds the set bottom-up, so no path is
/// ever spelled out. Duplicate keys keep the last member, as serde's map does, so what was found
/// under an overwritten key is dropped.
struct Walk<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Walk<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    fn misread(mut self) -> Option<Exacts> {
        Some(Exacts::from_node(self.value(0)?))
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

    fn value(&mut self, depth: usize) -> Option<Node> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.blanks();
        match self.peek()? {
            b'{' => self.object(depth),
            b'[' => self.array(depth),
            b'"' => self.string().map(|_| Node::default()),
            b'-' | b'0'..=b'9' => self.number(),
            _ => {
                while matches!(self.peek(), Some(b'a'..=b'z')) {
                    self.at += 1;
                }
                Some(Node::default())
            }
        }
    }

    fn array(&mut self, depth: usize) -> Option<Node> {
        self.at += 1;
        let mut node = Node::default();
        self.blanks();
        if self.peek() == Some(b']') {
            self.at += 1;
            return Some(node);
        }
        for index in 0usize.. {
            let item = self.value(depth + 1)?;
            if !item.is_empty() {
                node.children.insert(index.to_string(), item);
            }
            self.blanks();
            match self.peek()? {
                b',' => self.at += 1,
                b']' => {
                    self.at += 1;
                    return Some(node);
                }
                _ => return None,
            }
        }
        None
    }

    fn object(&mut self, depth: usize) -> Option<Node> {
        self.at += 1;
        let mut members: HashMap<String, Node> = HashMap::new();
        self.blanks();
        if self.peek() == Some(b'}') {
            self.at += 1;
            return Some(Node::default());
        }
        loop {
            let key = self.string()?;
            self.eat(b':')?;
            let item = self.value(depth + 1)?;
            if !item.is_empty() {
                members.insert(segment(&key), item);
            } else if !members.is_empty() {
                members.remove(&segment(&key));
            }
            self.blanks();
            match self.peek()? {
                b',' => self.at += 1,
                b'}' => {
                    self.at += 1;
                    return Some(Node {
                        text: None,
                        children: members,
                    });
                }
                _ => return None,
            }
        }
    }

    fn number(&mut self) -> Option<Node> {
        let start = self.at;
        while matches!(
            self.peek(),
            Some(b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')
        ) {
            self.at += 1;
        }
        let token = std::str::from_utf8(&self.bytes[start..self.at]).ok()?;
        let mut node = Node::default();
        if token.bytes().any(|byte| matches!(byte, b'.' | b'e' | b'E')) {
            return Some(node);
        }
        let (negative, digits) = token
            .strip_prefix('-')
            .map_or((false, token), |rest| (true, rest));
        if misread(negative, digits) {
            node.text = Some(match (negative, digits) {
                (true, "0") => "0".to_string(),
                (true, _) => format!("-{digits}"),
                _ => digits.to_string(),
            });
        }
        Some(node)
    }

    fn string(&mut self) -> Option<String> {
        self.blanks();
        json_string::decode(self.bytes, &mut self.at)
    }
}
