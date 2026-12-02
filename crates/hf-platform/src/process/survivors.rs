//! Reporting-only sampled ancestry. Missing candidates never prove an empty tree.
use super::{PsProcessView, RetainedOwnedChild, observed_executable_path};
use hf_domain::process::{ProcessExit, ProcessIdentity};
pub use hf_domain::survivor::{SurvivorAttribution, SurvivorSample};
use libproc::{bsd_info::BSDInfo, proc_pid::pidinfo};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    process::Child,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use sysctl::{Ctl, Sysctl};

const MAX_CHAIN: usize = 8;
const MAX_ITEMS: usize = 32;
const MAX_NODES: usize = 33;
const MAX_CANDIDATES: usize = 256;

/// One bounded observation, with stable boot bookends and no presence signalling.
/// OS calls are synchronous; the deadline is checked around each call.
pub fn sample_survivor(pid: u32, deadline: Instant) -> Option<SurvivorSample> {
    let native = i32::try_from(pid).ok().filter(|pid| *pid > 1)?;
    timely(deadline)?;
    let before = Ctl::new("kern.bootsessionuuid").ok()?.value_string().ok()?;
    timely(deadline)?;
    let info = pidinfo::<BSDInfo>(native, 0).ok()?;
    let at = epoch_micros()?;
    timely(deadline)?;
    let after = Ctl::new("kern.bootsessionuuid").ok()?.value_string().ok()?;
    timely(deadline)?;
    if before != after || info.pbi_pid != pid || !(1..=5).contains(&info.pbi_status) {
        return None;
    }
    if info.pbi_ppid == 0 || info.pbi_ppid > i32::MAX as u32 {
        return None;
    }
    Some(SurvivorSample {
        identity: ProcessIdentity::new(pid, info.pbi_start_tvsec, info.pbi_start_tvusec, before)
            .ok()?,
        ppid: info.pbi_ppid,
        zombie: info.pbi_status == 5,
        at,
    })
}

/// Owns at most one discovery helper until it is reaped. A pending helper prevents
/// subsequent launches, including when its termination request failed.
#[derive(Debug, Default)]
pub struct SurvivorDiscovery {
    pending: Option<Child>,
}

/// One discovery result. The two flags are coverage reasons, never completeness claims.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Discovery {
    pub items: Vec<SurvivorAttribution>,
    /// A collection limit (items, candidates, ancestry nodes or chain depth) was reached.
    pub truncated: bool,
    /// The deadline expired, the table helper was unavailable or its output was unusable.
    pub incomplete: bool,
}

impl SurvivorDiscovery {
    /// The only discovery entry. It refuses, without any OS call, once the owned child
    /// has exited or was reaped: macOS reparents its descendants to launchd at exit, so
    /// ancestry from the original child is unavailable from that point on.
    pub fn discover_live(
        &mut self,
        child: &mut RetainedOwnedChild,
        deadline: Instant,
    ) -> io::Result<Option<Discovery>> {
        if child.try_wait()? != ProcessExit::Unobserved {
            return Ok(None);
        }
        let Some(root) = child.registered_identity().cloned() else {
            return Ok(None);
        };
        Ok(Some(self.discover(&root, deadline)))
    }

