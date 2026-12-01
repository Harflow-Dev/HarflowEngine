//! Private attribution archive and reporting-only status projection.
use hf_domain::{
    process::ProcessIdentity,
    survivor::{SurvivorAttribution, SurvivorSample},
};
use serde_json::{Value, json};

pub type Report = Value;

pub const ARCHIVE_LIMIT: usize = 16_000;
const MAX_ITEMS: usize = 32;
const MAX_NODES: usize = 33;

fn identity(value: &ProcessIdentity) -> Value {
    json!({"pid":value.pid(),"start_seconds":value.start_seconds(),
           "start_microseconds":value.start_microseconds(),"boot_uuid":value.boot_uuid()})
}

fn read_identity(value: &Value) -> Option<ProcessIdentity> {
    ProcessIdentity::new(
        u32::try_from(value["pid"].as_u64()?).ok()?,
        value["start_seconds"].as_u64()?,
        value["start_microseconds"].as_u64()?,
        value["boot_uuid"].as_str()?.into(),
    )
    .ok()
}

fn sample(value: &SurvivorSample, sequence: u64) -> Value {
    json!({"identity":identity(&value.identity),"ppid":value.ppid,
           "zombie":value.zombie,"at":value.at,"sequence":sequence})
}

fn read_sample(value: &Value) -> Option<SurvivorSample> {
    Some(SurvivorSample {
        identity: read_identity(&value["identity"])?,
        ppid: u32::try_from(value["ppid"].as_u64()?).ok()?,
        zombie: value["zombie"].as_bool()?,
        at: value["at"].as_u64()?,
    })
}

fn valid_chain(item: &SurvivorAttribution, root: &ProcessIdentity) -> bool {
    if item.name.is_empty()
        || item.name.len() > 64
        || item.name.chars().any(char::is_control)
        || !(2..=8).contains(&item.before.len())
        || item.before.len() != item.after.len()
        || item.before.last().map(|s| &s.identity) != Some(root)
    {
        return false;
    }
    for (index, (before, after)) in item.before.iter().zip(&item.after).enumerate() {
        if before.identity != after.identity
            || before.identity.boot_uuid() != root.boot_uuid()
            || before.zombie
            || after.zombie
            || before.at == 0
            || !(1..=i32::MAX as u32).contains(&before.ppid)
            || !(1..=i32::MAX as u32).contains(&after.ppid)
            || item.before.iter().any(|s| s.at > after.at)
            || item.before[..index]
                .iter()
                .any(|s| s.identity.pid() == before.identity.pid())
        {
            return false;
        }
        if let Some(parent) = item.before.get(index + 1)
            && (before.ppid != parent.identity.pid() || after.ppid != parent.identity.pid())
        {
            return false;
        }
    }
    true
}

fn encode(
    root: &ProcessIdentity,
    generation: &str,
    items: &[SurvivorAttribution],
    truncated: bool,
) -> Option<Vec<u8>> {
    let rows: Vec<_> = items
        .iter()
        .map(|item| {
            let chain: Vec<_> = item.before.iter().zip(&item.after).map(|(before, after)| {
            json!({"before":sample(before, before.at),"after":sample(after, after.at)})
        }).collect();
            json!({"name":item.name,"chain":chain})
        })
        .collect();
    let bytes = serde_json::to_vec(
        &json!({"v":1,"root":identity(root),"generation":generation,"rows":rows,"truncated":truncated}),
    )
    .ok()?;
    (bytes.len() <= ARCHIVE_LIMIT).then_some(bytes)
}

fn decode(bytes: &[u8]) -> Option<(ProcessIdentity, String, Vec<SurvivorAttribution>, bool)> {
    if bytes.len() > ARCHIVE_LIMIT {
        return None;
    }
    let value: Value = serde_json::from_slice(bytes).ok()?;
    let root = read_identity(&value["root"])?;
    let generation = value["generation"].as_str()?;
    if generation.len() != 32
        || !generation
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    let truncated = value["truncated"].as_bool()?;
    let rows = value["rows"].as_array()?;
    if rows.len() > MAX_ITEMS {
        return None;
    }
    let mut items: Vec<SurvivorAttribution> = Vec::new();
    let mut nodes = 0;
    for row in rows {
        let chain = row["chain"].as_array()?;
        nodes += chain.len();
        if nodes > MAX_NODES {
            return None;
        }
        let item = SurvivorAttribution {
            name: row["name"].as_str()?.into(),
            before: chain
                .iter()
                .map(|node| read_sample(&node["before"]))
                .collect::<Option<_>>()?,
            after: chain
                .iter()
                .map(|node| read_sample(&node["after"]))
                .collect::<Option<_>>()?,
        };
        if !valid_chain(&item, &root)
            || items
                .iter()
                .any(|old| old.before[0].identity == item.before[0].identity)
        {
            return None;
        }
        items.push(item);
    }
    (encode(&root, generation, &items, truncated)?.as_slice() == bytes)
        .then(|| (root, generation.into(), items, truncated))
}

