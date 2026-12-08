//! Integers of any size written out of band. A document walker that is given an `Exacts` writes
//! (or counts) the stored digits at the listed JSON pointers instead of the value found there.
//! Only the code that owns a document builds one; nothing inside a document can ask for it.
//!
//! The set is a tree of pointer segments, so a long shared prefix is stored once and a walk
//! that leaves every listed path costs nothing beyond the walk itself.
use serde_json::Value;
use std::collections::HashMap;

/// Where the document has JSON pointer `pointer` (RFC 6901), these decimal digits are written
/// instead of the value found there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exact {
    pub pointer: String,
    pub text: String,
}

/// The JSON pointer segment of an object key.
pub(super) fn segment(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

/// The object key of a pointer segment.
pub(super) fn unsegment(segment: &str) -> String {
    segment.replace("~1", "/").replace("~0", "~")
}

/// One position of a document: the digits written there, and the positions below it.
#[derive(Clone, Debug, Default)]
pub(super) struct Node {
    pub(super) text: Option<String>,
    pub(super) children: HashMap<String, Node>,
}

impl Node {
    pub(super) fn is_empty(&self) -> bool {
        self.text.is_none() && self.children.is_empty()
    }

    fn merge(&mut self, other: Node) {
        if other.text.is_some() {
            self.text = other.text;
        }
        for (key, child) in other.children {
            self.children.entry(key).or_default().merge(child);
        }
    }

    /// Drops what `within` no longer holds as a number at the same position.
    fn prune(&mut self, within: &Value) {
        if !matches!(within, Value::Number(_)) {
            self.text = None;
        }
        self.children.retain(|key, child| {
            let Some(inner) = member(within, key) else {
                return false;
            };
            child.prune(inner);
            !child.is_empty()
        });
    }
}

/// The member of `within` at a pointer segment.
fn member<'v>(within: &'v Value, key: &str) -> Option<&'v Value> {
    match within {
        Value::Object(map) => map.get(&unsegment(key)),
        Value::Array(items) => {
            let canonical = key == "0" || !key.starts_with('0');
            let index = key.bytes().all(|b| b.is_ascii_digit()).then_some(key)?;
            items.get(index.parse::<usize>().ok().filter(|_| canonical)?)
        }
        _ => None,
    }
}

/// A set of out-of-band integers by JSON pointer.
#[derive(Clone, Debug, Default)]
pub struct Exacts(Node);

impl Exacts {
    pub(super) fn from_node(node: Node) -> Self {
        Self(node)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Adds the digits at `pointer`.
    pub fn insert(&mut self, pointer: &str, text: String) {
        let mut node = &mut self.0;
        for part in pointer.split('/').skip(1) {
            node = node.children.entry(part.to_string()).or_default();
        }
        node.text = Some(text);
    }

    /// The same set for a document that holds this one at `prefix`.
    pub fn under(self, prefix: &str) -> Self {
        let mut node = self.0;
        for part in prefix
            .split('/')
            .skip(1)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
        {
            let mut parent = Node::default();
            parent.children.insert(part.to_string(), node);
            node = parent;
        }
        Self(node)
    }

    /// Adds another set that sits at `prefix` of this one's document.
    pub fn attach(&mut self, prefix: &str, other: Exacts) {
        if !other.is_empty() {
            self.0.merge(other.under(prefix).0);
        }
    }

    /// Keeps the entries whose position still holds a number in `within`.
    pub fn retain_within(&mut self, within: &Value) {
        self.0.prune(within);
    }

    /// The digits of the object's own members, by key.
    pub fn top_level(&self) -> HashMap<String, String> {
        self.0
            .children
            .iter()
            .filter_map(|(key, child)| Some((unsegment(key), child.text.clone()?)))
            .collect()
    }
}

impl From<Option<Exact>> for Exacts {
    fn from(exact: Option<Exact>) -> Self {
        let mut set = Self::default();
        if let Some(exact) = exact {
            set.insert(&exact.pointer, exact.text);
        }
        set
    }
}

/// Where a walk of a document stands: the node of the set at each depth, or `None` once the
/// walk has left every listed path (no segment is built from then on).
pub(super) struct Place<'a> {
    stack: Vec<Option<&'a Node>>,
}

impl<'a> Place<'a> {
    pub(super) fn new(exact: &'a Exacts) -> Self {
        Self {
            stack: vec![(!exact.is_empty()).then_some(&exact.0)],
        }
    }

    fn here(&self) -> Option<&'a Node> {
        self.stack.last().copied().flatten()
    }

    /// The digits to write for the value at this place, if it is one asked for.
    pub(super) fn exact_here(&self) -> Option<&'a str> {
        self.here()?.text.as_deref()
    }

    /// Steps into a member. The segment is built only while a listed path is being followed.
    pub(super) fn enter(&mut self, segment: impl FnOnce() -> String) -> usize {
        let mark = self.stack.len();
        let next = self.here().and_then(|node| node.children.get(&segment()));
        self.stack.push(next);
        mark
    }

    pub(super) fn leave(&mut self, mark: usize) {
        self.stack.truncate(mark);
    }
}
