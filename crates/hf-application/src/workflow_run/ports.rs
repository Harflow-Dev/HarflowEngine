//! Backend qualification and canonical encoding required by preview.
use crate::workflow::ports::DefinitionCodec;
use hf_domain::workflow::json::{Json, JsonObject};
use hf_domain::workflow::vocab::Freedom;

pub trait RunCodec: DefinitionCodec {
    fn candidate_key(&self, candidate: &JsonObject) -> String;
}

pub struct NativeFacts {
    pub supports_parallel: bool,
}

pub struct NativeParent<'a> {
    pub backend: &'a str,
    pub model: Option<&'a Json>,
    pub reasoning_effort: Option<&'a Json>,
    pub max_turns: Option<&'a Json>,
    pub freedom: Freedom,
    pub network: Option<bool>,
}

pub trait NativeOwners {
    fn adapter(&self, backend: &str) -> Option<NativeFacts>;

    /// Checks fresh-session eligibility. The adapter owns backend version qualification.
    /// Eligible on Ok(None), ineligible with a reason on Ok(Some), unverified on Err.
    fn eligible(
        &self,
        parent: &NativeParent<'_>,
        candidate: &JsonObject,
        freedom: Freedom,
        network: Option<bool>,
    ) -> Result<Option<String>, String>;
}

pub trait ApprovalPlanner {
    /// Supplies the approval fields or the backend's refusal text.
    /// The adapter owns backend qualification and reuse of qualification evidence.
    fn plan(&self, candidate: &JsonObject, freedom: Freedom) -> Result<ApprovalContract, String>;
}

pub struct ApprovalContract {
    pub enabled: bool,
    pub scope: Option<String>,
    pub transport: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RunKey {
    pub created_at: f64,
    pub run_id: String,
}

pub struct RunHeaderRow {
    pub key: RunKey,
    pub active: bool,
    pub header: JsonObject,
    pub meta: super::meta::RunMeta,
    /// Compact ASCII JSON size as stored in the catalog.
    pub stored_bytes: usize,
}

pub struct RunCounts {
    pub active: u64,
    pub active_roots: u64,
    pub attention_roots: u64,
    pub placeholders: bool,
}

pub trait RunHeaderRows {
    type Failure;

    /// Rows strictly before `before`, newest first by (created_at, run_id), at most `limit`.
    fn walk(
        &self,
        active_only: bool,
        before: Option<&RunKey>,
        limit: usize,
    ) -> Result<Vec<RunHeaderRow>, Self::Failure>;

    fn header(&self, run_id: &str) -> Result<Option<RunHeaderRow>, Self::Failure>;
    fn counts(&self) -> Result<RunCounts, Self::Failure>;
}
