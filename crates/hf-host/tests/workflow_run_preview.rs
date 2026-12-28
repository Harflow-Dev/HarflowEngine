//! Replay ordered preview results and port calls from the pinned Python oracle.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod workflow_snapshot_support;

use std::cell::RefCell;
use std::slice::Iter;

use hf_application::workflow::snapshot::prepare_pinned;
use hf_application::workflow_run::ports::{
    ApprovalContract, ApprovalPlanner, NativeFacts, NativeOwners, NativeParent, RunCodec,
};
use hf_application::workflow_run::preview::{PreviewInput, preview, worktree_allowed};
use hf_domain::workflow::json::{Json, JsonObject};
use hf_domain::workflow::tree::{AccessSummary, DependencyTree, TreeEdge, TreeEntry};
use hf_domain::workflow::vocab::Freedom;
use hf_host::workflow_catalog::HostCodec;
use hf_interfaces::workflow::json_render::{Style, render};
use hf_interfaces::workflow::json_text::{Limits, parse_with};
use hf_interfaces::workflow_run::preview_text;
use workflow_snapshot_support::{object, validator};

const CORPUS: &str = include_str!("fixtures/workflow_p18a/preview.json");
const REPO: &str = "/p18a-preview-repository";

fn corpus() -> Json {
    parse_with(
        CORPUS,
        Limits {
            max_bytes: 1_500_000,
            max_depth: 80,
        },
    )
    .unwrap()
}

fn obj(value: &Json) -> &JsonObject {
    value.as_object().unwrap()
}

fn get<'a>(value: &'a Json, key: &str) -> &'a Json {
    obj(value).get(key).unwrap()
}

fn string(value: &Json) -> &str {
    value.as_str().unwrap()
}

fn field<'a>(value: &'a Json, key: &str) -> &'a str {
    string(get(value, key))
}

fn array(value: &Json) -> &[Json] {
    value.as_array().unwrap()
}

fn network(value: Option<bool>) -> Json {
    value.map_or(Json::Null, Json::Bool)
}

fn pins(value: &Json) -> DependencyTree {
    DependencyTree {
        root_workflow_id: field(value, "root_workflow_id").to_owned(),
        workflows: obj(get(value, "workflows"))
            .iter()
            .map(|(id, entry)| {
                (
                    id.to_owned(),
                    TreeEntry {
                        name: field(entry, "name").to_owned(),
                        revision: get(entry, "revision").clone(),
                        definition_sha256: field(entry, "definition_sha256").to_owned(),
                        definition: obj(get(entry, "definition")).clone(),
                    },
                )
            })
            .collect(),
        edges: array(get(value, "edges"))
            .iter()
            .map(|edge| TreeEdge {
                from: field(edge, "from").to_owned(),
                node_id: field(edge, "node_id").to_owned(),
                to: field(edge, "to").to_owned(),
                orchestrator_mode: field(edge, "orchestrator_mode").to_owned(),
            })
            .collect(),
        access: obj(get(value, "access"))
            .iter()
            .map(|(id, entry)| {
                (
                    id.to_owned(),
                    AccessSummary {
                        max_freedom: Freedom::parse(field(entry, "max_freedom")).unwrap(),
                        network: get(entry, "network").as_bool().unwrap(),
                        backends: array(get(entry, "backends"))
                            .iter()
                            .map(|item| string(item).to_owned())
                            .collect(),
                        depth: usize::try_from(
                            get(entry, "depth").as_int().unwrap().to_i64().unwrap(),
                        )
                        .unwrap(),
                    },
                )
            })
            .collect(),
    }
}

struct Replay<'a> {
    id: &'a str,
    calls: RefCell<Iter<'a, Json>>,
}

impl<'a> Replay<'a> {
    fn answer(&self, kind: &str, args: &[Json]) -> &'a Json {
        let call = self
            .calls
            .borrow_mut()
            .next()
            .unwrap_or_else(|| panic!("{} unexpected {kind} call with {args:?}", self.id));
        let recorded = array(call);
        assert_eq!(string(&recorded[0]), kind, "{} call kind", self.id);
        assert_eq!(
            &recorded[1..recorded.len() - 1],
            args,
            "{} {kind} arguments",
            self.id
        );
        recorded.last().unwrap()
    }
}

