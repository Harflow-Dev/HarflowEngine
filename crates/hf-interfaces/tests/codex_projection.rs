#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use hf_application::backend_stream::StreamDecoder;
use hf_domain::stream_observation::StreamAccumulator;
use hf_interfaces::codex_ndjson::{CodexStreamDecoder, Projected};
use serde_json::{Value, json};

/// `ID_BYTES` in codex_ndjson/ids.rs.
const ID_BUDGET: usize = 1 << 20;
/// `STREAM_LINE_LIMIT` in stream_line.rs.
const OUTPUT_BOUND: usize = 8 << 20;

fn shell(phase: &str, id: &str) -> Value {
    json!({
        "type": format!("item.{phase}"),
        "item": {"type": "command_execution", "id": id, "command": "ls", "exit_code": 0}
    })
}

fn file_completion(id: &str, changes: Vec<Value>) -> Value {
    file_change("completed", id, changes)
}

fn file_change(phase: &str, id: &str, changes: Vec<Value>) -> Value {
    json!({
        "type": format!("item.{phase}"),
        "item": {"type": "file_change", "id": id, "status": "completed", "changes": changes}
    })
}

fn project(decoder: &mut CodexStreamDecoder, event: &Value) -> Projected {
    let decoded = decoder.decode(event.to_string().as_bytes()).unwrap();
    decoder.project(&decoded, &StreamAccumulator::default())
}

