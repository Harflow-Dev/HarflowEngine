//! The read-side ctl operations over the catalog: list, get and validate.
use super::{
    backends::HostBackends,
    codec::HostCodec,
    documents, failure,
    store::{ReadStore, Slot, resolve},
};
use hf_application::ctl::{
    state_inspect::RootClass,
    task_reads::{Admission, Reads, workflow_read_gate},
};
use hf_application::workflow::{
    catalog::{CatalogFailure, get_definition, list_definitions},
    ctl::{CtlFailure, EmptyCatalog, Validation, validate as validate_ctl},
    ports::DefinitionStore,
    save::first_save_document,
    validate::{Validator, WorkflowFailure},
};
use hf_domain::ctl::state_root::StateRoot;
use hf_domain::workflow::json::{Json, JsonObject};
use hf_platform::ctl::path_resolver::FsPathResolver;
use hf_storage::{Limits, ReadSession, RootHold};

enum ReadOp<'a> {
    List,
    Get(&'a str),
}

fn apply<S: DefinitionStore>(
    store: &S,
    op: &ReadOp<'_>,
) -> Result<Vec<JsonObject>, CatalogFailure> {
    match op {
        ReadOp::List => list_definitions(store, &HostCodec),
        ReadOp::Get(name) => get_definition(store, &HostCodec, name).map(|found| vec![found]),
    }
}

/// Runs a read over the stored definitions after the managed-read gate; an absent or empty
/// root reads as an empty catalog and nothing is created.
fn read(
    reads: &Reads<'_>,
    root: &StateRoot,
    op: &ReadOp<'_>,
) -> Result<Vec<JsonObject>, CtlFailure> {
    // The hold is taken before the gate and compared with the session that reads the
    // definitions, so a root replaced in between is refused instead of read ungated.
    let hold = match reads.roots.classify(root) {
        RootClass::MarkedStore => Some(
            RootHold::open(root.as_str(), reads.deadline, hf_platform::lease::shared())
                .map_err(|error| failure::storage(&error))?,
        ),
        _ => None,
    };
    match workflow_read_gate(reads, root).map_err(CtlFailure::Read)? {
        Admission::NoStore => return apply(&EmptyCatalog, op).map_err(CtlFailure::from),
        Admission::Admitted => {}
    }
    let session = ReadSession::open(
        root.as_str(),
        Limits::default(),
        reads.deadline,
        hf_platform::lease::shared(),
    )
    .map_err(|error| failure::storage(&error))?;
    let Some(hold) = hold else {
        return Err(failure::storage(&hf_storage::Error::Replaced));
    };
    if session.identity() != hold.identity() {
        return Err(failure::storage(&hf_storage::Error::Replaced));
    }
    let slot = Slot::default();
    let mut outcome = None;
    session
        .workflow_definitions(reads.deadline, |rows| {
            outcome = Some(apply(&ReadStore::new(rows, &slot), op));
            Ok(())
        })
        .map_err(|error| failure::storage(&error))?;
    hold.revalidate()
        .map_err(|error| failure::storage(&error))?;
    match outcome {
        Some(Ok(found)) => Ok(found),
        Some(Err(error)) => Err(resolve(&slot, error.into())),
        None => Err(CtlFailure::Refused(
            "Workflow definitions cannot be read".into(),
        )),
    }
}

pub fn list(reads: &Reads<'_>, root: &StateRoot) -> Result<Vec<JsonObject>, CtlFailure> {
    read(reads, root, &ReadOp::List)
}

pub fn get(reads: &Reads<'_>, root: &StateRoot, name: &str) -> Result<JsonObject, CtlFailure> {
    let mut found = read(reads, root, &ReadOp::Get(name))?;
    found
        .pop()
        .ok_or_else(|| CtlFailure::Refused("Workflow definition is unavailable".into()))
}

/// Validation reads the store only when the definition has workflow nodes. A definition
/// that would not read back once stored is reported as save would refuse it.
pub fn validate(
    reads: &Reads<'_>,
    root: &StateRoot,
    definition: &Json,
) -> Result<Validation, CtlFailure> {
    let validator = Validator::new(&HostBackends, &FsPathResolver);
    let catalog = || read(reads, root, &ReadOp::List);
    let outcome = validate_ctl(&validator, &HostCodec, definition, &catalog)?;
    if let (Validation::Report(report), Json::Object(raw)) = (&outcome, definition) {
        let name = report
            .definition
            .get("name")
            .and_then(Json::as_str)
            .unwrap_or_default();
        let stored = first_save_document(&report.definition, raw, report.dependencies.as_ref());
        if let Err(reason) = documents::check_read_back(name, &stored) {
            return Ok(Validation::Invalid(WorkflowFailure::Qualification(reason)));
        }
    }
    Ok(outcome)
}
