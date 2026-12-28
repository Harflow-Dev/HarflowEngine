//! Ordered workflow output comparisons with the pinned Python read functions.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;

use hf_application::workflow::ports::DefinitionCodec;
use hf_application::workflow_run::meta::run_meta;
use hf_domain::workflow::json::{Json, JsonObject};
use hf_domain::workflow_run::qualify::qualify_run;
use hf_interfaces::workflow::json_render::{Style, render};
use hf_interfaces::workflow::json_text::{Limits, parse_with};
use hf_interfaces::workflow_run::{
    OutputRefusal,
    compact::compact,
    detail::detail,
    fields::{Vocabulary, project_run, validate_fields},
    header::run_header,
    history::history_page,
    status::{LiveAdditions, status_document},
};

mod workflow_parity_support;
use workflow_parity_support::RealCodec;

const CORPUS: &str = include_str!("fixtures/workflow_p18a/output.json");
const PROVENANCE: &str = include_str!("fixtures/workflow_p18a/PROVENANCE-output.json");
const FIELD_HINT_DIFFERENCE: &str = "7";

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
        let actual = compare(group, base, edits, args);
        if let Some(reason) = object(case).get("error") {
            assert_eq!(actual.unwrap_err().0, string(reason), "{group}/{label}");
        } else {
            let text = render(&actual.unwrap(), Style::Line);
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
    assert!(
        object(field(&proof, "differences"))
            .get(FIELD_HINT_DIFFERENCE)
            .is_some()
    );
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
    replay(&["detail", "detail_absent"], |_, base, edits, args| {
        detail(
            &hf_host::workflow_catalog::HostCodec,
            &document(base, edits),
            string(&args[0]),
            args[1].as_str(),
            integer(&args[2]),
        )
        .map(Json::Object)
    });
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
        Ok(Json::Object(status_document(
            &document(base, edits),
            &additions,
        )))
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