fn assert_kinds(events: Vec<Value>, expected: &[&str]) {
    let kinds: Vec<_> = events
        .iter()
        .map(|event| event["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, expected);
}

#[test]
fn rollback_forgets_both_file_ids_and_refunds_their_combined_bytes() {
    let mut decoder = CodexStreamDecoder::default();
    let prefix = "a".repeat(ID_BUDGET / 2 - 2);
    let composite = format!("{prefix}:p");
    let completed = file_completion(&prefix, vec![json!({"path": "p"})]);

    assert_kinds(
        project(&mut decoder, &completed).events,
        &["tool_call", "tool_result"],
    );
    decoder.rollback();
    assert_kinds(
        project(&mut decoder, &completed).events,
        &["tool_call", "tool_result"],
    );
    decoder.commit();

    assert_kinds(
        project(&mut decoder, &shell("completed", &composite)).events,
        &["tool_result"],
    );
    assert_kinds(project(&mut decoder, &completed).events, &[]);
}

#[test]
fn a_malformed_line_discards_uncommitted_ids_and_their_bytes() {
    let mut decoder = CodexStreamDecoder::default();
    let prefix = "a".repeat(ID_BUDGET / 2 - 2);
    let completed = file_completion(&prefix, vec![json!({"path": "p"})]);
    project(&mut decoder, &completed);
    assert!(decoder.decode(b"{").is_err());

    assert_kinds(
        project(&mut decoder, &completed).events,
        &["tool_call", "tool_result"],
    );
    decoder.commit();
    assert_kinds(project(&mut decoder, &completed).events, &[]);
}

#[test]
fn decoding_a_new_line_discards_uncommitted_ids() {
    let mut decoder = CodexStreamDecoder::default();
    let completed = file_completion("file", vec![json!({"path": "p"})]);
    assert_kinds(
        project(&mut decoder, &completed).events,
        &["tool_call", "tool_result"],
    );
    assert_kinds(
        project(&mut decoder, &completed).events,
        &["tool_call", "tool_result"],
    );
}

#[test]
fn id_budget_accepts_exact_fit_and_remembers_known_ids_after_refusing_an_oversized_id() {
    let mut decoder = CodexStreamDecoder::default();
    let known = "é".repeat(ID_BUDGET / 2 - 1);
    let oversized = "abc";
    let fits = "xy";

    assert_kinds(
        project(&mut decoder, &shell("started", &known)).events,
        &["tool_call"],
    );
    decoder.commit();
    assert_kinds(
        project(&mut decoder, &shell("started", oversized)).events,
        &["tool_call"],
    );
    decoder.commit();
    assert_kinds(
        project(&mut decoder, &shell("completed", oversized)).events,
        &["tool_call", "tool_result"],
    );
    assert_kinds(
        project(&mut decoder, &shell("completed", &known)).events,
        &["tool_result"],
    );
    assert_kinds(
        project(&mut decoder, &shell("started", fits)).events,
        &["tool_call"],
    );
    decoder.commit();
    assert_kinds(
        project(&mut decoder, &shell("completed", fits)).events,
        &["tool_result"],
    );
    assert_kinds(
        project(&mut decoder, &shell("started", "z")).events,
        &["tool_call"],
    );
    decoder.commit();
    assert_kinds(
        project(&mut decoder, &shell("completed", "z")).events,
        &["tool_call", "tool_result"],
    );
}

#[test]
fn file_change_output_at_the_byte_bound_is_rendered() {
    let mut decoder = CodexStreamDecoder::default();
    let prefix = "é".repeat(OUTPUT_BOUND / 8);
    let changes = (0..4)
        .map(|index| json!({"path": index.to_string()}))
        .collect();
    let Projected { events, omitted } = project(&mut decoder, &file_completion(&prefix, changes));
    assert_eq!(omitted, 0);
    assert_eq!(events.len(), 8);
    for (index, pair) in events.as_chunks::<2>().0.iter().enumerate() {
        assert_eq!(pair[0]["kind"], "tool_call");
        assert_eq!(pair[1]["kind"], "tool_result");
        let id = format!("{prefix}:{index}");
        assert!(
            pair.iter()
                .all(|event| event["call_id"].as_str() == Some(&id))
        );
    }
}

#[test]
fn file_change_output_over_the_bound_stages_no_ids() {
    let mut decoder = CodexStreamDecoder::default();
    let path = json!({"path": "p"});
    let count = 1024;
    let prefix = "a".repeat(OUTPUT_BOUND / count + 1);
    let short = file_completion(&prefix, vec![path.clone()]);
    let probe = decoder.decode(short.to_string().as_bytes()).unwrap();

    let mut changes = vec![json!(0); count];
    changes[0] = path;
    let projected = project(&mut decoder, &file_completion(&prefix, changes));
    assert!(projected.events.is_empty());
    assert_eq!(projected.omitted, count);

    let probe = decoder.project(&probe, &StreamAccumulator::default());
    assert_eq!(probe.omitted, 0);
    assert_kinds(probe.events, &["tool_call", "tool_result"]);
}

#[test]
fn unrendered_events_leave_stream_facts_usable() {
    let mut decoder = CodexStreamDecoder::default();
    let mut acc = StreamAccumulator::default();
    for line in [
        r#"{"type":"thread.started","thread_id":"session"}"#,
        r#"{"type":"item.completed","item":{"type":"agent_message","text":"answer"}}"#,
    ] {
        let decoded = decoder.decode(line.as_bytes()).unwrap();
        for record in decoded.stream.iter().cloned() {
            acc.apply(record);
        }
        decoder.project(&decoded, &acc);
        decoder.commit();
    }

    let decoded = decoder
        .decode(br#"{"type":"item.completed","item":{"type":"command_execution","id":[]}}"#)
        .unwrap();
    for record in decoded.stream.iter().cloned() {
        acc.apply(record);
    }
    let projected = decoder.project(&decoded, &acc);
    assert!(projected.events.is_empty());
    assert_eq!(projected.omitted, 1);
    decoder.commit();

    let decoded = decoder
        .decode(br#"{"type":"turn.completed","usage":{"input_tokens":7}}"#)
        .unwrap();
    for record in decoded.stream.iter().cloned() {
        acc.apply(record);
    }
    assert_eq!(acc.session_id.as_deref(), Some("session"));
    assert_eq!(acc.summary.as_deref(), Some("answer"));
    assert!(acc.saw_final_message);
    assert_eq!(
        decoder.project(&decoded, &acc).events,
        vec![json!({
            "kind": "usage", "usage": {"input_tokens": 7}, "total_cost_usd": null, "num_turns": 1
        })]
    );
}

fn change(path: impl ToString) -> Value {
    json!({"path": path.to_string()})
}

fn assert_file_events(
    projected: Projected,
    omitted: usize,
    expected: impl IntoIterator<Item = (String, &'static str)>,
) {
    assert_eq!(projected.omitted, omitted);
    let actual: Vec<_> = projected
        .events
        .iter()
        .map(|event| {
            (
                event["call_id"].as_str().unwrap(),
                event["kind"].as_str().unwrap(),
            )
        })
        .collect();
    let expected: Vec<_> = expected.into_iter().collect();
    let expected: Vec<_> = expected
        .iter()
        .map(|(id, kind)| (id.as_str(), *kind))
        .collect();
    assert_eq!(actual, expected);
}

fn file_event(path: impl std::fmt::Display, kind: &'static str) -> (String, &'static str) {
    (format!("file:{path}"), kind)
}

#[test]
fn completion_preserves_list_order_at_or_below_the_limit() {
    for count in [2, 1024] {
        let mut decoder = CodexStreamDecoder::default();
        let start = file_change("started", "file", vec![change(0)]);
        assert_file_events(
            project(&mut decoder, &start),
            0,
            [file_event(0, "tool_call")],
        );
        decoder.commit();

        let completion = file_completion("file", (0..count).rev().map(change).collect());
        let expected = (1..count)
            .rev()
            .flat_map(|path| {
                [
                    file_event(path, "tool_call"),
                    file_event(path, "tool_result"),
                ]
            })
            .chain([file_event(0, "tool_result")]);
        assert_file_events(project(&mut decoder, &completion), 0, expected);
    }
}

#[test]
fn completion_prefers_remembered_starts_in_reverse_input_order() {
    let mut decoder = CodexStreamDecoder::default();
    let start = file_change("started", "file", (0..1025).map(change).collect());
    assert_file_events(
        project(&mut decoder, &start),
        1,
        (0..1024).map(|path| file_event(path, "tool_call")),
    );
    decoder.commit();

    let changes = std::iter::once(change("additional"))
        .chain((0..1024).rev().map(change))
        .collect();
    assert_file_events(
        project(&mut decoder, &file_completion("file", changes)),
        1,
        (0..1024).rev().map(|path| file_event(path, "tool_result")),
    );
}

fn fill_id_budget(decoder: &mut CodexStreamDecoder, remembered_bytes: usize) {
    let filler = "x".repeat(ID_BUDGET - remembered_bytes);
    let projected = project(decoder, &shell("started", &filler));
    assert_eq!(projected.omitted, 0);
    assert_kinds(projected.events, &["tool_call"]);
    decoder.commit();
}

#[test]
fn repeated_starts_each_use_a_slot_even_with_a_full_id_budget() {
    for full in [false, true] {
        let mut decoder = CodexStreamDecoder::default();
        if full {
            fill_id_budget(&mut decoder, 0);
        }
        let changes = [json!({}), change("")]
            .into_iter()
            .chain(std::iter::repeat_n(change("same"), 1024))
            .chain([change("later"), change("same")])
            .collect();
        let start = file_change("started", "file", changes);
        assert_file_events(
            project(&mut decoder, &start),
            2,
            std::iter::repeat_n(file_event("same", "tool_call"), 1024),
        );
    }
}

#[test]
fn repeated_completion_paths_use_one_slot_even_with_a_full_id_budget() {
    for full in [false, true] {
        let mut decoder = CodexStreamDecoder::default();
        let start = file_change("started", "file", vec![change("same")]);
        assert_file_events(
            project(&mut decoder, &start),
            0,
            [file_event("same", "tool_call")],
        );
        decoder.commit();
        if full {
            fill_id_budget(&mut decoder, "file:same".len());
        }

        let changes = std::iter::repeat_n(change("same"), 3000)
            .chain((0..1024).map(change))
            .collect();
        let completion = file_completion("file", changes);
        let expected =
            std::iter::once(file_event("same", "tool_result")).chain((0..1023).flat_map(|path| {
                [
                    file_event(path, "tool_call"),
                    file_event(path, "tool_result"),
                ]
            }));
        assert_file_events(project(&mut decoder, &completion), 1, expected);
        decoder.commit();

        let probe = file_completion("file", vec![change("same"), change(0)]);
        if full {
            assert_file_events(
                project(&mut decoder, &probe),
                0,
                [
                    file_event("same", "tool_result"),
                    file_event(0, "tool_call"),
                    file_event(0, "tool_result"),
                ],
            );
        } else {
            assert_file_events(project(&mut decoder, &probe), 0, []);
        }
    }
}

#[test]
fn malformed_and_already_completed_changes_do_not_use_slots() {
    let mut decoder = CodexStreamDecoder::default();
    let done = file_completion("file", vec![change("done")]);
    assert_file_events(
        project(&mut decoder, &done),
        0,
        [
            file_event("done", "tool_call"),
            file_event("done", "tool_result"),
        ],
    );
    decoder.commit();

    let changes = [
        json!(null),
        json!({}),
        json!({"path": 1}),
        change(""),
        change("done"),
    ]
    .into_iter()
    .chain((0..1024).map(change))
    .collect();
    let completion = file_completion("file", changes);
    let expected = (0..1024).flat_map(|path| {
        [
            file_event(path, "tool_call"),
            file_event(path, "tool_result"),
        ]
    });
    assert_file_events(project(&mut decoder, &completion), 0, expected);
}
