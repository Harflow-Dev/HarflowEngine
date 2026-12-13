//! The write-side ctl operations over the catalog: save and delete. Authority for a mutation
//! and the writable root open live with the task runtime, whose private checks they reuse.
use super::{
    backends::HostBackends,
    codec::HostCodec,
    failure,
    store::{Slot, resolve},
    store_write::WriteStore,
};
use crate::task_runtime::authorize_workflow_mutation;
use hf_application::workflow::{
    catalog::{CatalogFailure, DeleteResult, delete_definition},
    ctl::{CtlFailure, EmptyCatalog},
    ports::{AuthorityRefusal, IdSource, SaveAuthority},
    save::{DefinitionSaver, SaveExpectations},
    validate::Validator,
};
use hf_domain::ctl::state_root::StateRoot;
use hf_domain::workflow::{json::JsonObject, tree::DependencyTree};
use hf_platform::ctl::{
    path_resolver::FsPathResolver, system_clock::SystemClock, workflow_ids::DrawnWorkflowId,
};
use hf_storage::{Change, Store};
use std::time::Instant;

/// Authority was decided before the save began, so no tree is refused here; the port stays
/// for the per-backend envelope comparison.
struct AdmitEveryTree;

impl SaveAuthority for AdmitEveryTree {
    fn admit(&self, _tree: &DependencyTree) -> Result<(), AuthorityRefusal> {
        Ok(())
    }
}

/// Runs `action` in one immediate transaction; a failure rolls everything back.
fn write<R>(
    store: &Store,
    deadline: Instant,
    action: impl FnOnce(&WriteStore<'_, '_>) -> Result<R, CatalogFailure>,
) -> Result<R, CtlFailure> {
    let slot = Slot::default();
    let outcome = store.workflow_definitions_write(deadline, |rows| {
        action(&WriteStore::new(rows, &slot)).map(Change::Changed)
    });
    match outcome {
        Err(error) => Err(failure::storage(&error)),
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(resolve(&slot, error.into())),
    }
}

fn draw_id() -> Option<DrawnWorkflowId> {
    #[cfg(test)]
    if let Some(hooked) = super::seam::hooked() {
        return hooked;
    }
    DrawnWorkflowId::draw()
}

pub fn save(
    root: &StateRoot,
    name: &str,
    raw: &JsonObject,
    expected: &SaveExpectations,
) -> Result<JsonObject, CtlFailure> {
    let authorized = authorize_workflow_mutation(root).map_err(failure::control)?;
    let id = draw_id().ok_or_else(|| {
        CtlFailure::Refused(
            "A workflow id cannot be generated: the random source is unavailable".into(),
        )
    })?;
    let store = authorized.open_or_create().map_err(failure::control)?;
    // The caller is confirmed again before the write. If it changed during the open, a root
    // this call initialized stays as an empty store, which reads as an empty catalog (run has
    // the same residual window); nothing is deleted on a failure path.
    authorized.confirm().map_err(failure::control)?;
    let validator = Validator::new(&HostBackends, &FsPathResolver);
    let saver = DefinitionSaver {
        validator: &validator,
        codec: &HostCodec,
        ids: &id as &dyn IdSource,
        clock: &SystemClock,
        authority: &AdmitEveryTree,
    };
    write(&store, authorized.deadline(), |sql| {
        saver.save(sql, name, raw, expected)
    })
}

pub fn delete(root: &StateRoot, name: &str) -> Result<DeleteResult, CtlFailure> {
    let authorized = authorize_workflow_mutation(root).map_err(failure::control)?;
    let Some(store) = authorized.open_existing().map_err(failure::control)? else {
        // No store holds no definition: the refusal is Missing, or the name's own.
        return match delete_definition(&EmptyCatalog, &HostCodec, name) {
            Ok(result) => Ok(result),
            Err(error) => Err(error.into()),
        };
    };
    authorized.confirm().map_err(failure::control)?;
    write(&store, authorized.deadline(), |sql| {
        delete_definition(sql, &HostCodec, name)
    })
}