pub fn archive_matches(bytes: &[u8], root: &ProcessIdentity, generation: &str) -> bool {
    decode(bytes).is_some_and(|(r, g, _, _)| &r == root && g == generation)
}

/// Keep earlier positive evidence even when the original process has reparented.
pub fn extend_archive(
    previous: Option<&[u8]>,
    root: &ProcessIdentity,
    generation: &str,
    fresh: Vec<SurvivorAttribution>,
) -> Option<Vec<u8>> {
    extend_archive_with_coverage(previous, root, generation, fresh, false)
}

pub fn extend_archive_with_coverage(
    previous: Option<&[u8]>,
    root: &ProcessIdentity,
    generation: &str,
    fresh: Vec<SurvivorAttribution>,
    mut truncated: bool,
) -> Option<Vec<u8>> {
    let mut items = match previous {
        Some(bytes) => {
            let (old_root, old_generation, items, old_truncated) = decode(bytes)?;
            truncated |= old_truncated;
            if &old_root != root || old_generation != generation {
                return None;
            }
            items
        }
        None => Vec::new(),
    };
    let mut nodes: usize = items.iter().map(|item| item.before.len()).sum();
    for item in fresh {
        if !valid_chain(&item, root)
            || items
                .iter()
                .any(|old| old.before[0].identity == item.before[0].identity)
        {
            continue;
        }
        if items.len() == MAX_ITEMS || nodes + item.before.len() > MAX_NODES {
            truncated = true;
            continue;
        }
        nodes += item.before.len();
        items.push(item);
        if encode(root, generation, &items, truncated).is_none() {
            items.pop();
            truncated = true;
            break;
        }
    }
    let bytes = encode(root, generation, &items, truncated)?;
    if !archive_matches(&bytes, root, generation) {
        return None;
    }
    (previous != Some(bytes.as_slice())).then_some(bytes)
}

/// The clock and samples are injected. Every successful refresh carries its own timestamp.
pub fn project(
    bytes: &[u8],
    mut observe: impl FnMut(u32) -> Option<SurvivorSample>,
    now: impl FnOnce() -> Option<u64>,
) -> Option<Value> {
    let (root, generation, items, mut truncated) = decode(bytes)?;
    let refreshed: Vec<_> = items
        .iter()
        .map(|item| observe(item.before[0].identity.pid()))
        .collect();
    let at = now()?;
    if at == 0 || items.iter().flat_map(|item| &item.after).any(|s| s.at > at) {
        return None;
    }
    let mut nodes = Vec::new();
    let mut rows = Vec::new();
    let mut candidates: Vec<_> = items.iter().zip(refreshed).collect();
    candidates.sort_by_key(|(item, sample)| {
        let leaf = &item.before[0].identity;
        !sample.as_ref().is_some_and(|s| {
            &s.identity == leaf
                && !s.zombie
                && s.at <= at
                && item.after.iter().all(|after| after.at <= s.at)
        })
    });
    for (item, observed) in candidates {
        let start = nodes.len();
        let leaf = &item.before[0].identity;
        let latest = item.after.iter().map(|s| s.at).max()?;
        nodes.extend(item.before.iter().zip(&item.after).map(|(before, after)| {
            json!({"before":sample(before,before.at),"after":sample(after,after.at)})
        }));
        let observed = observed.filter(|s| {
            s.at >= latest
                && s.at <= at
                && (1..=i32::MAX as u32).contains(&s.ppid)
                && s.identity.pid() == leaf.pid()
        });
        let state = match &observed {
            Some(s) if &s.identity == leaf && s.zombie => "dead",
            Some(s) if &s.identity == leaf => "alive",
            _ => "unknown",
        };
        rows.push(json!({"name":item.name,"identity":identity(leaf),"generation":generation,
            "chain":(start..nodes.len()).collect::<Vec<_>>(),"state":state,
            "refresh":{"at":observed.as_ref().map_or(at,|s|s.at),"sequence":at,"freshness":"current",
                       "result":if observed.is_some() {"observed"} else {"inaccessible"},
                       "observation":observed.as_ref().map(|s|sample(s,at))}}));
    }
    loop {
        let present = rows.iter().any(|row| row["state"] == "alive");
        let report = json!({"root":identity(&root),"generation":generation,"at":at,"sequence":at,
            "method":"sampled_ancestry","atomic":false,"inventory":if rows.is_empty() && !truncated {"unknown"} else {"partial"},
            "state":if present {"present"} else {"unknown"},"truncated":truncated,"nodes":nodes,"items":rows});
        if serde_json::to_vec(&report).ok()?.len() <= 24_000 {
            return Some(report);
        }
        let removed = rows.pop()?;
        nodes.truncate(usize::try_from(removed["chain"][0].as_u64()?).ok()?);
        truncated = true;
    }
}
