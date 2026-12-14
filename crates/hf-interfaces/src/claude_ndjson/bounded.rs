//! Bounded retained JSON and transactional evidence maps.
use serde_json::Value;
use std::{
    collections::BTreeMap,
    io::{self, Write},
};

pub(super) const ID_BYTES: usize = 4096;
pub(super) fn head(text: &str, bytes: usize) -> &str {
    let mut end = text.len().min(bytes);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}
struct Counter {
    bytes: usize,
    limit: usize,
}
impl Write for Counter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit.saturating_sub(self.bytes) {
            return Err(io::Error::other("retained JSON limit"));
        }
        self.bytes += bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
pub(super) fn size(value: &Value, limit: usize) -> Option<usize> {
    let mut count = Counter { bytes: 0, limit };
    serde_json::to_writer(&mut count, value).ok()?;
    Some(count.bytes)
}
#[derive(Default)]
pub(super) struct EvidenceMap<V> {
    base: BTreeMap<String, (V, usize)>,
    updates: BTreeMap<String, Option<(V, usize)>>,
    bytes: usize,
    count: usize,
    committed_bytes: usize,
}
impl<V> EvidenceMap<V> {
    pub(super) fn get(&self, key: &str) -> Option<&V> {
        match self.updates.get(key) {
            Some(value) => value.as_ref().map(|(v, _)| v),
            None => self.base.get(key).map(|(v, _)| v),
        }
    }
    fn entry(&self, key: &str) -> Option<&(V, usize)> {
        self.updates
            .get(key)
            .map_or_else(|| self.base.get(key), Option::as_ref)
    }
    pub(super) fn insert(
        &mut self,
        key: &str,
        value: V,
        payload: usize,
        max_count: usize,
        max_bytes: usize,
    ) -> bool {
        if key.len() > ID_BYTES {
            return false;
        }
        let cost = key.len() * 2 + payload + 64;
        let prior = self.entry(key).map(|(_, n)| *n);
        let bytes = self.bytes - prior.unwrap_or(0) + cost;
        if bytes > max_bytes || (prior.is_none() && self.count == max_count) {
            self.invalidate(key);
            return false;
        }
        self.count += usize::from(prior.is_none());
        self.bytes = bytes;
        self.updates.insert(key.to_owned(), Some((value, cost)));
        true
    }
    pub(super) fn invalidate(&mut self, key: &str) {
        if let Some((_, cost)) = self.entry(key) {
            self.bytes -= *cost;
            self.count -= 1;
            // Keep no tombstone for a value introduced only on this line.
            if self.base.contains_key(key) {
                self.updates.insert(key.to_owned(), None);
            } else {
                self.updates.remove(key);
            }
        }
    }
    pub(super) fn commit(&mut self) {
        for (key, value) in std::mem::take(&mut self.updates) {
            if let Some(value) = value {
                self.base.insert(key, value);
            } else {
                self.base.remove(&key);
            }
        }
        self.committed_bytes = self.bytes;
    }
    pub(super) fn rollback(&mut self) {
        self.updates.clear();
        self.bytes = self.committed_bytes;
        self.count = self.base.len();
    }
    pub(super) fn iter(&self) -> impl Iterator<Item = (&String, &V)> {
        self.base
            .iter()
            .filter(|(k, _)| !self.updates.contains_key(*k))
            .map(|(k, (v, _))| (k, v))
            .chain(
                self.updates
                    .iter()
                    .filter_map(|(k, v)| v.as_ref().map(|(v, _)| (k, v))),
            )
    }
}
