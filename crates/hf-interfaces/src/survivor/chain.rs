//! JSON forms of sampled process identities and the chain rules every archive item obeys.
use hf_domain::{
    process::ProcessIdentity,
    survivor::{SurvivorAttribution, SurvivorSample},
};
use serde_json::{Value, json};

pub(super) fn identity(value: &ProcessIdentity) -> Value {
    json!({"pid":value.pid(),"start_seconds":value.start_seconds(),
           "start_microseconds":value.start_microseconds(),"boot_uuid":value.boot_uuid()})
}

pub(super) fn read_identity(value: &Value) -> Option<ProcessIdentity> {
    ProcessIdentity::new(
        u32::try_from(value["pid"].as_u64()?).ok()?,
        value["start_seconds"].as_u64()?,
        value["start_microseconds"].as_u64()?,
        value["boot_uuid"].as_str()?.into(),
    )
    .ok()
}

pub(super) fn sample(value: &SurvivorSample, sequence: u64) -> Value {
    json!({"identity":identity(&value.identity),"ppid":value.ppid,
           "zombie":value.zombie,"at":value.at,"sequence":sequence})
}

pub(super) fn read_sample(value: &Value) -> Option<SurvivorSample> {
    Some(SurvivorSample {
        identity: read_identity(&value["identity"])?,
        ppid: u32::try_from(value["ppid"].as_u64()?).ok()?,
        zombie: value["zombie"].as_bool()?,
        at: value["at"].as_u64()?,
    })
}

pub(super) fn valid_chain(item: &SurvivorAttribution, root: &ProcessIdentity) -> bool {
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
