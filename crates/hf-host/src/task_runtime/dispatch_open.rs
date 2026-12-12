//! The root of one run: opens a store, initializes an empty or missing root, or refuses,
//! before anything is recorded. The classify-acquire loop is shared with workflow
//! definition mutations (`root_open`); this adapter supplies the run's caller
//! re-observation, its marked-store inventory (`dispatch_marked.rs`) and its refusal texts.
pub(super) use super::root_open::Step;
use super::{
    dispatch_policy,
    dispatch_request::Admitted,
    root_open::{RootOpen, open_root},
};
use hf_application::ctl::task_run::RunFailure;
use hf_domain::ctl::state_root::StateRoot;
use hf_storage::Store;
use std::time::Instant;

pub(super) struct Open<'a> {
    pub root: &'a StateRoot,
    pub admitted: &'a Admitted,
    pub deadline: Instant,
    pub cutoff: Instant,
}

/// Opens the root's store, or initializes the root, within the cutoff.
pub(super) fn open_checked(open: &Open<'_>) -> Result<Store, RunFailure> {
    open_root(&RootOpen {
        root: open.root,
        deadline: open.deadline,
        cutoff: open.cutoff,
        reobserve: &|| dispatch_policy::reobserve(&open.admitted.caller, open.deadline).is_ok(),
        marked: &|path| super::dispatch_marked::open_marked(open, path),
    })
}
