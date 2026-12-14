use crate::{Error, Limits, Store};
use hf_domain::{
    ownership::Id,
    resource_ledger::{
        Binding, ExecutionEvidence, ReleaseEvidence, ReleaseQualification, ResourceNames,
    },
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

static NEXT: AtomicU64 = AtomicU64::new(0);

pub(super) fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(10)
}

pub(super) fn id(value: u64) -> Id {
    Id::new(format!("{value:032x}")).expect("valid fixture identifier")
}

pub(super) fn binding(store: &Store, value: u64, owner: u64, attempt: u64) -> Binding {
    Binding {
        reservation: id(value),
        owner: id(owner),
        root: Id::new(store.identity().generation.clone()).expect("store generation is a UUID"),
        attempt: id(attempt),
    }
}

pub(super) fn names(values: &[&str]) -> ResourceNames {
    ResourceNames::new(values.iter().map(|value| (*value).to_owned()).collect())
        .expect("valid sorted names")
}

pub(super) fn terminal(binding: &Binding, sequence: u64, revision: u64) -> ReleaseEvidence {
    ReleaseEvidence {
        fence: hf_domain::resource_ledger::Fence {
            binding: binding.clone(),
            sequence,
            revision,
        },
        qualification: ReleaseQualification::TerminalAttempt {
            binding: binding.clone(),
            execution: ExecutionEvidence::VerifiedEnded,
        },
    }
}

pub(super) struct Fixture {
    base: PathBuf,
    pub(super) root: PathBuf,
}

impl Fixture {
    pub(super) fn create() -> (Self, Store) {
        let base = std::env::temp_dir().join(format!(
            "hf-storage-resource-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&base).expect("create isolated storage fixture");
        let base = fs::canonicalize(base).expect("canonical fixture path");
        let root = base.join("store");
        let store = Store::initialize_fixture(
            &root,
            Limits::default(),
            deadline(),
            crate::tests::lease::lease_port(),
        )
        .expect("initialize isolated fixture store");
        (Self { base, root }, store)
    }

    pub(super) fn open(&self) -> Result<Store, Error> {
        Store::open(
            &self.root,
            Limits::default(),
            deadline(),
            crate::tests::lease::lease_port(),
        )
    }

    pub(super) fn path(&self) -> &Path {
        &self.root
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}
