//! Decisions, questions and notification points.
use super::check::{
    Fields,
    Rule::{
        Array, Bool, Counter, Custom, Dict, Float, Identifier, Integer, Kinds, List, Null,
        Nullable, Object, Text,
    },
};
use super::irregular;
use super::shape_context::INSPECTION_RESULT;
use super::shape_dispatch::DELIVERY;

pub(super) const DECISION: Fields = &[
    ("node_id", Text),
    ("activation_id", Text),
    ("action", Text),
    ("decision_id", Text),
    ("reason", Text),
    ("question", Text),
    ("execution_id", Text),
    ("question_id", Text),
    ("answer", Text),
    ("session_mode", Text),
    ("actor", Text),
    ("token_id", Text),
    ("transition_sequence", Counter),
    ("requests", List),
    ("protocol_warnings", List),
    ("selected_connections", List),
    ("selected_join_id", Kinds(&[Text, Null])),
    ("question_items", Array(&Text)),
    ("connections", Array(&Text)),
    ("next", Array(&Custom(irregular::dispatch))),
    (
        "task_updates",
        Array(&Object(&[
            ("task_id", Text),
            ("status", Text),
            ("reason", Text),
        ])),
    ),
];

pub(super) const QUESTION: Fields = &[
    ("question_id", Text),
    ("question", Text),
    ("origin_task_id", Text),
    ("status", Text),
    ("decision_id", Text),
    ("answer_delivery_state", Text),
    ("raw_output", Text),
    ("answer", Text),
    ("reply_task_id", Text),
    ("session_mode", Text),
    ("decision_attempts", Counter),
    ("inspection_count", Counter),
    ("on_demand_count", Counter),
    ("created_at", Kinds(&[Integer, Float])),
    ("delivered_at", Kinds(&[Integer, Float])),
    ("answered_at", Kinds(&[Integer, Float])),
    ("progress", Dict),
    ("evidence", List),
    ("inspection_results", Array(&Object(INSPECTION_RESULT))),
    ("origin_candidate", Custom(irregular::candidate)),
    (
        "child_question",
        Object(&[
            ("workflow_run_id", Identifier),
            ("decision_id", Text),
            ("question", Text),
            ("checkpoint_id", Text),
        ]),
    ),
    ("child_answer_delivery", Object(DELIVERY)),
];

pub(super) const POINT: Fields = &[
    ("key", Text),
    ("event", Text),
    ("status", Text),
    ("snapshot_source", Text),
    ("sequence", Counter),
    ("observed_at", Kinds(&[Integer, Float])),
    ("snapshot_error", Bool),
    ("snapshot_evicted", Bool),
    ("requires_tree_check", Bool),
    (
        "snapshot",
        Nullable(&Object(&[
            ("status", Text),
            ("name", Text),
            ("kind", Text),
            ("goal_revision", Nullable(&Counter)),
            (
                "definition",
                Object(&[
                    ("workflow_id", Kinds(&[Text, Null])),
                    ("revision", Nullable(&Counter)),
                    ("definition_hash", Kinds(&[Text, Null])),
                ]),
            ),
            (
                "attention",
                Nullable(&Object(&[
                    ("kind", Text),
                    ("question", Text),
                    ("reason", Text),
                    ("question_truncated", Bool),
                    ("input_decision_id", Kinds(&[Text, Null])),
                    (
                        "source",
                        Nullable(&Object(&[
                            ("workflow_run_id", Text),
                            ("workflow_name", Text),
                            ("attention_checkpoint", Counter),
                            ("path", Array(&Text)),
                        ])),
                    ),
                ])),
            ),
            (
                "result",
                Nullable(&Object(&[
                    ("summary", Text),
                    ("failure_reason", Text),
                    (
                        "checklist_disposition",
                        Nullable(&Object(&[
                            ("status", Text),
                            ("execution_id", Text),
                            ("decision_id", Text),
                            ("reason", Text),
                        ])),
                    ),
                ])),
            ),
        ])),
    ),
];
