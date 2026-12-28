use hf_application::backend_stream::BackendStreamPolicy;
use hf_domain::{
    stream_observation::{DiagnosticSource, ExitObservation, ResetAt, StreamAccumulator},
    workflow::json::{Json, JsonObject},
};
use hf_interfaces::{
    stream_drain::{LineParser, StreamDrain},
    workflow::json_text::parse,
};
use std::{collections::BTreeMap, ops::Range};

pub fn field<'a>(value: &'a Json, key: &str) -> &'a Json {
    value.as_object().unwrap().get(key).unwrap()
}

fn object<'a>(entries: impl IntoIterator<Item = (&'a str, Json)>) -> Json {
    Json::Object(JsonObject::from_entries(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    ))
}

fn canonical(value: Json) -> Json {
    match value {
        Json::Array(items) => Json::Array(items.into_iter().map(canonical).collect()),
        Json::Object(fields) => {
            let sorted: BTreeMap<_, _> = fields
                .iter()
                .map(|(key, value)| (key.to_owned(), canonical(value.clone())))
                .collect();
            Json::Object(JsonObject::from_entries(sorted.into_iter().collect()))
        }
        scalar => scalar,
    }
}

fn number(value: impl ToString) -> Json {
    parse(&value.to_string()).unwrap()
}

fn facts(acc: &StreamAccumulator) -> Json {
    let diagnostic = acc.failure_diagnostic.as_ref().map_or(Json::Null, |diag| {
        let mut fields = vec![
            ("category", Json::text(diag.category)),
            ("reason", Json::text(diag.reason)),
            (
                "source",
                Json::text(match diag.source {
                    DiagnosticSource::Stderr => "stderr",
                    DiagnosticSource::Stream(name) => name,
                }),
            ),
        ];
        if let Some(reset) = &diag.reset_at {
            fields.push((
                "reset_at",
                match reset {
                    ResetAt::Text(text) => Json::text(text),
                    ResetAt::Number(text) => parse(&text.0).unwrap(),
                },
            ));
        }
        object(fields)
    });
    let usage = acc.usage.as_ref().map_or(Json::Null, |usage| {
        object(
            usage
                .tokens
                .iter()
                .map(|(key, count)| (key.as_str(), number(count)))
                .chain(
                    usage
                        .other
                        .iter()
                        .map(|(key, raw)| (key.as_str(), parse(&raw.0).unwrap())),
                ),
        )
    });
    object([
        (
            "session_id",
            acc.session_id.as_deref().map_or(Json::Null, Json::text),
        ),
        (
            "summary",
            acc.summary.as_deref().map_or(Json::Null, Json::text),
        ),
        ("is_error", acc.is_error.map_or(Json::Null, Json::Bool)),
        ("num_turns", acc.num_turns.map_or(Json::Null, number)),
        ("usage", usage),
        ("notices", Json::texts(&acc.notices)),
        ("saw_final_message", Json::Bool(acc.saw_final_message)),
        ("error_result_seen", Json::Bool(acc.error_result_seen)),
        ("failure_diagnostic", diagnostic),
        ("unparsable_lines", number(acc.unparsable_lines)),
        ("result_count", number(acc.result_count)),
        ("turn_open", Json::Bool(acc.turn_open)),
        (
            "denials",
            Json::Array(
                acc.denials
                    .iter()
                    .map(|denial| parse(&denial.body.0).unwrap())
                    .collect(),
            ),
        ),
    ])
}

fn stdout(step: &JsonObject) -> Vec<u8> {
    let pad = step
        .get("pad")
        .map_or(0, |n| n.as_int().unwrap().text().parse::<usize>().unwrap());
    let mut bytes = vec![b' '; pad];
    if let Some(text) = step.get("out") {
        bytes.extend_from_slice(text.as_str().unwrap().as_bytes());
    } else {
        let hex = step.get("hex").unwrap().as_str().unwrap();
        assert_eq!(hex.len() % 2, 0);
        bytes.extend(
            (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()),
        );
    }
    bytes.push(b'\n');
    bytes
}

