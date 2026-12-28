//! Refusal text for workflow run preview.
use crate::workflow::messages_snapshot::resource_scope_failure_message;
use hf_application::workflow_run::owner_contracts::ContractFailure;
use hf_application::workflow_run::preview::PreviewFailure;

pub fn render(failure: &PreviewFailure) -> String {
    match failure {
        PreviewFailure::Contract(error) => contract_text(error),
        PreviewFailure::Scope(error) => resource_scope_failure_message(error),
        PreviewFailure::WorktreeReadOnly => {
            "Workflow worktrees require at least one agent node above read_only".to_string()
        }
    }
}

fn contract_text(failure: &ContractFailure) -> String {
    match failure {
        ContractFailure::Cycle => "Cyclic pinned workflow owner tree".to_string(),
        ContractFailure::MissingDependency(id) => format!("Pinned workflow dependency is missing: {id}"),
        ContractFailure::ImplementationReadOnly => "Implementation nodes cannot run read_only; choose at least write_in_repo for the run ceiling".to_string(),
        ContractFailure::Approval(error) => error.clone(),
        ContractFailure::Version => "Unknown native owner permission contract".to_string(),
        ContractFailure::Hash => "Pinned native owner permission contract does not match its hash".to_string(),
        ContractFailure::MissingCandidate => "Orchestrator candidate has no pinned permission contract".to_string(),
        ContractFailure::Malformed => "Malformed pinned native owner permission contract".to_string(),
    }
}
