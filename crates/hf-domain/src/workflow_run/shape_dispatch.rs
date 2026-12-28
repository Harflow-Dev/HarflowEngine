//! Dispatch candidates, identities, routing and joins.
use super::check::{
    Fields,
    Rule::{
        Array, Bool, Counter, Custom, Dict, Float, Identifier, Integer, Kinds, List, Map, Null,
        Nullable, Object, Positive, Text,
    },
};
use super::irregular;
use super::shape_context::{INPUT_REF, INSPECTION_RESULT};

pub(super) const CANDIDATE: Fields = &[
    ("backend", Text),
    ("instructions", Text),
    ("conversation_profile", Text),
    ("caller_approvals", Bool),
    ("caller_write_approvals", Bool),
    ("git_https_rewrite", Bool),
    ("group_report_output", Bool),
    ("allowed_commands", List),
    ("observe_repos", List),
    ("model", Kinds(&[Text, Null])),
    ("reasoning_effort", Kinds(&[Text, Null])),
    ("max_turns", Nullable(&Positive)),
    ("background_idle_seconds", Kinds(&[Integer, Float, Null])),
    ("fallbacks", Array(&Custom(irregular::candidate))),
];

pub(super) const IDENTITY: Fields = &[
    ("pid", Positive),
    ("start_time", Kinds(&[Text, Null])),
    ("markers", Array(&Text)),
];

pub(super) const BINDING: Fields = &[
    ("candidate", Text),
    ("task_id", Identifier),
    ("session_id", Kinds(&[Text, Null])),
];

pub(super) const SELECTION: Fields = &[
    ("requested_policy", Text),
    ("selected_mode", Text),
    ("reason", Text),
    ("session_ref", Text),
    ("compatibility_fingerprint", Text),
    ("source_execution_id", Text),
    ("source_child_workflow_run_id", Text),
    ("source_task_id", Text),
    ("source_session_id", Text),
    ("candidate", Custom(irregular::candidate)),
    ("binding", Object(BINDING)),
];

pub(super) const DELIVERY: Fields = &[
    ("id", Text),
    (
        "payload",
        Object(&[
            ("source_id", Text),
            ("action", Text),
            ("attention_checkpoint_id", Text),
            ("additional_attempts", Counter),
            ("attention_root_checkpoint", Counter),
            ("allow_optional_review_skip", Bool),
            ("instructions", Kinds(&[Text, Null])),
            ("decision_id", Kinds(&[Text, Null])),
            ("interaction_owner", Kinds(&[Text, Null])),
            ("source", Custom(irregular::source)),
        ]),
    ),
];

pub(super) const SOURCE: Fields = &[
    ("workflow_run_id", Identifier),
    ("workflow_name", Text),
    ("path", Array(&Text)),
    ("attention_checkpoint", Counter),
];

pub(super) const DISPATCH: Fields = &[
    ("assignment_prompt", Text),
    ("prompt", Text),
    ("continuation_id", Text),
    ("candidate_id", Text),
    ("selection_reason", Text),
    ("reason", Text),
    ("session_mode", Text),
    ("session_ref", Text),
    ("session_reason", Text),
    ("child_session_mode", Text),
    ("child_session_ref", Text),
    ("child_session_reason", Text),
    ("resume_task_id", Text),
    ("continue_previous", Bool),
    ("requires_assignment", Bool),
    ("assigned_task_ids", List),
    ("input_result_refs", List),
    ("additional_result_refs", List),
    (
        "authorized_artifact_refs",
        Array(&Custom(irregular::artifact)),
    ),
    ("authorized_input_refs", Array(&Object(INPUT_REF))),
    ("structural_dispatch", Custom(irregular::dispatch)),
    ("child_session_selection", Custom(irregular::selection)),
    ("branch_assignments", Array(&Custom(irregular::dispatch))),
    (
        "artifact_refs",
        Array(&Object(&[("execution_id", Text), ("artifact_id", Text)])),
    ),
];

pub(super) const TOKEN: Fields = &[
    ("id", Text),
    ("node_id", Text),
    ("via", Text),
    ("assignment_prompt", Text),
    ("decision_id", Text),
    ("decision_error", Text),
    ("accepted_decision_id", Text),
    ("execution_activation_id", Text),
    ("completion_source_node_id", Text),
    ("retry_of_execution_id", Text),
    ("reopen_child_execution_id", Text),
    ("resume_task_id", Text),
    ("resume_source_execution_id", Text),
    ("execution_session_mode", Text),
    ("session_reason", Text),
    ("child_session_mode", Text),
    ("child_session_ref", Text),
    ("child_session_reason", Text),
    ("recovery_execution_id", Text),
    ("recovery_node_id", Text),
    ("decision_attempts", Counter),
    ("inspection_count", Counter),
    ("on_demand_count", Counter),
    ("requires_assignment", Bool),
    ("execution_complete", Bool),
    ("continue_previous", Bool),
    ("joined", Bool),
    ("inspection_results", Array(&Object(INSPECTION_RESULT))),
    ("stack", Array(&Text)),
    ("failed_execution_refs", Array(&Text)),
    ("input_result_refs", Array(&Text)),
    ("additional_result_refs", Array(&Text)),
    ("assigned_task_ids", Array(&Text)),
    ("completed_task_ids", Array(&Text)),
    ("selected_connections", Array(&Text)),
    ("recovered_execution_refs", Array(&Text)),
    ("structural_completion_refs", Array(&Text)),
    ("optional_failure_join", Text),
    ("result", Custom(irregular::pending_result)),
    ("selected_join_id", Kinds(&[Text, Null])),
    ("branch_ids", Map(&Text)),
    ("assignments", Map(&Custom(irregular::dispatch))),
    ("structural_dispatch", Custom(irregular::dispatch)),
    ("recovery_return_checkpoint", Custom(irregular::token)),
    ("context", Dict),
    ("recovered_result", Custom(irregular::result)),
    ("recovered_failed_result", Custom(irregular::result)),
    (
        "authorized_artifact_refs",
        Array(&Custom(irregular::artifact)),
    ),
    ("authorized_input_refs", Array(&Object(INPUT_REF))),
];

pub(super) const JOIN: Fields = &[
    ("join_id", Text),
    ("split_id", Text),
    ("selection_reason", Text),
    ("expected", Counter),
    ("selection_sequence", Counter),
    ("selection_decision_id", Kinds(&[Text, Null])),
    ("stack", Array(&Text)),
    ("selected_targets", Array(&Text)),
    ("branch_ids", Array(&Text)),
    ("arrival_ids", Array(&Text)),
    ("selected_connection_ids", Array(&Text)),
    ("excluded_connection_ids", Array(&Text)),
    ("arrived", Array(&Custom(irregular::token))),
    ("parent_branch_ids", Map(&Text)),
    ("branch_states", Map(&Text)),
    ("branch_assignments", Map(&Custom(irregular::dispatch))),
];