impl NativeOwners for Replay<'_> {
    fn adapter(&self, backend: &str) -> Option<NativeFacts> {
        self.answer("adapter", &[Json::text(backend)])
            .as_bool()
            .map(|supports_parallel| NativeFacts { supports_parallel })
    }

    fn eligible(
        &self,
        parent: &NativeParent<'_>,
        candidate: &JsonObject,
        freedom: Freedom,
        requested_network: Option<bool>,
    ) -> Result<Option<String>, String> {
        let parent = object(&[
            ("backend", Json::text(parent.backend)),
            ("model", parent.model.cloned().unwrap_or(Json::Null)),
            (
                "reasoning_effort",
                parent.reasoning_effort.cloned().unwrap_or(Json::Null),
            ),
            ("max_turns", parent.max_turns.cloned().unwrap_or(Json::Null)),
            ("freedom", Json::text(parent.freedom.as_str())),
            ("network", network(parent.network)),
        ]);
        let answer = self.answer(
            "eligible",
            &[
                Json::Object(parent),
                Json::Object(candidate.clone()),
                Json::text(freedom.as_str()),
                network(requested_network),
            ],
        );
        match answer {
            Json::Null => Ok(None),
            Json::Object(_) => Err(field(answer, "text").to_owned()),
            reason => Ok(Some(string(reason).to_owned())),
        }
    }
}

impl ApprovalPlanner for Replay<'_> {
    fn plan(&self, candidate: &JsonObject, freedom: Freedom) -> Result<ApprovalContract, String> {
        let answer = self.answer(
            "approval",
            &[
                Json::Object(candidate.clone()),
                Json::text(freedom.as_str()),
            ],
        );
        if let Some(error) = answer.as_str() {
            return Err(error.to_owned());
        }
        Ok(ApprovalContract {
            enabled: get(answer, "caller_approvals").as_bool().unwrap(),
            scope: get(answer, "approval_scope").as_str().map(str::to_owned),
            transport: get(answer, "approval_transport")
                .as_str()
                .map(str::to_owned),
        })
    }
}

fn replay(case: &Json) {
    let id = field(case, "id");
    let name = field(case, "name");
    let tree = pins(get(case, "tree"));
    let snapshot = prepare_pinned(
        &validator(),
        &HostCodec,
        name,
        obj(get(case, "definition")),
        get(case, "overrides").as_object(),
        &tree,
    )
    .unwrap_or_else(|error| panic!("{id} pin preparation: {error:?}"));
    let replay = Replay {
        id,
        calls: RefCell::new(array(get(case, "calls")).iter()),
    };
    let expected = get(case, "expected");
    let placeholder = object(&[]);
    let requested = get(case, "worktree_requested").as_bool().unwrap();
    let worktree = requested.then(|| {
        if expected.is_null() {
            &placeholder
        } else {
            obj(get(expected, "worktree"))
        }
    });
    if field(case, "group") == "worktree" {
        assert_eq!(
            worktree_allowed(snapshot.dependency_tree()),
            !expected.is_null(),
            "{id}"
        );
    }
    let result = preview(
        &HostCodec,
        &replay,
        &replay,
        PreviewInput {
            name,
            snapshot: &snapshot,
            resolved_repo: REPO,
            network: get(case, "network").as_bool(),
            worktree,
        },
    );
    match (result, get(case, "refusal").as_str()) {
        (Ok(actual), None) => assert_eq!(
            render(&Json::Object(actual), Style::Line),
            render(expected, Style::Line),
            "{id} preview value and key order"
        ),
        (Err(error), Some(reason)) => assert_eq!(preview_text::render(&error), reason, "{id}"),
        (Ok(_), Some(reason)) => panic!("{id} unexpectedly accepted, expected {reason}"),
        (Err(error), None) => panic!(
            "{id} unexpectedly refused: {}",
            preview_text::render(&error)
        ),
    }
    assert_eq!(
        replay.calls.borrow().len(),
        0,
        "{id} unconsumed oracle calls"
    );
}

#[test]
fn previews_match_the_pinned_python_oracle() {
    let fixture = corpus();
    for case in array(get(&fixture, "cases")) {
        replay(case);
    }
}

#[test]
fn candidate_keys_match_python_with_all_settings_present() {
    let fixture = corpus();
    for pair in array(get(&fixture, "keys")) {
        let pair = array(pair);
        assert_eq!(HostCodec.candidate_key(obj(&pair[0])), string(&pair[1]));
    }
}
