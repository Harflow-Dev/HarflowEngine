//! The write of `register-artifact`: the append in one transaction whose guard decides the
//! caller again from that transaction's own view, with every liveness probe bounded by the
//! request deadline. A refusal, a late probe or an unknown verdict commits nothing, and a
//! commit of unknown outcome is never replayed.
use super::artifact_register::{Callers, Host, chain, store_failure};
use hf_application::ctl::artifact_register::{self, DeadlineLiveness, Entry, RegisterFailure};
use hf_domain::ctl::history::ArtifactItem;
use hf_interfaces::artifact_codec::{ManifestItem, envelope_len, item_len};
use hf_platform::process::PsProcessView;
use hf_storage::{Limits, ManifestLengths, Registered, Registrant, Store, TaskSnapshot};
use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

const UNKNOWN: &str = "Artifact registration commit outcome is unknown. Retry the identical command while the task is still running: if the item was recorded, the identical registration returns it; changed arguments or a changed file register a new item.";

fn lengths(entry: &Entry<'_>) -> Result<ManifestLengths, RegisterFailure> {
    let item = &entry.item;
    let task = entry.task.as_str();
    let unavailable = || RegisterFailure::artifact("Artifact manifest is unavailable");
    let document = ManifestItem {
        task_id: task,
        artifact_id: &item.artifact_id,
        path: &item.path,
        kind: &item.kind,
        note: &item.note,
        registered_at: &item.registered_at,
        method: &item.method,
        device: item.registered.device,
        inode: item.registered.inode,
        size: item.registered.size,
        mtime_ns: i128::from(item.registered.mtime_ns),
        tool_use_id: None,
        plan_directory: None,
        workflow: None,
    };
    Ok(ManifestLengths {
        envelope: u64::try_from(envelope_len(task)).map_err(|_| unavailable())?,
        item: u64::try_from(item_len(&document).ok_or_else(unavailable)?)
            .map_err(|_| unavailable())?,
    })
}

fn storage_failure(error: hf_storage::Error) -> RegisterFailure {
    use hf_storage::Error;
    let artifact = RegisterFailure::artifact;
    match error {
        Error::CommitOutcomeUnknown => RegisterFailure::Unknown(UNKNOWN.to_owned()),
        Error::TaskFinished | Error::TaskMissing => artifact("Artifact owner is no longer running"),
        Error::LimitExceeded => artifact("Task artifact limit reached"),
        Error::ManifestFull => artifact("Task artifact manifest limit reached"),
        Error::Incompatible => artifact("Artifact manifest is unavailable"),
        other => store_failure(&other),
    }
}

pub(super) fn append(host: &Host<'_>, entry: &Entry<'_>) -> Result<ArtifactItem, RegisterFailure> {
    let lengths = lengths(entry)?;
    let guard_refusal: RefCell<Option<RegisterFailure>> = RefCell::new(None);
    let system = PsProcessView::system();
    let guard = |snapshot: &TaskSnapshot<'_>| -> hf_storage::Result<()> {
        // `io.lock` is held: the chain is observed again and every probe is bounded.
        let live = DeadlineLiveness::new(&system, host.deadline);
        let now = chain(host.deadline);
        let late = Instant::now() >= host.deadline;
        let decided = artifact_register::recheck(&Callers(snapshot), &live, &now, &entry.admission);
        let refused = decided
            .err()
            .or_else(|| late.then(|| RegisterFailure::artifact("Caller identity is unavailable")));
        match refused {
            Some(failure) => {
                *guard_refusal.borrow_mut() = Some(failure);
                Err(hf_storage::Error::AdmissionRefused)
            }
            None => Ok(()),
        }
    };
    loop {
        let hold = host.hold.borrow();
        let hold = hold
            .as_ref()
            .ok_or_else(|| RegisterFailure::artifact("Caller identity changed"))?;
        hold.revalidate().map_err(|error| store_failure(&error))?;
        let opened = Store::open_with(
            host.root.as_str(),
            Limits::default(),
            host.deadline,
            hf_platform::lease::shared(),
            super::store_options::suppressed(),
        );
        let result = opened.and_then(|store| {
            if store.identity() != hold.identity() {
                return Err(hf_storage::Error::Replaced);
            }
            store.register_artifact(
                entry.task,
                &entry.item,
                lengths,
                Registrant::Caller,
                Some(&guard),
                host.deadline,
            )
        });
        match result {
            Ok(Registered::Added) => return Ok(entry.item.clone()),
            Ok(Registered::Existing(found)) => return Ok(*found),
            Err(hf_storage::Error::Busy) => {
                let pause = Duration::from_millis(5);
                if Instant::now()
                    .checked_add(pause)
                    .is_none_or(|next| next >= host.deadline)
                {
                    return Err(store_failure(&hf_storage::Error::Busy));
                }
                std::thread::sleep(pause);
            }
            Err(hf_storage::Error::AdmissionRefused) => {
                return Err(guard_refusal
                    .into_inner()
                    .unwrap_or_else(|| RegisterFailure::artifact("Caller identity changed")));
            }
            Err(error) => return Err(storage_failure(error)),
        }
    }
}
