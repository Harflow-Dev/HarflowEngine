//! The engine-private evidence archive. Version 1 carried items and one truncation flag;
//! version 2 adds the collection reasons and the owner's final-scan marker. Both decode,
//! every write is version 2, and decoding accepts only the canonical encoding.
use super::chain::{identity, read_identity, read_sample, sample, valid_chain};
use hf_domain::{
    process::ProcessIdentity,
    survivor::{CoverageReason, FinalScan, SurvivorAttribution},
};
use serde_json::{Value, json};

pub const ARCHIVE_LIMIT: usize = 16_000;
/// Bytes of the limit that item admission never uses, so the final marker and the
/// reasons always fit an archive that was filled by admission.
const HEADROOM: usize = 256;
const MAX_ITEMS: usize = 32;
const MAX_NODES: usize = 33;

/// Collection limits observed by one discovery, as archive reasons.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Coverage {
    pub truncated: bool,
    pub incomplete: bool,
}

pub(super) struct Archive {
    pub root: ProcessIdentity,
    pub generation: String,
    pub items: Vec<SurvivorAttribution>,
    pub truncated: bool,
    pub incomplete: bool,
    pub final_scan: Option<FinalScan>,
}

impl Archive {
    fn empty(root: &ProcessIdentity, generation: &str) -> Self {
        Self {
            root: root.clone(),
            generation: generation.into(),
            items: Vec::new(),
            truncated: false,
            incomplete: false,
            final_scan: None,
        }
    }

    fn reasons(&self) -> Vec<&'static str> {
        let mut reasons = Vec::new();
        if self.incomplete {
            reasons.push(CoverageReason::CollectionIncomplete.code());
        }
        if self.truncated {
            reasons.push(CoverageReason::CollectionTruncated.code());
        }
        reasons
    }

    /// The latest observation stamp of any recorded node; samples use their time as sequence.
    pub(super) fn last_stamp(&self) -> u64 {
        let nodes = self
            .items
            .iter()
            .flat_map(|item| item.before.iter().chain(&item.after));
        nodes.map(|node| node.at).max().unwrap_or(0)
    }

    fn encode(&self, version: u8) -> Option<Vec<u8>> {
        let rows: Vec<_> = self
            .items
            .iter()
            .map(|item| {
                let chain: Vec<_> = item
                    .before
                    .iter()
                    .zip(&item.after)
                    .map(|(b, a)| json!({"before":sample(b, b.at),"after":sample(a, a.at)}))
                    .collect();
                json!({"name":item.name,"chain":chain})
            })
            .collect();
        let root = identity(&self.root);
        let value = if version == 1 {
            json!({"v":1,"root":root,"generation":self.generation,"rows":rows,
                   "truncated":self.truncated})
        } else {
            let final_scan = self
                .final_scan
                .map(|f| json!({"at":f.at,"sequence":f.sequence}));
            json!({"v":2,"root":root,"generation":self.generation,"rows":rows,
                   "reasons":self.reasons(),"final_scan":final_scan})
        };
        let bytes = serde_json::to_vec(&value).ok()?;
        (bytes.len() <= ARCHIVE_LIMIT).then_some(bytes)
    }

    fn final_scan_ordered(&self) -> bool {
        let last = self.last_stamp();
        self.final_scan
            .is_none_or(|f| f.at >= 1 && f.sequence > last && f.at >= last)
    }
}

fn read_flags(value: &Value, version: u8) -> Option<(bool, bool, Option<FinalScan>)> {
    if version == 1 {
        return Some((value["truncated"].as_bool()?, false, None));
    }
    let mut incomplete = false;
    let mut truncated = false;
    for reason in value["reasons"].as_array()? {
        match CoverageReason::from_code(reason.as_str()?)? {
            CoverageReason::CollectionIncomplete => incomplete = true,
            CoverageReason::CollectionTruncated => truncated = true,
            _ => return None,
        }
    }
    let final_scan = match &value["final_scan"] {
        Value::Null => None,
        mark => Some(FinalScan {
            at: mark["at"].as_u64()?,
            sequence: mark["sequence"].as_u64()?,
        }),
    };
    Some((truncated, incomplete, final_scan))
}

