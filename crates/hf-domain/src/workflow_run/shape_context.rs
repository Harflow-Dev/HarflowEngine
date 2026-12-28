//! Context accounting, inspection and artifact references.
use super::check::{
    Fields,
    Rule::{
        Array, Bool, Counter, Custom, Dict, Identifier, Kinds, Map, Null, Nullable, Object, Text,
    },
};
use super::irregular;

pub(super) const CONTEXT_RECEIPT_FIELDS: Fields = &[
    ("scope", Text),
    ("digest", Text),
    ("bootstrap_digest", Text),
    ("delivery_mode", Text),
    ("mode", Text),
    ("owner_prefix", Text),
    ("compatibility_reason", Text),
    ("version", Counter),
    ("revision", Counter),
    ("bytes", Counter),
    ("characters", Counter),
    ("budget", Counter),
    ("prompt_version", Counter),
    ("serialized_bytes", Counter),
    ("serialized_characters", Counter),
    ("total_bytes", Counter),
    ("total_characters", Counter),
    ("budget_bytes", Counter),
    ("budget_overflow_bytes", Counter),
    ("acknowledged", Bool),
    ("session_owner", Kinds(&[Text, Null])),
    ("checkpoint", Kinds(&[Text, Null])),
    ("base_revision", Nullable(&Counter)),
];

pub(super) const CONTEXT: Fields = &[
    ("receipt", Object(CONTEXT_RECEIPT_FIELDS)),
    ("ack", Object(CONTEXT_RECEIPT_FIELDS)),
    ("accounting", Object(CONTEXT_RECEIPT_FIELDS)),
    (
        "sections",
        Map(&Object(&[("bytes", Counter), ("characters", Counter)])),
    ),
    (
        "context_fields",
        Map(&Object(&[("bytes", Counter), ("characters", Counter)])),
    ),
    (
        "section_state",
        Map(&Object(&[
            ("digest", Text),
            ("mode", Text),
            ("revision", Counter),
            ("source_bytes", Counter),
            ("source_characters", Counter),
            ("delivered_bytes", Counter),
            ("delivered_characters", Counter),
            ("length", Counter),
        ])),
    ),
    (
        "section_delivery",
        Map(&Object(&[
            ("digest", Text),
            ("mode", Text),
            ("revision", Counter),
            ("source_bytes", Counter),
            ("source_characters", Counter),
            ("delivered_bytes", Counter),
            ("delivered_characters", Counter),
            ("length", Counter),
        ])),
    ),
    ("compatibility_reasons", Array(&Text)),
    ("role", Text),
    ("session_mode", Text),
    ("classification", Text),
];

pub(super) const INSPECTION: Fields = &[
    ("view", Text),
    ("execution_id", Text),
    ("node_id", Text),
    ("task_id", Kinds(&[Text, Null])),
    ("workflow_run_id", Kinds(&[Text, Null])),
    ("cursor", Kinds(&[Text, Null])),
    ("limit", Nullable(&Counter)),
    ("before_seq", Nullable(&Counter)),
    ("after_seq", Nullable(&Counter)),
];

pub(super) const INSPECTION_RESULT: Fields = &[
    ("request", Object(INSPECTION)),
    (
        "response",
        Object(&[
            ("workflow_run_id", Text),
            ("execution_id", Text),
            ("node_id", Text),
            ("status", Text),
            ("encoding", Text),
            ("content_sha256", Text),
            ("chunk", Text),
            ("offset", Counter),
            ("total_characters", Counter),
            ("has_more", Bool),
            ("task_id", Kinds(&[Text, Null])),
            ("next_cursor", Kinds(&[Text, Null])),
            (
                "attempts",
                Array(&Object(&[
                    ("task_id", Kinds(&[Text, Null])),
                    ("status", Kinds(&[Text, Null])),
                ])),
            ),
        ]),
    ),
    ("summary", Text),
];

pub(super) const ARTIFACT: Fields = &[
    ("execution_id", Text),
    ("artifact_id", Text),
    ("owner_task_id", Text),
    ("workflow_run_id", Text),
    ("node_id", Text),
    ("kind", Text),
    ("path", Text),
    ("note", Text),
    ("availability_at_assignment", Text),
    ("attribution", Text),
    ("inherited", Bool),
    ("registered_at", Custom(irregular::artifact_timestamp)),
    ("registered_observation", Dict),
];

pub(super) const INPUT_REF: Fields = &[
    ("workflow_run_id", Identifier),
    ("execution_id", Text),
    ("task_id", Nullable(&Identifier)),
    ("content_sha256", Text),
    ("total_characters", Counter),
    ("encoding", Text),
];
