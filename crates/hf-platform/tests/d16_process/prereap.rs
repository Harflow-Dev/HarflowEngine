//! Read-only original-role checkpoint; never supplies signal authority.
use hf_application::process::IdentityPort;
use hf_domain::process::ProcessIdentity;
use hf_platform::process::{MacIdentity, current_parent_identity};
use libproc::{bsd_info::BSDInfo, proc_pid::pidinfo};
use std::time::{Duration, Instant};
use sysctl::{Ctl, Sysctl};

#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub pid: u32,
    pub sec: u64,
    pub micros: u64,
    pub uid: u32,
    pub parent: u32,
    pub status: u32,
}
fn normalized(expected: &ProcessIdentity, boot: Option<&str>) -> Option<String> {
    ProcessIdentity::new(
        expected.pid(),
        expected.start_seconds(),
        expected.start_microseconds(),
        boot?.to_owned(),
    )
    .ok()
    .map(|id| id.boot_uuid().to_owned())
}
#[allow(clippy::too_many_arguments)]
pub fn classify(
    expected: &ProcessIdentity,
    parent: u32,
    before_boot: Option<&str>,
    after_boot: Option<&str>,
    parent_before: bool,
    parent_after: bool,
    first: Option<Sample>,
    second: Option<Sample>,
    timely: bool,
) -> &'static str {
    if !timely {
        return "unknown deadline";
    }
    let before = normalized(expected, before_boot);
    let after = normalized(expected, after_boot);
    if before.as_deref() != Some(expected.boot_uuid()) || before != after {
        return "unknown boot";
    }
    if parent <= 1 || !parent_before || !parent_after {
        return "unknown parent";
    }
    for sample in [first, second].into_iter().flatten() {
        if sample.pid != expected.pid()
            || sample.sec != expected.start_seconds()
            || sample.micros != expected.start_microseconds()
            || sample.uid != 503
        {
            return "unknown identity";
        }
        if sample.parent != parent {
            return "unknown parent";
        }
        if !(1..=5).contains(&sample.status) {
            return "unknown status";
        }
    }
    match (first, second) {
        (Some(a), Some(b)) if a.status == 5 && b.status == 5 => "exited zombie",
        (Some(a), Some(b)) if a.status == 5 && b.status != 5 => "unknown status",
        (Some(a), Some(b)) if a.status != 5 && b.status == 5 => "pending transition",
        (Some(a), Some(b)) if a.status != 5 && b.status != 5 => "pending live",
        (Some(_), Some(_)) => "unknown status",
        _ => "pending bsdinfo-unavailable",
    }
}
fn boot() -> Option<String> {
    Ctl::new("kern.bootsessionuuid").ok()?.value_string().ok()
}
fn read(pid: u32) -> Option<Sample> {
    let native = i32::try_from(pid).ok().filter(|pid| *pid > 1)?;
    let info = pidinfo::<BSDInfo>(native, 1).ok()?;
    Some(Sample {
        pid: info.pbi_pid,
        sec: info.pbi_start_tvsec,
        micros: info.pbi_start_tvusec,
        uid: info.pbi_uid,
        parent: info.pbi_ppid,
        status: info.pbi_status,
    })
}
fn parent_matches(identity: Option<&ProcessIdentity>, controller: bool) -> bool {
    let Some(identity) = identity else {
        return false;
    };
    let Some(sample) = read(identity.pid()) else {
        return false;
    };
    let exact_live = sample.pid == identity.pid()
        && sample.sec == identity.start_seconds()
        && sample.micros == identity.start_microseconds()
        && sample.uid == 503
        && (1..=4).contains(&sample.status);
    exact_live
        && if controller {
            current_parent_identity().as_ref() == Some(identity)
        } else {
            MacIdentity.identity(identity.pid()).as_ref() == Some(identity)
        }
}
pub fn probe(
    expected: &ProcessIdentity,
    parent: u32,
    parent_identity: Option<&ProcessIdentity>,
    controller: bool,
) -> &'static str {
    let deadline = Instant::now() + Duration::from_secs(1);
    let before = boot();
    if Instant::now() >= deadline {
        return "unknown deadline";
    }
    if normalized(expected, before.as_deref()).as_deref() != Some(expected.boot_uuid()) {
        return "unknown boot";
    }
    let parent_before = parent_identity.is_some_and(|id| id.pid() == parent)
        && parent_matches(parent_identity, controller);
    if Instant::now() >= deadline {
        return "unknown deadline";
    }
    if !parent_before {
        return "unknown parent";
    }
    let first = (Instant::now() < deadline)
        .then(|| read(expected.pid()))
        .flatten();
    if Instant::now() >= deadline {
        return "unknown deadline";
    }
    let second = (Instant::now() < deadline)
        .then(|| read(expected.pid()))
        .flatten();
    if Instant::now() >= deadline {
        return "unknown deadline";
    }
    let parent_after = parent_matches(parent_identity, controller);
    if Instant::now() >= deadline {
        return "unknown deadline";
    }
    let after = boot();
    classify(
        expected,
        parent,
        before.as_deref(),
        after.as_deref(),
        parent_before,
        parent_after,
        first,
        second,
        Instant::now() < deadline,
    )
}