    /// Discovers a bounded subset from the ancestry of a live `root`. Empty output means
    /// unknown coverage, never absence. Table rows only select candidates; live samples
    /// qualify every edge independently. The caller must not discover once `root` has
    /// exited: macOS reparents its descendants at exit, so no ancestry reaches it.
    fn discover(&mut self, root: &ProcessIdentity, deadline: Instant) -> Discovery {
        let (rows, exhausted) =
            PsProcessView::system().discovery_table(deadline, &mut self.pending);
        let mut found = Discovery {
            incomplete: exhausted,
            ..Discovery::default()
        };
        let Some(rows) = rows else {
            found.incomplete = true;
            return found;
        };
        let mut table = BTreeMap::new();
        for (pid, ppid) in rows {
            if timely(deadline).is_none() || table.insert(pid, ppid).is_some() {
                found.incomplete = true;
                return found;
            }
        }
        let mut retained = Vec::new();
        let mut first_pass = BTreeMap::new();
        let mut attempted = 0;
        for &pid in table.keys() {
            if timely(deadline).is_none() {
                found.incomplete = true;
                break;
            }
            if !discovery_reaches(pid, root.pid(), &table) {
                continue;
            }
            if retained.len() == MAX_ITEMS {
                // A further qualifying descendant exists beyond the retained ones.
                found.truncated = true;
                break;
            }
            if attempted == MAX_CANDIDATES {
                found.truncated = true;
                break;
            }
            attempted += 1;
            let mut candidate_pass = first_pass.clone();
            if let Some(item) = prepare(pid, root, deadline, &mut candidate_pass, &mut found) {
                first_pass = candidate_pass;
                retained.push(item);
            }
        }
        let second_pass: BTreeMap<_, _> = first_pass
            .keys()
            .filter_map(|&pid| sample_survivor(pid, deadline).map(|sample| (pid, sample)))
            .collect();
        found.incomplete |= timely(deadline).is_none();
        found.items = retained
            .into_iter()
            .filter_map(|item| confirm(item, &second_pass))
            .collect();
        found
    }
}

fn discovery_reaches(pid: u32, root: u32, table: &BTreeMap<u32, u32>) -> bool {
    let mut seen = BTreeSet::new();
    let mut current = pid;
    for depth in 0..MAX_CHAIN {
        if !seen.insert(current) {
            return false;
        }
        if current == root {
            return depth > 0;
        }
        let Some(&parent) = table.get(&current) else {
            return false;
        };
        current = parent;
    }
    false
}

fn prepare(
    pid: u32,
    root: &ProcessIdentity,
    deadline: Instant,
    first_pass: &mut BTreeMap<u32, SurvivorSample>,
    found: &mut Discovery,
) -> Option<SurvivorAttribution> {
    let before = chain(pid, root, deadline, first_pass, found)?;
    let leaf = &before.first()?.identity;
    let path = observed_executable_path(leaf, deadline).ok()?;
    let name = path.file_name()?.to_str()?.to_owned();
    if name.is_empty() || name.len() > 64 {
        return None;
    }
    Some(SurvivorAttribution {
        name,
        before,
        after: Vec::new(),
    })
}

fn confirm(
    mut item: SurvivorAttribution,
    second_pass: &BTreeMap<u32, SurvivorSample>,
) -> Option<SurvivorAttribution> {
    for (index, first) in item.before.iter().enumerate() {
        let second = second_pass.get(&first.identity.pid())?;
        if first.identity != second.identity || second.zombie {
            return None;
        }
        // The root's own parent lies outside the attributed chain.
        if index + 1 < item.before.len() && first.ppid != second.ppid {
            return None;
        }
        item.after.push(second.clone());
    }
    let last_before = item.before.iter().map(|sample| sample.at).max()?;
    let first_after = item.after.iter().map(|sample| sample.at).min()?;
    (last_before < first_after).then_some(item)
}

fn chain(
    pid: u32,
    root: &ProcessIdentity,
    deadline: Instant,
    pass: &mut BTreeMap<u32, SurvivorSample>,
    found: &mut Discovery,
) -> Option<Vec<SurvivorSample>> {
    let mut samples: Vec<SurvivorSample> = Vec::new();
    let mut current = pid;
    for _ in 0..MAX_CHAIN {
        if samples
            .iter()
            .any(|sample| sample.identity.pid() == current)
        {
            return None;
        }
        if timely(deadline).is_none() {
            found.incomplete = true;
            return None;
        }
        let sample = if let Some(sample) = pass.get(&current) {
            sample.clone()
        } else {
            if pass.len() == MAX_NODES {
                found.truncated = true;
                return None;
            }
            let sample = sample_survivor(current, deadline)?;
            pass.insert(current, sample.clone());
            sample
        };
        if sample.zombie || sample.identity.boot_uuid() != root.boot_uuid() {
            return None;
        }
        current = sample.ppid;
        let reached = sample.identity == *root;
        samples.push(sample);
        if reached {
            return (samples.len() >= 2).then_some(samples);
        }
    }
    found.truncated = true;
    None
}

fn timely(deadline: Instant) -> Option<()> {
    (Instant::now() < deadline).then_some(())
}

fn epoch_micros() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_micros()
        .try_into()
        .ok()
}
