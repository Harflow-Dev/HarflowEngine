//! Authored snapshots, dependency trees and owner contracts.
use super::check::{
    Fields,
    Rule::{
        Array, Bool, Counter, Custom, Dict, Float, Integer, Kinds, List, Map, Null, Object, Text,
    },
};
use super::irregular;

pub(super) const AUTHORED: Fields = &[
    ("name", Text),
    ("workflow_id", Text),
    ("nodes", List),
    ("connections", List),
    ("orchestrator", Dict),
    ("on_demand_nodes", List),
    ("resources", List),
];

pub(super) const AUTHORED_NODE: Fields = &[
    ("id", Text),
    ("type", Text),
    ("agent", Dict),
    ("freedom", Text),
    ("network", Kinds(&[Bool, Null])),
    ("workflow_ref", Dict),
    ("resources", List),
];

pub(super) const DEPENDENCY: Fields = &[
    ("root_workflow_id", Text),
    (
        "workflows",
        Map(&Object(&[
            ("name", Text),
            ("definition_sha256", Text),
            ("revision", Counter),
            ("definition", Custom(irregular::authored)),
        ])),
    ),
    (
        "edges",
        Array(&Object(&[
            ("from", Text),
            ("node_id", Text),
            ("to", Text),
            ("orchestrator_mode", Text),
        ])),
    ),
    (
        "access",
        Map(&Object(&[
            ("max_freedom", Text),
            ("network", Bool),
            ("backends", Array(&Text)),
            ("depth", Counter),
        ])),
    ),
];

pub(super) const OWNER_CONTRACTS: Fields = &[
    ("version", Text),
    ("root_workflow_id", Text),
    ("contract_hash", Text),
    (
        "owners",
        Map(&Object(&[
            ("workflow_id", Text),
            ("name", Text),
            (
                "candidates",
                Map(&Object(&[
                    ("candidate", Custom(irregular::candidate)),
                    ("freedom", Text),
                    ("network", Kinds(&[Bool, Null])),
                    (
                        "nodes",
                        Array(&Object(&[
                            ("workflow_id", Text),
                            ("node_id", Text),
                            ("title", Text),
                            ("freedom", Text),
                            ("execution_kind", Text),
                            ("candidate_position", Counter),
                            ("fallback_reason", Kinds(&[Text, Null])),
                            ("approval_scope", Kinds(&[Text, Null])),
                            ("approval_transport", Kinds(&[Text, Null])),
                            ("network", Kinds(&[Bool, Null])),
                            ("candidate", Custom(irregular::candidate)),
                            ("caller_approvals", Bool),
                        ])),
                    ),
                    (
                        "contributing_nodes",
                        Array(&Object(&[
                            ("workflow_id", Text),
                            ("node_id", Text),
                            ("title", Text),
                            ("freedom", Text),
                            ("execution_kind", Text),
                            ("candidate_position", Counter),
                            ("fallback_reason", Kinds(&[Text, Null])),
                            ("approval_scope", Kinds(&[Text, Null])),
                            ("approval_transport", Kinds(&[Text, Null])),
                            ("network", Kinds(&[Bool, Null])),
                            ("candidate", Custom(irregular::candidate)),
                            ("caller_approvals", Bool),
                        ])),
                    ),
                    ("caller_approvals", Bool),
                    ("approval_scope", Kinds(&[Text, Null])),
                    ("approval_transport", Kinds(&[Text, Null])),
                ])),
            ),
        ])),
    ),
];

pub(super) const RECOVERY: Fields = &[
    ("decision_id", Text),
    ("role", Text),
    ("node_id", Text),
    ("execution_id", Text),
    ("accepted_answer", Text),
    ("selection_failure", Text),
    ("accepted_at", Kinds(&[Integer, Float])),
    ("token_id", Kinds(&[Text, Null])),
    ("failure_diagnostic", Custom(irregular::diagnostic)),
    ("failed_candidate", Custom(irregular::candidate)),
    (
        "choices",
        Array(&Object(&[
            ("answer", Text),
            ("candidate", Custom(irregular::candidate)),
        ])),
    ),
];
