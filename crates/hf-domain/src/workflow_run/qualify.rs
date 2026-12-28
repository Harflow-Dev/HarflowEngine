//! Qualification order for stored workflow runs.
use super::RunReason;
use super::check::{fields, identifier, missing, require, unsupported};
use super::history::history;
use super::shape_root::{CORE, RUN_CONTEXT_AND_RECOVERY, RUN_EVENTS_AND_RECEIPTS, RUN_METADATA};
use super::witnesses::{caller, child_receipts, poststart, steering};
use crate::workflow::{
    document::qualify_numbers,
    json::{Json, JsonObject},
    refusal::DocumentReason,
    tree::text,
};

/// Maximum container nesting in the complete encoded envelope.
pub const MAX_DEPTH: usize = 80;

/// Qualify the run while preserving unknown additive JSON.
pub fn qualify_run(run: &JsonObject, run_id: &str) -> Result<(), RunReason> {
    identifier(run_id)?;
    for (_, value) in run.iter() {
        numbers(value)?;
    }
    require(!run.nests_beyond(MAX_DEPTH - 1), || RunReason::TooDeep)?;
    missing(run, CORE.iter().map(|(key, _)| *key), "workflow run core")?;
    require(text(run, "workflow_run_id") == run_id, || {
        RunReason::IdMismatch
    })?;
    for table in [
        CORE,
        RUN_METADATA,
        RUN_CONTEXT_AND_RECOVERY,
        RUN_EVENTS_AND_RECEIPTS,
    ] {
        fields(run, table, "run")?;
    }
    child_receipts(run, run_id)?;
    poststart(run)?;
    if let Some(value) = run.get("steering") {
        steering(run, value)?;
    }
    if let Some(value) = run.get("interaction_caller") {
        caller(value)?;
    }
    if run.contains_key("interaction_handover") {
        return Err(unsupported("run.interaction_handover"));
    }
    if let Some(value) = run.get("interaction_history") {
        history(value)?;
    }
    if run.contains_key("caller_record") {
        return Err(unsupported("run.caller_record"));
    }
    Ok(())
}

fn numbers(value: &Json) -> Result<(), RunReason> {
    qualify_numbers(value).map_err(|reason| match reason {
        DocumentReason::IntegerTooLong { .. } => RunReason::IntegerTooLong,
        _ => RunReason::NonFinite,
    })
}

/// Qualify a decoded payload, including invalid non-object payloads.
pub fn qualify_value(value: &Json, run_id: &str) -> Result<(), RunReason> {
    if let Some(run) = value.as_object() {
        return qualify_run(run, run_id);
    }
    identifier(run_id)?;
    numbers(value)?;
    Err(RunReason::CoreNotObject)
}
