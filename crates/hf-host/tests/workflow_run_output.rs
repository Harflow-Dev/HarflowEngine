//! Ordered workflow output comparisons with the pinned Python read functions.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;

use hf_application::workflow::ports::DefinitionCodec;
use hf_application::workflow_run::meta::run_meta;
use hf_domain::workflow::json::{Json, JsonObject};
use hf_domain::workflow_run::qualify::qualify_run;
use hf_interfaces::workflow::json_render::{Style, ascii_dumps_len, render};
use hf_interfaces::workflow::json_text::{Limits, parse_with};
use hf_interfaces::workflow_run::{
    OutputRefusal,
    compact::compact,
    detail::detail,
    fields::{Vocabulary, project_run, validate_fields},
    header::run_header,
    history::history_page,
    status::{LiveAdditions, read_document, status_document},
};

mod workflow_parity_support;
use workflow_parity_support::RealCodec;

const CORPUS: &str = include_str!("fixtures/workflow_p18a/output.json");
const PROVENANCE: &str = include_str!("fixtures/workflow_p18a/PROVENANCE-output.json");
const DIFFERENCES: &[(&str, &str)] = &[
    ("7", "omit Python's field-name suggestions"),
    (
        "10",
        "refuse the BOM-prefixed detail cursor accepted by Python",
    ),
];

fn parse(text: &str) -> Json {
    parse_with(
        text,
        Limits {
            max_bytes: 1_500_000,
            max_depth: 80,
        },
    )
    .unwrap()
}

fn object(value: &Json) -> &JsonObject {
    value.as_object().unwrap()
}

fn field<'a>(value: &'a Json, key: &str) -> &'a Json {
    object(value).get(key).unwrap()
}

fn array(value: &Json) -> &[Json] {
    value.as_array().unwrap()
}

fn string(value: &Json) -> &str {
    value.as_str().unwrap()
}

fn integer(value: &Json) -> i64 {
    value.as_int().unwrap().to_i64().unwrap()
}

fn count(value: &Json) -> usize {
    usize::try_from(integer(value)).unwrap()
}

fn expand(value: &Json) -> Json {
    match value {
        Json::Object(map) => {
            if let Some(recipe) = map.get("$repeat") {
                let args = array(recipe);
                return Json::Str(string(&args[0]).repeat(count(&args[1])));
            }
            if let Some(recipe) = map.get("$rows") {
                let args = array(recipe);
                let template = expand(&args[0]);
                return Json::Array(
                    (0..count(&args[1]))
                        .map(|index| {
                            let mut row = object(&template).clone();
                            for (key, value) in object(&args[0]).iter() {
                                if let Some(prefix) =
                                    value.as_str().filter(|text| text.starts_with("row-"))
                                {
                                    row.insert(key, Json::Str(format!("{prefix}{index}")));
                                }
                            }
                            Json::Object(row)
                        })
                        .collect(),
                );
            }
            let mut result = JsonObject::new();
            for (key, value) in map.iter() {
                result.insert(key, expand(value));
            }
            Json::Object(result)
        }
        Json::Array(values) => Json::Array(values.iter().map(expand).collect()),
        _ => value.clone(),
    }
}

fn merged(base: &JsonObject, edits: &Json) -> JsonObject {
    let mut result = base.clone();
    for (key, value) in object(&expand(edits)).iter() {
        result.insert(key, value.clone());
    }
    result
}

fn document(base: &JsonObject, edits: &Json) -> JsonObject {
    let result = merged(base, edits);
    qualify_run(&result, string(result.get("workflow_run_id").unwrap())).unwrap();
    result
}

fn assert_ascii_length(value: &Json) {
    assert_eq!(ascii_dumps_len(value), render(value, Style::Line).len());
}

fn replay(
    groups: &[&str],
    compare: impl Fn(&str, &JsonObject, &Json, &[Json]) -> Result<Json, OutputRefusal>,
) {
    let fixture = parse(CORPUS);
    let base = object(field(&fixture, "base"));
    for case in array(field(&fixture, "cases")) {
        let group = string(field(case, "group"));
        if !groups.contains(&group) {
            continue;
        }
        let label = string(field(case, "label"));
        let args = array(field(case, "args"));
        let edits = field(case, "edits");
        // A history case holds one edit per run, every other case a single edit.
        match expand(edits) {
            Json::Array(runs) => runs
                .iter()
                .for_each(|run| assert_ascii_length(&Json::Object(merged(base, run)))),
            _ => assert_ascii_length(&Json::Object(merged(base, edits))),
        }
        assert_ascii_length(&Json::Array(args.to_vec()));
        let actual = compare(group, base, edits, args);
        if group == "detail_bom" {
            assert_eq!(
                integer(field(case, "difference")).to_string(),
                DIFFERENCES[1].0
            );
            assert!(
                object(case).contains_key("sha256"),
                "Python accepts BOM cursors"
            );
            assert_eq!(
                actual.unwrap_err().0,
                "Invalid or stale workflow detail cursor"
            );
            continue;
        }
        if let Some(reason) = object(case).get("error") {
            assert_eq!(actual.unwrap_err().0, string(reason), "{group}/{label}");
        } else {
            let actual = actual.unwrap();
            let text = render(&actual, Style::Line);
            assert_eq!(ascii_dumps_len(&actual), text.len(), "{group}/{label}");
            if let Some(example) = object(case).get("example") {
                assert_eq!(text, render(example, Style::Line), "{group}/{label}");
            }
            assert_eq!(
                RealCodec.sha256_hex(text.as_bytes()),
                string(field(case, "sha256")),
                "{group}/{label}: ordered output differs"
            );
        }
    }
}