pub(super) fn decode(bytes: &[u8]) -> Option<Archive> {
    if bytes.len() > ARCHIVE_LIMIT {
        return None;
    }
    let value: Value = serde_json::from_slice(bytes).ok()?;
    let version = u8::try_from(value["v"].as_u64()?)
        .ok()
        .filter(|v| (1..=2).contains(v))?;
    let root = read_identity(&value["root"])?;
    let generation = value["generation"].as_str()?;
    if generation.len() != 32
        || !generation
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    let (truncated, incomplete, final_scan) = read_flags(&value, version)?;
    let rows = value["rows"].as_array()?;
    if rows.len() > MAX_ITEMS {
        return None;
    }
    let mut archive = Archive::empty(&root, generation);
    archive.truncated = truncated;
    archive.incomplete = incomplete;
    archive.final_scan = final_scan;
    let mut nodes = 0;
    for row in rows {
        let chain = row["chain"].as_array()?;
        nodes += chain.len();
        if nodes > MAX_NODES {
            return None;
        }
        let read = |key: &str| {
            chain
                .iter()
                .map(|node| read_sample(&node[key]))
                .collect::<Option<Vec<_>>>()
        };
        let item = SurvivorAttribution {
            name: row["name"].as_str()?.into(),
            before: read("before")?,
            after: read("after")?,
        };
        if !valid_chain(&item, &root)
            || archive
                .items
                .iter()
                .any(|old| old.before[0].identity == item.before[0].identity)
        {
            return None;
        }
        archive.items.push(item);
    }
    (archive.final_scan_ordered() && archive.encode(version)?.as_slice() == bytes)
        .then_some(archive)
}

pub fn archive_matches(bytes: &[u8], root: &ProcessIdentity, generation: &str) -> bool {
    decode(bytes).is_some_and(|a| &a.root == root && a.generation == generation)
}

fn load(previous: Option<&[u8]>, root: &ProcessIdentity, generation: &str) -> Option<Archive> {
    match previous {
        Some(bytes) => {
            let archive = decode(bytes)?;
            (&archive.root == root && archive.generation == generation).then_some(archive)
        }
        None => Some(Archive::empty(root, generation)),
    }
}

fn finish(archive: &Archive, previous: Option<&[u8]>) -> Option<Vec<u8>> {
    let bytes = archive.encode(2)?;
    if !archive_matches(&bytes, &archive.root, &archive.generation) {
        return None;
    }
    (previous != Some(bytes.as_slice())).then_some(bytes)
}

/// Keep earlier positive evidence even when the original process has reparented.
pub fn extend_archive(
    previous: Option<&[u8]>,
    root: &ProcessIdentity,
    generation: &str,
    fresh: Vec<SurvivorAttribution>,
) -> Option<Vec<u8>> {
    extend_archive_with(previous, root, generation, fresh, Coverage::default())
}

/// As `extend_archive`, also recording the collection limits one discovery observed.
/// `None` when nothing changed, the previous archive is not for this root and generation,
/// or the previous archive already carries the final-scan marker.
pub fn extend_archive_with(
    previous: Option<&[u8]>,
    root: &ProcessIdentity,
    generation: &str,
    fresh: Vec<SurvivorAttribution>,
    coverage: Coverage,
) -> Option<Vec<u8>> {
    let mut archive = load(previous, root, generation)?;
    if archive.final_scan.is_some() {
        return None;
    }
    archive.truncated |= coverage.truncated;
    archive.incomplete |= coverage.incomplete;
    let mut nodes: usize = archive.items.iter().map(|item| item.before.len()).sum();
    for item in fresh {
        if !valid_chain(&item, root)
            || archive
                .items
                .iter()
                .any(|old| old.before[0].identity == item.before[0].identity)
        {
            continue;
        }
        if archive.items.len() == MAX_ITEMS || nodes + item.before.len() > MAX_NODES {
            archive.truncated = true;
            continue;
        }
        nodes += item.before.len();
        archive.items.push(item);
        if archive
            .encode(2)
            .is_none_or(|bytes| bytes.len() > ARCHIVE_LIMIT - HEADROOM)
        {
            archive.items.pop();
            archive.truncated = true;
            break;
        }
    }
    finish(&archive, previous)
}

/// Records that the owner saw the original child exit. The marker attributes no process:
/// its sequence is strictly after every recorded observation and its time is not earlier
/// (clamped against a regressed clock). Creates a zero-item archive when none exists.
/// `None` when a marker already exists, the previous archive does not belong to this root
/// and generation, or the result would not validate.
pub fn record_final_scan(
    previous: Option<&[u8]>,
    root: &ProcessIdentity,
    generation: &str,
    now_micros: u64,
) -> Option<Vec<u8>> {
    let mut archive = load(previous, root, generation)?;
    if archive.final_scan.is_some() {
        return None;
    }
    let last = archive.last_stamp();
    archive.final_scan = Some(FinalScan {
        at: now_micros.max(last).max(1),
        sequence: now_micros.max(last.saturating_add(1)),
    });
    finish(&archive, previous)
}
