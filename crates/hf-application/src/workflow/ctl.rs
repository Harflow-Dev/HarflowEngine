//! What the public ctl paths of the workflow catalog need beyond the pure catalog
//! operations: their failure vocabulary, the validate report and an always-empty catalog.
use super::catalog::CatalogFailure;
use super::ports::{DefinitionCodec, DefinitionStore, DefinitionTxn, StoredDefinition};
use super::references::{ReferenceFailure, resolve_dependencies};
use super::validate::{Validator, WorkflowFailure, warnings::definition_warnings};
use crate::ctl::task_reads::ReadError;
use hf_domain::workflow::json::{Json, JsonObject};
use hf_domain::workflow::refusal::{
    DependencyRefusal, DocumentCode, DocumentReason, DocumentRefusal,
};
use hf_domain::workflow::tree::{DependencyTree, nodes, text};

/// Why a ctl workflow operation did not produce its result.
#[derive(Clone, Debug, PartialEq)]
pub enum CtlFailure {
    Catalog(CatalogFailure),
    /// The catalog is over, or would cross, its size bound.
    CatalogLimit {
        max_definitions: u64,
        max_bytes: u64,
    },
    /// A stored name differs from the requested one only by case.
    CaseConflict {
        name: String,
        stored: String,
    },
    /// The caller gate or the store refused a read.
    Read(ReadError),
    /// A refusal with its own text: authority, platform, input or state.
    Refused(String),
    /// A commit whose outcome is unknown; never retried.
    Unknown(String),
}

impl From<CatalogFailure> for CtlFailure {
    fn from(failure: CatalogFailure) -> Self {
        Self::Catalog(failure)
    }
}

/// The projected stored definitions a validation may resolve references against.
pub type CatalogSource<'a> = &'a dyn Fn() -> Result<Vec<JsonObject>, CtlFailure>;

/// The outcome of `workflow-validate`.
#[derive(Clone, Debug, PartialEq)]
pub enum Validation {
    /// The definition was refused; reported as `valid: false`.
    Invalid(WorkflowFailure),
    Report(Box<ValidationReport>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ValidationReport {
    pub definition: JsonObject,
    pub warnings: Vec<String>,
    /// The pinned tree, when the definition has workflow nodes and they resolved.
    pub dependencies: Option<DependencyTree>,
    /// The dependency refusal, when they did not.
    pub unresolved: Option<DependencyRefusal>,
    pub native_subagents_available: bool,
}

fn has_workflow_nodes(definition: &JsonObject) -> bool {
    nodes(definition, "nodes").any(|node| text(node, "type") == "workflow")
}

/// Python's `workflow-validate`: normalizes the definition, then pins its references against
/// the catalog only when it has workflow nodes. `catalog` is not called otherwise.
pub fn validate(
    validator: &Validator<'_>,
    codec: &dyn DefinitionCodec,
    raw: &Json,
    catalog: CatalogSource<'_>,
) -> Result<Validation, CtlFailure> {
    let definition = match validator.validate(raw) {
        Ok(definition) => definition,
        Err(failure) => return Ok(Validation::Invalid(failure)),
    };
    let mut report = ValidationReport {
        warnings: definition_warnings(&definition),
        dependencies: None,
        unresolved: None,
        native_subagents_available: validator.catalog.native_subagents_available(),
        definition,
    };
    if has_workflow_nodes(&report.definition) {
        let definitions = catalog()?;
        let name = text(&report.definition, "name").to_string();
        let root = Json::Object(report.definition.clone());
        match resolve_dependencies(validator, codec, &root, &definitions, Some(&name)) {
            Ok(tree) => report.dependencies = Some(tree),
            Err(ReferenceFailure::Dependency(refusal)) => report.unresolved = Some(refusal),
            Err(ReferenceFailure::Validation(failure)) => {
                return Err(CatalogFailure::Validation(failure).into());
            }
        }
    }
    Ok(Validation::Report(Box::new(report)))
}

/// A catalog with no definitions: what an absent or empty state root holds.
#[derive(Clone, Copy, Debug, Default)]
pub struct EmptyCatalog;

pub struct EmptyTxn;

fn read_only() -> DocumentRefusal {
    DocumentRefusal {
        name: "*".to_string(),
        code: DocumentCode::Unavailable,
        reason: DocumentReason::Os("The workflow catalog is empty and read-only".to_string()),
    }
}

impl DefinitionStore for EmptyCatalog {
    type Txn<'a> = EmptyTxn;

    fn get(&self, _name: &str) -> Result<Option<StoredDefinition>, DocumentRefusal> {
        Ok(None)
    }
    fn list(&self) -> Result<Vec<StoredDefinition>, DocumentRefusal> {
        Ok(Vec::new())
    }
    fn begin(&self, _name: &str) -> Result<EmptyTxn, DocumentRefusal> {
        Ok(EmptyTxn)
    }
}

impl DefinitionTxn for EmptyTxn {
    fn current(&self) -> Option<&StoredDefinition> {
        None
    }
    fn list(&self) -> Result<Vec<StoredDefinition>, DocumentRefusal> {
        Ok(Vec::new())
    }
    fn replace(self, _definition: &JsonObject) -> Result<(), DocumentRefusal> {
        Err(read_only())
    }
    fn remove(self) -> Result<(), DocumentRefusal> {
        Err(read_only())
    }
}
