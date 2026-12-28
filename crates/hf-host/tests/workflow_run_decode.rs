//! Replay the pinned Python run-document oracle through the host codec.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use hf_domain::workflow::json::Json;
use hf_domain::workflow_run::qualify::qualify_run;
use hf_host::workflow_runs::{decode, encode};
use hf_interfaces::workflow::json_render::{Style, render};
use hf_interfaces::workflow::json_text::{Limits, parse_with};
use hf_interfaces::workflow_run::reason_text;

mod workflow_parity_support;

const CORPUS: &str = include_str!("fixtures/workflow_p18a/decode.json");
const PROVENANCE: &str = include_str!("fixtures/workflow_p18a/PROVENANCE.json");

struct Difference {
    row: i64,
    selector: &'static str,
    code: &'static str,
    message: &'static str,
}

// Section 6 differences applicable to Stage 1. Each case selects a single row.
const DIFFERENCES: &[Difference] = &[
    Difference {
        row: 1,
        selector: "bytes",
        code: "",
        message: "",
    },
    Difference {
        row: 1,
        selector: "depth",
        code: "",
        message: "",
    },
    Difference {
        row: 2,
        selector: "path",
        code: "workflow_run_incompatible",
        message: "Unsupported ",
    },
    Difference {
        row: 6,
        selector: "surrogate",
        code: "workflow_run_incompatible",
        message: "Lone surrogate in the stored document",
    },
    Difference {
        row: 6,
        selector: "exception",
        code: "workflow_run_incompatible",
        message: "",
    },
    Difference {
        row: 9,
        selector: "utf8",
        code: "workflow_run_incompatible",
        message: "The stored document is not valid UTF-8",
    },
    Difference {
        row: 9,
        selector: "syntax",
        code: "workflow_run_incompatible",
        message: "Malformed stored document at byte 0",
    },
    Difference {
        row: 9,
        selector: "bom",
        code: "workflow_run_incompatible",
        message: "Malformed stored document at byte 0",
    },
    Difference {
        row: 9,
        selector: "integer",
        code: "workflow_run_incompatible",
        message: "Exceeds the limit (4300 digits) for integer string conversion: value has 4301 digits; use sys.set_int_max_str_digits() to increase the limit",
    },
];

fn parse(text: &str) -> Json {
    parse_with(
        text,
        Limits {
            max_bytes: usize::MAX,
            max_depth: 4096,
        },
    )
    .expect("valid fixture JSON")
}

fn at<'a>(value: &'a Json, key: &str) -> &'a Json {
    value.as_object().unwrap().get(key).unwrap()
}

fn array(value: &Json) -> &[Json] {
    value.as_array().unwrap()
}

fn text(value: &Json) -> &str {
    value.as_str().unwrap()
}

fn integer(value: &Json) -> i64 {
    value.as_int().unwrap().to_i64().unwrap()
}

fn index(value: &Json) -> usize {
    usize::try_from(integer(value)).unwrap()
}

fn unpack(value: &Json) -> Json {
    match value {
        Json::Array(items) => Json::Array(items.iter().map(unpack).collect()),
        Json::Object(object) if object.contains_key("$repeat") => {
            let args = array(object.get("$repeat").unwrap());
            Json::text(&text(&args[0]).repeat(index(&args[1])))
        }
        Json::Object(object) => Json::Object(hf_domain::workflow::json::JsonObject::from_entries(
            object
                .iter()
                .map(|(key, value)| (key.to_owned(), unpack(value)))
                .collect(),
        )),
        _ => value.clone(),
    }
}

fn location<'a>(mut document: &'a mut Json, path: &[Json]) -> &'a mut Json {
    for key in path {
        document = match key.as_str() {
            Some(key) => document.as_object_mut().unwrap().get_mut(key).unwrap(),
            None => &mut document.as_array_mut().unwrap()[index(key)],
        };
    }
    document
}

fn replace(document: &mut Json, path: &[Json], value: Option<Json>) -> Option<Json> {
    let Some((leaf, parents)) = path.split_last() else {
        return Some(std::mem::replace(document, value.unwrap()));
    };
    let parent = location(document, parents);
    match (leaf.as_str(), value) {
        (Some(key), Some(value)) => {
            let object = parent.as_object_mut().unwrap();
            if let Some(previous) = object.get_mut(key) {
                Some(std::mem::replace(previous, value))
            } else {
                object.insert(key, value);
                None
            }
        }
        (Some(key), None) => parent.as_object_mut().unwrap().remove(key),
        (None, Some(value)) => Some(std::mem::replace(
            &mut parent.as_array_mut().unwrap()[index(leaf)],
            value,
        )),
        (None, None) => Some(parent.as_array_mut().unwrap().remove(index(leaf))),
    }
}