pub const EXITS: [(&str, ExitObservation); 5] = [
    ("0", ExitObservation::Code(0)),
    ("1", ExitObservation::Code(1)),
    ("3", ExitObservation::Code(3)),
    ("signal", ExitObservation::Signal(9)),
    ("none", ExitObservation::Unobserved),
];

pub fn replay<P: LineParser + Default>(
    case: &Json,
    policy: &impl BackendStreamPolicy,
) -> (Json, Option<(usize, Range<u64>)>) {
    let mut drain = StreamDrain::<P>::default();
    let mut fault = None;
    let mut offset = 0;
    let rows = field(case, "steps")
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(index, step)| {
            let step = step.as_object().unwrap();
            if let Some(line) = step.get("err") {
                let line = line.as_str().unwrap();
                return object([(
                    "diagnostic",
                    Json::Bool(
                        !line
                            .trim_matches(hf_domain::text::py_is_whitespace)
                            .is_empty()
                            && drain.feed_stderr_line(line),
                    ),
                )]);
            }
            let bytes = stdout(step);
            let (used, line) = drain.feed(&bytes);
            assert_eq!(used, bytes.len());
            let range = offset..offset + used as u64;
            offset = range.end;
            if fault.is_none()
                && let Some(rejected) = drain.fault()
            {
                assert_eq!(rejected, range);
                fault = Some((index, rejected));
            }
            line.map_or(Json::Null, |line| {
                assert_eq!(line.range, range);
                object([
                    (
                        "events",
                        Json::Array(
                            line.events
                                .iter()
                                .map(|event| parse(&event.to_string()).unwrap())
                                .collect(),
                        ),
                    ),
                    ("omitted", number(line.omitted)),
                    ("diagnostic", Json::Bool(line.diagnostic)),
                ])
            })
        })
        .collect();
    assert!(drain.finish().is_none());
    let acc = drain.facts();
    (
        object([
            ("rows", Json::Array(rows)),
            ("facts", facts(acc)),
            (
                "status",
                object(
                    EXITS.map(|(key, exit)| (key, Json::text(policy.classify(acc, exit).as_str()))),
                ),
            ),
            (
                "continuation",
                object(EXITS.map(|(key, exit)| {
                    (
                        key,
                        policy
                            .continuation_reason(acc, exit)
                            .map_or(Json::Null, Json::text),
                    )
                })),
            ),
        ]),
        fault,
    )
}

pub fn compare(
    python: Json,
    actual: Json,
    difference: Option<impl FnOnce(&mut Json)>,
) -> Vec<String> {
    let expected = if let Some(apply) = difference {
        let mut expected = python.clone();
        apply(&mut expected);
        if canonical(expected.clone()) == canonical(python.clone())
            || canonical(actual.clone()) == canonical(python)
        {
            return vec!["stale difference".to_owned()];
        }
        expected
    } else {
        python
    };
    let mut failures = Vec::new();
    for (key, value) in expected.as_object().unwrap().iter() {
        let got = field(&actual, key);
        if key == "rows" {
            let expected = value.as_array().unwrap();
            let got = got.as_array().unwrap();
            assert_eq!(expected.len(), got.len());
            for (index, (value, got)) in expected.iter().zip(got).enumerate() {
                compare_value(&format!("row {index}"), value, got, &mut failures);
            }
        } else {
            let expected = value.as_object().unwrap();
            let actual = got.as_object().unwrap();
            for (name, value) in expected.iter() {
                if let Some(got) = actual.get(name) {
                    compare_value(&format!("{key}.{name}"), value, got, &mut failures);
                } else {
                    failures.push(format!("{key}.{name}: missing field"));
                }
            }
            for name in actual.keys().filter(|name| !expected.contains_key(name)) {
                failures.push(format!("{key}.{name}: unexpected field"));
            }
        }
    }
    failures
}

fn compare_value(key: &str, expected: &Json, actual: &Json, failures: &mut Vec<String>) {
    if canonical(expected.clone()) != canonical(actual.clone()) {
        failures.push(format!("{key}: expected {expected:?}, got {actual:?}"));
    }
}
