//! Fixture-only original-owner cutoff evidence. No positive settlement authority.
use crate::{owner_policy::Requirement, task_lifecycle::ResultWitness};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixtureIdlePolicy {
    pub requirement: Requirement,
    pub idle_millis: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdleCandidate {
    pub stdout_end: u64,
    pub stderr_end: u64,
    pub result: ResultWitness,
    pub open_tasks: Vec<String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputCloseCause {
    Natural,
    IdleCutoff,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdleReply {
    pub acknowledgement: super::WriterAcknowledgement,
    pub candidate: Option<IdleCandidate>,
}