fn apply<'a>(
    document: &mut Json,
    path: &'a [Json],
    op: &str,
    value: &Json,
) -> (&'a [Json], Option<Json>) {
    if op == "delete" {
        // Restore the parent to preserve the deleted entry's position.
        let parents = &path[..path.len() - 1];
        let previous = location(document, parents).clone();
        drop(replace(document, path, None));
        return (parents, Some(previous));
    }
    let value = match op {
        "overflow" => Json::text("__p18a_nonfinite__"),
        "surrogate" => Json::text("__p18a_surrogate__"),
        "set" => unpack(value),
        _ => panic!("unknown operation {op}"),
    };
    (path, replace(document, path, Some(value)))
}

fn input_bytes(document: &Json, raw: &Json) -> Vec<u8> {
    if raw.is_null() {
        return render(document, Style::Line)
            .replace("\"__p18a_nonfinite__\"", "1e999")
            .replace("\"__p18a_surrogate__\"", "\"\\ud800\"")
            .into_bytes();
    }
    let args = array(raw);
    match text(&args[0]) {
        "hex" => text(&args[1])
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect(),
        "bom" => {
            let mut bytes = vec![0xef, 0xbb, 0xbf];
            bytes.extend(render(document, Style::Line).bytes());
            bytes
        }
        "digits" => vec![b'1'; index(&args[1])],
        "pad" => {
            let mut bytes = render(document, Style::Line).into_bytes();
            assert!(bytes.len() <= index(&args[1]));
            bytes.resize(index(&args[1]), b' ');
            bytes
        }
        mode => panic!("unknown byte mode {mode}"),
    }
}

fn expectation(reason: &Json, difference: &Json) -> Option<(&'static str, Option<String>)> {
    if difference.is_null() {
        return reason
            .as_str()
            .map(|reason| ("workflow_run_incompatible", Some(reason.to_owned())));
    }
    let args = array(difference);
    let row = integer(&args[0]);
    let selector = text(&args[1]);
    let entry = DIFFERENCES
        .iter()
        .find(|entry| {
            entry.row == row
                && (entry.selector == selector || (row == 2 && selector.starts_with("run.")))
        })
        .expect("registered deliberate difference");
    let message = match row {
        2 => Some(format!("{}{selector}", entry.message)),
        6 if args.len() == 3 => Some(text(&args[2]).to_owned()),
        1 | 6 if entry.message.is_empty() => None,
        _ => Some(entry.message.to_owned()),
    };
    Some((entry.code, message))
}

fn fixture_path(fixture: &Json, id: &Json) -> Vec<Json> {
    let nodes = array(at(fixture, "nodes"));
    let mut node = &array(at(fixture, "paths"))[index(id)];
    let mut path = Vec::new();
    while !node.is_null() {
        let entry = array(&nodes[index(node)]);
        path.push(entry[1].clone());
        node = &entry[0];
    }
    path.reverse();
    path
}

fn base(fixture: &Json, name: &str) -> Json {
    let mut document = at(fixture, "rich").clone();
    if name != "rich" {
        let run = document.as_object_mut().unwrap().get_mut("run").unwrap();
        let additions = at(at(fixture, "base_additions"), name).as_object().unwrap();
        for (key, value) in additions.iter() {
            run.as_object_mut().unwrap().insert(key, value.clone());
        }
    }
    document
}

fn reason(fixture: &Json, paths: &[Vec<Json>], id: &Json) -> Json {
    let value = &array(at(fixture, "reasons"))[index(id)];
    if value.as_int().is_none() {
        return value.clone();
    }
    let path = &paths[index(value)];
    let mut message = String::from("Malformed run");
    for key in &path[1..] {
        if let Some(key) = key.as_str() {
            message.push('.');
            message.push_str(key);
        } else {
            message.push_str(&format!("[{}]", index(key)));
        }
    }
    Json::text(&message)
}

mod workflow_run_replay;

#[test]
fn corpus_parts_cover_fixture() {
    workflow_run_replay::verify_parts();
}

#[test]
fn encode_round_trips_the_rich_oracle_document() {
    let fixture = parse(CORPUS);
    let document = at(&fixture, "rich");
    let run = at(document, "run").as_object().unwrap();
    let bytes = encode("sample", run).unwrap_or_else(|error| panic!("{}", error.message));
    let decoded = decode("sample", &bytes).unwrap_or_else(|error| panic!("{}", error.message));
    assert_eq!(&decoded, run);
}
