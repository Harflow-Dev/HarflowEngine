//! Catalog indexing hashes definitions only when an identity occurs more than once.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod workflow_support;

use hf_application::workflow::ports::DefinitionCodec;
use hf_application::workflow::references::{ReferenceFailure, indexed_definitions};
use hf_domain::workflow::json::{Json, JsonObject};
use hf_domain::workflow::refusal::{DependencyRefusal, DependencyRule};
use hf_domain::workflow::vocab::MAX_JSON_DEPTH;
use std::cell::Cell;
use workflow_support::FakeCodec;

struct CountingCodec(Cell<usize>);
impl DefinitionCodec for CountingCodec {
    fn sha256_hex(&self, bytes: &[u8]) -> String {
        FakeCodec.sha256_hex(bytes)
    }
    fn definition_sha256(&self, definition: &JsonObject) -> String {
        self.0.set(self.0.get() + 1);
        FakeCodec.definition_sha256(definition)
    }
    fn ascii_dumps_len(&self, value: &Json) -> usize {
        FakeCodec.ascii_dumps_len(value)
    }
}

fn counting() -> CountingCodec {
    CountingCodec(Cell::new(0))
}

fn definition(name: &str, id: &str) -> JsonObject {
    JsonObject::from_entries(vec![
        ("name".to_string(), Json::text(name)),
        ("workflow_id".to_string(), Json::text(id)),
    ])
}

fn overdeep(name: &str, id: &str) -> JsonObject {
    let mut nested = Json::Null;
    for _ in 0..=MAX_JSON_DEPTH {
        nested = Json::Array(vec![nested]);
    }
    let mut raw = definition(name, id);
    raw.insert("extension", nested);
    raw
}

fn dependency_error(error: ReferenceFailure) -> DependencyRefusal {
    match error {
        ReferenceFailure::Dependency(value) => value,
        other => panic!("{other:?}"),
    }
}

#[test]
fn distinct_identities_are_never_hashed() {
    let codec = counting();
    let catalog: Vec<JsonObject> = (0..25)
        .map(|index| definition(&format!("W{index}"), &format!("id{index}")))
        .collect();
    let index = indexed_definitions(&codec, &catalog, None).unwrap();
    assert_eq!(index.len(), 25);
    assert_eq!(codec.0.get(), 0);
}

#[test]
fn equal_copies_are_accepted_and_hashed_only_at_the_collision() {
    let codec = counting();
    let catalog = vec![
        definition("Solo", "solo"),
        definition("Twin", "twin"),
        definition("Twin", "twin"),
        definition("Other", "other"),
    ];
    let index = indexed_definitions(&codec, &catalog, None).unwrap();
    assert_eq!(index.len(), 3);
    assert_eq!(codec.0.get(), 2);
}

#[test]
fn third_equal_copy_adds_one_hash() {
    let codec = counting();
    let catalog = vec![
        definition("Twin", "twin"),
        definition("Twin", "twin"),
        definition("Twin", "twin"),
    ];
    let index = indexed_definitions(&codec, &catalog, None).unwrap();
    assert_eq!(index.len(), 1);
    assert_eq!(codec.0.get(), 3);
}

#[test]
fn same_identity_with_different_content_is_refused_with_the_id() {
    let codec = counting();
    let catalog = vec![definition("First", "same"), definition("Second", "same")];
    let error = dependency_error(indexed_definitions(&codec, &catalog, None).unwrap_err());
    assert_eq!(error.refusal.rule, DependencyRule::Duplicate.into());
    assert_eq!(error.refusal.detail, vec![Json::text("same")]);
}

#[test]
fn later_copy_differing_from_an_earlier_equal_pair_is_refused() {
    let catalog = vec![
        definition("Twin", "twin"),
        definition("Twin", "twin"),
        definition("Changed", "twin"),
    ];
    let error = dependency_error(indexed_definitions(&FakeCodec, &catalog, None).unwrap_err());
    assert_eq!(error.refusal.rule, DependencyRule::Duplicate.into());
    assert_eq!(error.refusal.detail, vec![Json::text("twin")]);
}

#[test]
fn depth_failure_before_a_collision_is_reported_first() {
    let catalog = vec![
        definition("A1", "a"),
        overdeep("Deep", "deep"),
        definition("A2", "a"),
    ];
    let result = indexed_definitions(&FakeCodec, &catalog, None);
    assert!(matches!(result, Err(ReferenceFailure::Validation(_))));
}

#[test]
fn collision_before_a_depth_failure_is_reported_first() {
    let catalog = vec![
        definition("A1", "a"),
        definition("A2", "a"),
        overdeep("Deep", "deep"),
    ];
    let error = dependency_error(indexed_definitions(&FakeCodec, &catalog, None).unwrap_err());
    assert_eq!(error.refusal.rule, DependencyRule::Duplicate.into());
}

#[test]
fn first_colliding_pair_in_source_order_is_reported() {
    let catalog = vec![
        definition("A1", "a"),
        definition("B1", "b"),
        definition("B2", "b"),
        definition("A2", "a"),
    ];
    // B1/B2 differ in name, so "b" collides before "a" does.
    let error = dependency_error(indexed_definitions(&FakeCodec, &catalog, None).unwrap_err());
    assert_eq!(error.refusal.rule, DependencyRule::Duplicate.into());
    assert_eq!(error.refusal.detail, vec![Json::text("b")]);
}

#[test]
fn substitute_name_entry_is_skipped_and_never_hashed() {
    let codec = counting();
    let catalog = vec![
        definition("Replaced", "shared"),
        definition("Kept", "shared"),
        definition("Other", "other"),
    ];
    let index = indexed_definitions(&codec, &catalog, Some("Replaced")).unwrap();
    assert_eq!(index.len(), 2);
    assert_eq!(
        index["shared"].get("name").and_then(Json::as_str),
        Some("Kept")
    );
    assert_eq!(codec.0.get(), 0);
}

#[test]
fn substituted_entry_does_not_trigger_a_duplicate_refusal() {
    let catalog = vec![
        definition("Replaced", "shared"),
        definition("Kept", "shared"),
    ];
    assert!(indexed_definitions(&FakeCodec, &catalog, Some("Replaced")).is_ok());
}

#[test]
fn canonically_equal_copies_with_different_key_order_keep_the_later_copy() {
    let codec = counting();
    let first = JsonObject::from_entries(vec![
        ("name".to_string(), Json::text("Twin")),
        ("workflow_id".to_string(), Json::text("twin")),
    ]);
    let second = JsonObject::from_entries(vec![
        ("workflow_id".to_string(), Json::text("twin")),
        ("name".to_string(), Json::text("Twin")),
    ]);
    let index = indexed_definitions(&codec, &[first, second.clone()], None).unwrap();
    assert_eq!(index.len(), 1);
    let kept = &index["twin"];
    assert_eq!(kept.keys().collect::<Vec<_>>(), ["workflow_id", "name"]);
    assert_eq!(kept, &second);
    assert_eq!(codec.0.get(), 2);
}
