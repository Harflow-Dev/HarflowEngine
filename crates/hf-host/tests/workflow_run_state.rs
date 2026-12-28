//! Stage 2 comparisons with the pinned Python workflow store.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;

use hf_application::workflow::ports::DefinitionCodec;
use hf_domain::workflow::json::{Json, JsonObject};
use hf_domain::workflow_run::{
    derive::{qualified_finished_at, settling},
    initial::{InitialRun, InteractionOwner, initial_run},
    status::RunStatus,
    update::{UpdateRefusal, finish_update},
};
use hf_interfaces::workflow::json_text::{Limits, parse_with};

mod workflow_parity_support;

const CORPUS: &str = include_str!("fixtures/workflow_p18a/state.json");
const PROVENANCE: &str = include_str!("fixtures/workflow_p18a/PROVENANCE-state.json");

// Section 6, row 8 applies only to updates.
const UPDATE_DIFFERENCES: &[&[&str]] = &[
    &["interaction_epoch"],
    &["steering", "owner"],
    &["steering", "control_revision"],
    &["steering", "checkpoint_revision"],
    &["messages"],
    &["notification_points"],
    &["terminal_notification_points"],
    &["notification_evicted"],
    &["notification_point_error"],
];

fn parse(text: &str) -> Json {
    parse_with(
        text,
        Limits {
            max_bytes: usize::MAX,
            max_depth: 256,
        },
    )
    .unwrap()
}

fn field<'a>(value: &'a Json, key: &str) -> &'a Json {
    object(value).get(key).unwrap()
}

fn object(value: &Json) -> &JsonObject {
    value.as_object().unwrap()
}

fn string(value: &Json) -> &str {
    value.as_str().unwrap()
}

fn array(value: &Json) -> &[Json] {
    value.as_array().unwrap()
}

fn index(value: &Json) -> usize {
    usize::try_from(value.as_int().unwrap().to_i64().unwrap()).unwrap()
}

fn timestamp(value: &Json) -> f64 {
    match value {
        Json::Float(value) => *value,
        _ => panic!("expected timestamp, got {value:?}"),
    }
}

fn without_deferred(mut run: JsonObject) -> JsonObject {
    for path in UPDATE_DIFFERENCES {
        match *path {
            [key] => {
                drop(run.remove(key));
            }
            [parent, key] => {
                if let Some(value) = run.get_mut(parent).and_then(Json::as_object_mut) {
                    drop(value.remove(key));
                }
            }
            _ => unreachable!("unexpected difference path"),
        }
    }
    run
}

#[test]
fn state_fixture_hash_and_counts() {
    let proof = parse(PROVENANCE);
    assert_eq!(
        workflow_parity_support::RealCodec.sha256_hex(CORPUS.as_bytes()),
        string(field(field(&proof, "sha256"), "state.json")),
    );
    let fixture = parse(CORPUS);
    let mut counts = BTreeMap::new();
    for group in ["initial", "vocabulary", "settling", "finished"] {
        counts.insert(group, array(field(&fixture, group)).len());
    }
    for step in array(field(&fixture, "updates")) {
        *counts.entry(string(field(step, "group"))).or_default() += 1;
    }
    assert_eq!(
        counts,
        object(field(&proof, "counts"))
            .iter()
            .map(|(group, count)| (group, index(count)))
            .collect::<BTreeMap<_, _>>(),
    );
}

#[test]
fn initial_run_matches_second_persisted_write() {
    let fixture = parse(CORPUS);
    for case in array(field(&fixture, "initial")) {
        let args = field(case, "input");
        let get = |key| field(args, key);
        let run_id = string(get("run_id"));
        let interaction_owner = match string(get("interaction_owner")) {
            "caller" => InteractionOwner::Caller,
            "monitor" => InteractionOwner::Monitor,
            owner => panic!("unexpected interaction owner {owner}"),
        };
        let actual = initial_run(InitialRun {
            run_id,
            definition: object(get("definition")),
            definition_hash: string(get("definition_hash")),
            prompt: string(get("prompt")),
            repo_path: string(get("repo_path")),
            network: get("network").as_bool(),
            now: timestamp(get("now")),
            dependency_tree: object(get("dependency_tree")),
            owner_contracts: object(get("owner_contracts")),
            goal: get("goal").as_str(),
            worktree: get("worktree").as_object(),
            interaction_caller: object(get("interaction_caller")),
            interaction_owner,
            preview_hash: string(get("preview_hash")),
        });
        assert_eq!(&actual, object(field(case, "after")), "{run_id}");
    }
}

#[test]
fn persisted_update_bookkeeping_matches_python() {
    let fixture = parse(CORPUS);
    let documents = array(field(&fixture, "documents"));
    for (number, step) in array(field(&fixture, "updates")).iter().enumerate() {
        let document = |key| object(&documents[index(field(step, key))]);
        let group = string(field(step, "group"));
        let result = finish_update(
            document("before"),
            document("candidate").clone(),
            string(field(step, "event")),
            timestamp(field(step, "now")),
            field(step, "resumed").as_bool().unwrap(),
        );
        if group == "sequence_boundary" {
            // The Stage 2 interface bounds its counter; Python records the
            // unrestricted next value in the same fixture.
            let sequence = document("after").get("sequence").unwrap();
            assert!(sequence.as_int().unwrap().to_i64().is_none());
            assert!(matches!(result, Err(UpdateRefusal::SequenceOutOfRange)));
        } else {
            let Ok(actual) = result else {
                panic!("step {number} ({group}) was refused")
            };
            assert_eq!(
                without_deferred(actual),
                without_deferred(document("after").clone()),
                "step {number} ({group})",
            );
        }
    }
}

#[test]
fn status_and_derived_state_match_python() {
    let fixture = parse(CORPUS);
    for case in array(field(&fixture, "vocabulary")) {
        let value = string(field(case, "status"));
        let parsed = RunStatus::parse(value);
        assert_eq!(
            parsed.is_some(),
            field(case, "known").as_bool().unwrap(),
            "{value}"
        );
        if let Some(status) = parsed {
            assert_eq!(status.as_str(), value);
            assert_eq!(
                status.is_terminal(),
                field(case, "terminal").as_bool().unwrap(),
                "{value}"
            );
            assert_eq!(
                status.is_suspended(),
                field(case, "suspended").as_bool().unwrap(),
                "{value}"
            );
        }
    }
    for case in array(field(&fixture, "settling")) {
        let run = object(field(case, "run"));
        assert_eq!(
            settling(run),
            field(case, "expected").as_bool().unwrap(),
            "{run:?}"
        );
    }
    for case in array(field(&fixture, "finished")) {
        let run = object(field(case, "run"));
        let expected = field(case, "expected");
        assert_eq!(
            qualified_finished_at(run),
            (!expected.is_null()).then_some(expected),
            "{run:?}"
        );
    }
}
