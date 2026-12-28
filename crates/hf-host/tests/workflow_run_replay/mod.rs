use std::collections::{BTreeMap, BTreeSet};

use super::{
    CORPUS, Json, PROVENANCE, apply, array, at, base, decode, expectation, fixture_path, index,
    input_bytes, parse, qualify_run, reason, reason_text, replace, text,
};
use crate::workflow_parity_support::RealCodec;
use hf_application::workflow::ports::DefinitionCodec;

const PARTS: &[&[&str]] = &[
    &["kinds_1"],
    &["kinds_2"],
    &["kinds_3"],
    &[
        "bounds",
        "caller",
        "closed_sets",
        "custom",
        "deferred",
        "envelope",
        "history",
        "ledger",
        "limits",
        "order_steps",
        "order_tables",
        "required",
        "steering_receipts",
        "timestamps",
        "valid",
    ],
];

pub(super) fn verify_parts() {
    let proof = parse(PROVENANCE);
    assert_eq!(
        RealCodec.sha256_hex(CORPUS.as_bytes()),
        text(at(at(&proof, "sha256"), "decode.json")),
    );
    let groups = at(&proof, "counts").as_object().unwrap();
    let mut assigned = BTreeSet::new();
    for group in PARTS.iter().flat_map(|part| part.iter().copied()) {
        assert!(assigned.insert(group), "duplicate group {group}");
    }
    assert_eq!(assigned, groups.keys().collect::<BTreeSet<_>>());
    let fixture = parse(CORPUS);
    let mut actual = BTreeMap::new();
    for case in array(at(&fixture, "cases")).iter().map(array) {
        *actual.entry(text(&case[0])).or_insert(0) += 1;
    }
    for (group, entries) in at(&fixture, "matrix").as_object().unwrap().iter() {
        *actual.entry(group).or_insert(0) += array(entries).len();
    }
    assert_eq!(
        actual,
        groups
            .iter()
            .map(|(group, count)| (group, index(count)))
            .collect::<BTreeMap<_, _>>()
    );
}

struct Case<'a, 'b> {
    group: &'a str,
    base_name: &'a str,
    source: &'b str,
    edits: &'b [Json],
    reason_id: &'b Json,
    difference: &'b Json,
    raw: &'b Json,
}

struct Replay<'a> {
    fixture: &'a Json,
    paths: Vec<Vec<Json>>,
    documents: BTreeMap<&'a str, Json>,
    counts: BTreeMap<&'a str, usize>,
    failures: Vec<String>,
}

impl<'a> Replay<'a> {
    fn new(fixture: &'a Json) -> Self {
        Self {
            fixture,
            paths: (0..array(at(fixture, "paths")).len())
                .map(|id| fixture_path(fixture, &Json::int(i64::try_from(id).unwrap())))
                .collect(),
            documents: BTreeMap::new(),
            counts: BTreeMap::new(),
            failures: Vec::new(),
        }
    }

    fn case(&mut self, case: Case<'a, '_>) {
        let Case {
            group,
            base_name,
            source,
            edits,
            reason_id,
            difference,
            raw,
        } = case;
        let count = self.counts.entry(group).or_default();
        *count += 1;
        let document = self
            .documents
            .entry(base_name)
            .or_insert_with(|| base(self.fixture, base_name));
        let mut undo = Vec::with_capacity(edits.len());
        let mut byte_route = count.is_multiple_of(100)
            || matches!(group, "envelope" | "bounds" | "deferred" | "order_steps")
            || !raw.is_null()
            || difference
                .as_array()
                .is_some_and(|args| index(&args[0]) == 2);
        for spec in edits.iter().map(array) {
            let path = &self.paths[index(&spec[0])];
            let op = text(&spec[1]);
            byte_route |= path.first().and_then(Json::as_str) != Some("run")
                || matches!(op, "overflow" | "surrogate");
            undo.push(apply(document, path, op, &spec[2]));
        }
        let expected = expectation(&reason(self.fixture, &self.paths, reason_id), difference);
        let result = if byte_route {
            through_decode(document, source, raw)
        } else {
            qualify_run(at(document, "run").as_object().unwrap(), source)
                .map_err(|reason| ("workflow_run_incompatible", reason_text::render(&reason)))
        };
        for (path, previous) in undo.into_iter().rev() {
            drop(replace(document, path, previous));
        }
        let matches = match (&expected, &result) {
            (None, Ok(())) => true,
            (Some((code, message)), Err((actual_code, actual_message))) => {
                (code.is_empty() || code == actual_code)
                    && message
                        .as_ref()
                        .is_none_or(|message| message == actual_message)
            }
            _ => false,
        };
        if !matches {
            self.failures.push(format!(
                "{group} case {count}: expected {expected:?}, got {result:?}"
            ));
        }
    }
}

fn through_decode(document: &Json, source: &str, raw: &Json) -> Result<(), (&'static str, String)> {
    match decode(source, &input_bytes(document, raw)) {
        Ok(run) => {
            assert_eq!(at(document, "run").as_object(), Some(&run));
            Ok(())
        }
        Err(error) => {
            assert_eq!(error.run_id, source);
            Err((error.code.as_str(), error.message))
        }
    }
}

fn replay(part: usize) {
    let fixture = parse(CORPUS);
    let proof = parse(PROVENANCE);
    let groups = PARTS[part];
    let mut replay = Replay::new(&fixture);
    for case in array(at(&fixture, "cases")).iter().map(array) {
        let group = text(&case[0]);
        if groups.contains(&group) {
            replay.case(Case {
                group,
                base_name: text(&case[1]),
                source: text(&case[2]),
                edits: array(&case[3]),
                reason_id: &case[4],
                difference: &case[5],
                raw: &case[6],
            });
        }
    }
    for (group, entries) in at(&fixture, "matrix").as_object().unwrap().iter() {
        if groups.contains(&group) {
            for entry in array(entries).iter().map(array) {
                let edit = Json::Array(vec![entry[0].clone(), Json::text("set"), entry[1].clone()]);
                replay.case(Case {
                    group,
                    base_name: "rich",
                    source: "sample",
                    edits: &[edit],
                    reason_id: &entry[2],
                    difference: &Json::Null,
                    raw: &Json::Null,
                });
            }
        }
    }
    for group in groups {
        assert_eq!(
            replay.counts.remove(group),
            Some(index(at(at(&proof, "counts"), group))),
            "{group}"
        );
    }
    assert!(replay.counts.is_empty(), "{:?}", replay.counts);
    assert!(replay.failures.is_empty(), "{}", replay.failures.join("\n"));
}

#[test]
fn qualify_kinds_first_part() {
    replay(0);
}

#[test]
fn qualify_kinds_second_part() {
    replay(1);
}

#[test]
fn qualify_kinds_third_part() {
    replay(2);
}

#[test]
fn qualify_named_and_order_cases() {
    replay(3);
}
