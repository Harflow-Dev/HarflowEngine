//! Workflow message receipts.
use super::check::{
    Fields,
    Rule::{Counter, Float, Identifier, Integer, Kinds, Object, Text},
};

pub(super) const MESSAGE: Fields = &[
    ("id", Text),
    ("seq", Counter),
    ("status", Text),
    ("text", Text),
    ("delivery", Text),
    ("responder", Text),
    ("queued_at", Kinds(&[Integer, Float])),
    ("at", Kinds(&[Integer, Float])),
    ("delivery_task_id", Text),
    ("execution_id", Text),
    (
        "target",
        Object(&[
            ("kind", Text),
            ("workflow_run_id", Identifier),
            ("task_id", Text),
            ("node_id", Text),
            ("role", Text),
        ]),
    ),
];