#[test]
fn output_fixture_hash_and_counts() {
    let proof = parse(PROVENANCE);
    assert_eq!(
        RealCodec.sha256_hex(CORPUS.as_bytes()),
        string(field(field(&proof, "sha256"), "output.json"))
    );
    for (id, reason) in DIFFERENCES {
        assert!(
            object(field(&proof, "differences")).contains_key(id),
            "{reason}"
        );
    }
    let fixture = parse(CORPUS);
    let mut counts = BTreeMap::new();
    for case in array(field(&fixture, "cases")) {
        *counts.entry(string(field(case, "group"))).or_insert(0) += 1;
    }
    assert_eq!(
        counts,
        object(field(&proof, "counts"))
            .iter()
            .map(|(key, value)| (key, count(value)))
            .collect::<BTreeMap<_, _>>()
    );
}

#[test]
fn compact_and_header_match_python() {
    replay(
        &[
            "compact",
            "compact_budget",
            "compact_limits",
            "recovery",
            "header",
        ],
        |group, base, edits, _| {
            let run = document(base, edits);
            let result = if group == "header" {
                run_header(&RealCodec, &run)
            } else {
                compact(&RealCodec, &run)
            };
            Ok(Json::Object(result))
        },
    );
}

#[test]
fn history_matches_python() {
    replay(&["history"], |_, base, edits, args| {
        let runs: Vec<_> = array(&expand(edits))
            .iter()
            .map(|edit| document(base, edit))
            .collect();
        history_page(&RealCodec, &runs, integer(&args[0]), integer(&args[1])).map(Json::Object)
    });
}

#[test]
fn detail_matches_python() {
    replay(
        &["detail", "detail_absent", "detail_bom"],
        |_, base, edits, args| {
            detail(
                &hf_host::workflow_catalog::HostCodec,
                &document(base, edits),
                string(&args[0]),
                args[1].as_str(),
                integer(&args[2]),
            )
            .map(Json::Object)
        },
    );
}

#[test]
fn live_status_matches_python() {
    replay(&["status"], |_, base, edits, args| {
        let additions = LiveAdditions {
            on_demand: args[0].as_object(),
            approval_summary: &args[1],
            waiting: args[2].as_object(),
            checkpoint_id: args[3].as_str(),
            interaction: object(&args[4]),
            messages: &args[5],
        };
        Ok(Json::Object(
            status_document(&document(base, edits), &additions)
                .unwrap_or_else(|error| panic!("missing {}", error.0)),
        ))
    });
}

#[test]
fn field_selection_matches_python() {
    replay(&["fields", "project"], |group, base, edits, args| {
        if group == "fields" {
            let vocabulary = if string(&args[0]) == "run header" {
                Vocabulary::RunHeader
            } else {
                Vocabulary::RunStatus
            };
            return validate_fields(&args[1], vocabulary)
                .map(|selected| Json::Array(selected.into_iter().map(Json::Str).collect()));
        }
        let run = document(base, edits);
        let item = if args[1].as_bool().unwrap() {
            run_header(&RealCodec, &run)
        } else {
            compact(&RealCodec, &run)
        };
        let selected = array(&args[0])
            .iter()
            .map(|item| string(item).to_owned())
            .collect();
        Ok(Json::Object(project_run(&item, &selected)))
    });
}

#[test]
fn metadata_matches_python() {
    replay(&["meta"], |_, base, edits, _| {
        let meta = run_meta(&RealCodec, &document(base, edits));
        let mut output = JsonObject::new();
        output.insert(
            "workflow_id",
            meta.workflow_id.map_or(Json::Null, Json::Str),
        );
        output.insert("repo_path", Json::Str(meta.repo_path));
        output.insert("name_folded", Json::Str(meta.name_folded));
        output.insert("is_root", Json::Bool(meta.is_root));
        Ok(Json::Object(output))
    });
}

#[test]
fn invalid_resets_are_refused_before_output() {
    replay(&["reset_qualification"], |_, base, edits, _| {
        let run = merged(base, edits);
        Ok(Json::Bool(qualify_run(&run, "sample").is_ok()))
    });
}

#[test]
fn read_document_matches_python_store() {
    replay(&["read_document"], |_, base, edits, _| {
        Ok(Json::Object(read_document(&document(base, edits))))
    });
}

#[test]
fn missing_live_additions_are_refused() {
    let fixture = parse(CORPUS);
    let base = object(field(&fixture, "base"));
    let empty = JsonObject::new();
    let mut additions = LiveAdditions {
        on_demand: None,
        approval_summary: &Json::Null,
        waiting: None,
        checkpoint_id: None,
        interaction: &empty,
        messages: &Json::Null,
    };
    assert_eq!(
        status_document(base, &additions).err().unwrap().0,
        "on_demand"
    );
    additions.on_demand = Some(&empty);
    for edits in [
        r#"{"dependency_tree":{"root_workflow_id":"sample","workflows":{}}}"#,
        r#"{"activations":[{"id":"execution","node_id":"node","role":"worker","status":"running","created_at":1,"tasks":[],"invocation":{"child_workflow_run_id":"child"}}]}"#,
    ] {
        let run = document(base, &parse(edits));
        assert_eq!(
            status_document(&run, &additions).err().unwrap().0,
            "waiting"
        );
    }
}
