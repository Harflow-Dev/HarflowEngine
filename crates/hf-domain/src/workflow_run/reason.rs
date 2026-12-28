//! Typed refusal details for workflow run qualification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunReason {
    Unsupported {
        path: String,
    },
    Malformed {
        path: String,
        rule: RuleFailure,
    },
    Missing {
        path: String,
        fields: Vec<&'static str>,
    },
    InvalidIdentifier,
    NonFinite,
    TooDeep,
    IntegerTooLong,
    IdMismatch,
    CoreNotObject,
    ObserveRepos,
    AgentFallback,
    ChildReceipt,
    Steering(&'static str),
    HistoryBudget,
    HistoryFields,
    HistoryTruncation,
    HistoryAnswer,
    HistoryReceipt,
    MessageResponder,
    MessageShape,
    MessageText,
    MessageTarget,
    MessageReservation,
    DiagnosticDate(&'static str),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuleFailure {
    Kind,
    Object,
    Array,
    Counter,
    Positive,
    Digest,
    ReceiptMap,
    ArtifactTimestamp,
}
