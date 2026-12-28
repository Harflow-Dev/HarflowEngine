//! Refusal text for stored workflow runs.
use hf_domain::workflow_run::{RuleFailure, RunReason};

pub fn render(reason: &RunReason) -> String {
    let text = match reason {
        RunReason::Unsupported { path } => return format!("Unsupported {path}"),
        RunReason::Malformed { path, rule } => return malformed(path, rule),
        RunReason::Missing { path, fields } => {
            return format!("Incomplete {path}: missing {}", fields.join(", "));
        }
        RunReason::InvalidIdentifier => "Invalid workflow run identifier",
        RunReason::NonFinite => "Run must contain finite JSON values",
        RunReason::TooDeep => "Workflow run document exceeds JSON depth 80",
        RunReason::IntegerTooLong => "Workflow run document exceeds the JSON integer digit limit",
        RunReason::CoreNotObject => "Workflow run core must be an object",
        RunReason::IdMismatch => "Workflow run id does not match source id",
        RunReason::ObserveRepos => "Malformed observe_repos: expected at most seven absolute paths",
        RunReason::AgentFallback => "Malformed agent fallback",
        RunReason::ChildReceipt => "Malformed exact steering child receipt",
        RunReason::Steering(field) => return format!("Malformed steering {field}"),
        RunReason::HistoryBudget => "Malformed interaction_history budget or duplicate identity",
        RunReason::HistoryFields => "Malformed interaction_history receipt fields",
        RunReason::HistoryTruncation => "Malformed interaction_history truncation marker",
        RunReason::HistoryAnswer => "Malformed interaction_history answer budget",
        RunReason::HistoryReceipt => "Malformed interaction_history receipt",
        RunReason::MessageResponder => "Malformed message responder",
        RunReason::MessageShape => "Malformed workflow message",
        RunReason::MessageText => "Missing workflow message text",
        RunReason::MessageTarget => "Incomplete workflow task message target",
        RunReason::MessageReservation => "Incomplete workflow message reservation",
        RunReason::DiagnosticDate(detail) => detail,
    };
    text.to_string()
}

fn malformed(path: &str, rule: &RuleFailure) -> String {
    let suffix = match rule {
        RuleFailure::Kind => "",
        RuleFailure::Object => ": expected object",
        RuleFailure::Array => ": expected array",
        RuleFailure::Counter => ": expected nonnegative integer",
        RuleFailure::Positive => ": expected positive integer",
        RuleFailure::Digest => ": expected SHA256 digest",
        RuleFailure::ReceiptMap => ": expected receipt map",
        RuleFailure::ArtifactTimestamp => {
            return format!("{path} must be an ISO timestamp or finite historical number");
        }
    };
    format!("Malformed {path}{suffix}")
}
