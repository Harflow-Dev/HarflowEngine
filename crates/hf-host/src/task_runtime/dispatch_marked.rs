//! Opening the marked store of a run and inventorying it.
//!
//! The open polls a busy `io.lock` until the run's cutoff (`store_options::validation`),
//! and a `Busy` that remains (a lease, or the poll reaching the cutoff) repeats the pass,
//! which ends in `state_busy` at the cutoff. A marked store without its `task_dataset` row
//! (an initializer that crashed before publishing it, or is still about to) gets the row
//! from this run through the same idempotent write the initializer uses, so a racing
//! initializer and run leave exactly one row and neither fails.
use super::{
    Error,
    dispatch_failure::{self as failure, Stage},
    dispatch_open::{Open, Step},
    dispatch_policy,
};
use hf_application::ctl::task_run::RunFailure;
use hf_storage::{Limits, Store};
use std::path::Path;

/// Opens a marked store, publishes its missing dataset row and inventories it.
pub(super) fn open_marked(open: &Open<'_>, path: &Path) -> Result<Step, RunFailure> {
    let store = match Store::open_with(
        path,
        Limits::default(),
        open.deadline,
        hf_platform::lease::shared(),
        super::store_options::validation(open.cutoff),
    ) {
        Ok(store) => store,
        Err(hf_storage::Error::Busy) => return Ok(Step::Again),
        Err(error) => return Err(failure::storage(path, &error, Stage::Open)),
    };
    #[cfg(test)]
    super::seams::open_hit(super::seams::OpenPoint::AfterMarkedOpen);
    let mut stage = Stage::Open;
    let outcome = (|| -> Result<(), Error> {
        if !store.task_dataset_present(open.deadline)? {
            stage = Stage::Initialize;
            store.ensure_task_dataset(open.deadline)?;
        }
        stage = Stage::Verify;
        dispatch_policy::inventory(path, &store, &open.admitted.caller, open.deadline)
    })();
    match outcome {
        Ok(()) => Ok(Step::Done(Box::new(store))),
        Err(Error::Storage(hf_storage::Error::Busy)) => Ok(Step::Again),
        Err(error) => Err(failure::failure(path, &error, stage)),
    }
}
