//! Indexed first-seen denial storage with bounded per-line duplicate work.
use super::bounded::{ID_BYTES, size};
use serde_json::Value;
use std::collections::BTreeMap;

const MAX: usize = 256;
const BYTES: usize = 512 * 1024;
const LINE_WORK: usize = 1024 * 1024;
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Tool(String),
    Json(String),
}
impl Key {
    fn bytes(&self) -> usize {
        match self {
            Self::Tool(s) | Self::Json(s) => s.len(),
        }
    }
}
type Fields<'a> = BTreeMap<String, &'a Value>;
type Change<'a> = (usize, Option<Fields<'a>>, &'a Value);
struct Entry {
    value: Value,
    encoded: String,
    cost: usize,
}
#[derive(Default)]
pub(super) struct Denials {
    base: Vec<Entry>,
    index: BTreeMap<Key, usize>,
    replacements: BTreeMap<usize, Entry>,
    added: Vec<Entry>,
    added_index: BTreeMap<Key, usize>,
    bytes: usize,
    committed_bytes: usize,
    work: usize,
    pub(super) overflow: bool,
    committed_overflow: bool,
}
impl Denials {
    pub(super) fn commit(&mut self) {
        for (at, entry) in std::mem::take(&mut self.replacements) {
            self.base[at] = entry;
        }
        self.base.append(&mut self.added);
        self.index.append(&mut self.added_index);
        self.committed_bytes = self.bytes;
        self.committed_overflow = self.overflow;
        self.work = 0;
    }
    pub(super) fn rollback(&mut self) {
        self.replacements.clear();
        self.added.clear();
        self.added_index.clear();
        self.bytes = self.committed_bytes;
        self.overflow = self.committed_overflow;
        self.work = 0;
    }
    fn at(&self, at: usize) -> &Entry {
        if at >= self.base.len() {
            &self.added[at - self.base.len()]
        } else {
            self.replacements.get(&at).unwrap_or(&self.base[at])
        }
    }
    fn position(&self, key: &Key) -> Option<usize> {
        self.added_index
            .get(key)
            .or_else(|| self.index.get(key))
            .copied()
    }
    pub(super) fn values(&self) -> impl Iterator<Item = &Value> {
        (0..self.base.len() + self.added.len()).map(|i| &self.at(i).value)
    }
    pub(super) fn records(&self) -> Vec<hf_domain::stream_observation::Denial> {
        (0..self.base.len() + self.added.len())
            .map(|i| {
                let entry = self.at(i);
                hf_domain::stream_observation::Denial {
                    tool_use_id: entry.value["tool_use_id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned),
                    body: hf_domain::stream_observation::JsonText(entry.encoded.clone()),
                }
            })
            .collect()
    }
    pub(super) fn accepts_work(&mut self) -> bool {
        if self.work >= LINE_WORK {
            self.overflow = true;
            return false;
        }
        true
    }
    /// Coalesce duplicate fields before constructing or serializing their replacement body.
    pub(super) fn admit(&mut self, entries: &[Value]) -> Vec<String> {
        if !entries.is_empty() && !self.accepts_work() {
            return Vec::new();
        }
        let mut changes: BTreeMap<Key, Change<'_>> = BTreeMap::new();
        for (order, entry) in entries.iter().enumerate() {
            let Some(bytes) = size(entry, LINE_WORK.saturating_sub(self.work)) else {
                self.overflow = true;
                self.work = LINE_WORK;
                break;
            };
            self.work += bytes;
            let key = match entry["tool_use_id"].as_str().filter(|s| !s.is_empty()) {
                Some(id) if entry.is_object() && id.len() <= ID_BYTES => Key::Tool(id.to_owned()),
                Some(_) if entry.is_object() => {
                    self.overflow = true;
                    continue;
                }
                _ => Key::Json(serde_json::to_string(entry).unwrap_or_default()),
            };
            let change = changes
                .entry(key)
                .or_insert_with(|| (order, entry.as_object().map(|_| BTreeMap::new()), entry));
            if let (Some(fields), Some(add)) = (&mut change.1, entry.as_object()) {
                fields.extend(add.iter().map(|(k, v)| (k.clone(), v)));
            }
        }
        let mut changes: Vec<_> = changes.into_iter().collect();
        changes.sort_by_key(|(_, (order, _, _))| *order);
        let mut admitted = Vec::new();
        for (key, (_, fields, raw)) in changes {
            if self.replace(key.clone(), fields, raw)
                && let Key::Tool(id) = key
            {
                admitted.push(id);
            }
        }
        admitted
    }
    fn replace(&mut self, key: Key, fields: Option<BTreeMap<String, &Value>>, raw: &Value) -> bool {
        let at = self.position(&key);
        if at.is_none() && self.base.len() + self.added.len() >= MAX {
            self.overflow = true;
            return false;
        }
        // Replacement copying/serialization is work as well as processing the new fields.
        let prior_work = at.map_or(0, |i| self.at(i).encoded.len() * 2);
        if prior_work > LINE_WORK.saturating_sub(self.work) {
            self.overflow = true;
            self.work = LINE_WORK;
            return false;
        }
        self.work += prior_work;
        let value = match fields {
            Some(fields) => {
                let mut merged = at
                    .and_then(|i| self.at(i).value.as_object())
                    .cloned()
                    .unwrap_or_default();
                merged.extend(fields.into_iter().map(|(k, v)| (k, v.clone())));
                Value::Object(merged)
            }
            None => raw.clone(),
        };
        let Some(size) = size(&value, BYTES) else {
            self.overflow = true;
            return false;
        };
        // Account for the parsed body, cached record and persistent typed key (including map keys).
        let cost = size * 2 + key.bytes() * 2 + 128;
        let bytes = self.bytes - at.map_or(0, |i| self.at(i).cost) + cost;
        if bytes > BYTES {
            self.overflow = true;
            return false;
        }
        let entry = Entry {
            encoded: serde_json::to_string(&value).unwrap_or_default(),
            value,
            cost,
        };
        self.bytes = bytes;
        match at {
            Some(i) if i < self.base.len() => {
                self.replacements.insert(i, entry);
            }
            Some(i) => self.added[i - self.base.len()] = entry,
            None => {
                self.added_index
                    .insert(key, self.base.len() + self.added.len());
                self.added.push(entry);
            }
        }
        true
    }
}
