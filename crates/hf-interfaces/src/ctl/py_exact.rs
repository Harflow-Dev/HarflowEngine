//! Integers of any size written out of band. A document walker that is given an `Exacts` writes
//! (or counts) the stored digits at the listed JSON pointers instead of the value found there.
//! Only the code that owns a document builds one; nothing inside a document can ask for it.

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

/// A set of out-of-band integers, sorted and unique by pointer.
#[derive(Clone, Debug, Default)]
pub struct Exacts(Vec<Exact>);

impl Exacts {
    pub fn new(mut entries: Vec<Exact>) -> Self {
        entries.sort_by(|a, b| a.pointer.cmp(&b.pointer));
        entries.dedup_by(|later, earlier| later.pointer == earlier.pointer);
        Self(entries)
    }

    pub fn into_entries(self) -> Vec<Exact> {
        self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The same set for a document that holds this one at `prefix`.
    pub fn under(&self, prefix: &str) -> Self {
        Self(
            self.0
                .iter()
                .map(|exact| Exact {
                    pointer: format!("{prefix}{}", exact.pointer),
                    text: exact.text.clone(),
                })
                .collect(),
        )
    }

    fn find(&self, path: &str) -> Option<&str> {
        self.0
            .binary_search_by(|exact| exact.pointer.as_str().cmp(path))
            .ok()
            .map(|index| self.0[index].text.as_str())
    }
}

impl From<Option<Exact>> for Exacts {
    fn from(exact: Option<Exact>) -> Self {
        Self(exact.into_iter().collect())
    }
}

/// Where a walk of a document stands, kept only when an out-of-band integer was asked for.
pub(super) struct Place<'a> {
    exact: &'a Exacts,
    path: String,
}

impl<'a> Place<'a> {
    pub(super) fn new(exact: &'a Exacts) -> Self {
        Self {
            exact,
            path: String::new(),
        }
    }

    /// The digits to write for the value at this place, if it is one asked for.
    pub(super) fn exact_here(&self) -> Option<&'a str> {
        if self.exact.is_empty() {
            return None;
        }
        self.exact.find(&self.path)
    }

    /// Steps into a member. The segment is built only when an override is waiting.
    pub(super) fn enter(&mut self, segment: impl FnOnce() -> String) -> usize {
        let mark = self.path.len();
        if !self.exact.is_empty() {
            self.path.push('/');
            self.path.push_str(&segment());
        }
        mark
    }

    pub(super) fn leave(&mut self, mark: usize) {
        self.path.truncate(mark);
    }
}
