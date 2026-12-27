#![allow(clippy::panic, clippy::unwrap_used)]

use hf_application::backend_stream::StreamDecoder;
use hf_domain::{stream_observation::StreamAccumulator, workflow::json::Json};
use hf_interfaces::{
    codex_ndjson::{CodexDrain, CodexStreamDecoder, DrainedLine},
    workflow::json_text::parse,
};
use std::ops::Range;

const CORPORA: &[(&str, &str)] = &[
    (
        "stream",
        include_str!("fixtures/codex_stream_oracle/cases.json"),
    ),
    (
        "events",
        include_str!("fixtures/codex_event_oracle/events.json"),
    ),
];

const LINE_LIMIT: usize = 8 << 20;

fn field<'a>(value: &'a Json, key: &str) -> &'a Json {
    value.as_object().unwrap().get(key).unwrap()
}

fn string(value: &Json) -> &str {
    value.as_str().unwrap()
}

fn size(spec: &Json, key: &str) -> usize {
    usize::try_from(field(spec, key).as_int().unwrap().to_i64().unwrap()).unwrap()
}

fn expand(spec: &Json) -> Vec<Vec<u8>> {
    if let Some(line) = spec.as_str() {
        return vec![line.as_bytes().to_vec()];
    }
    let text = |key| string(field(spec, key));
    match text("rule") {
        "hex" => {
            let hex = text("bytes");
            assert_eq!(hex.len() % 2, 0);
            vec![
                (0..hex.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                    .collect(),
            ]
        }
        "nest" => {
            let depth = size(spec, "depth");
            vec![
                format!(
                    "{}{}0{}{}",
                    text("prefix"),
                    "[".repeat(depth),
                    "]".repeat(depth),
                    text("suffix")
                )
                .into_bytes(),
            ]
        }
        "repeat_in_line" => vec![
            format!(
                "{}{}{}",
                text("prefix"),
                text("text").repeat(size(spec, "count")),
                text("suffix")
            )
            .into_bytes(),
        ],
        "numbered_notices" => (0..size(spec, "count"))
            .map(|i| {
                format!(r#"{{"type":"item.completed","item":{{"type":"error","message":"{i}"}}}}"#)
                    .into_bytes()
            })
            .collect(),
        rule => panic!("unknown line rule {rule}"),
    }
}

fn direct(lines: &[Vec<u8>]) -> (StreamAccumulator, Option<Range<u64>>, Vec<DrainedLine>) {
    let mut decoder = CodexStreamDecoder::default();
    let mut facts = StreamAccumulator::default();
    let mut captures = Vec::new();
    let mut offset = 0;
    for line in lines {
        let end = offset + line.len() as u64 + 1;
        let range = offset..end;
        let Ok(mut decoded) = decoder.decode(line) else {
            decoder.rollback();
            return (facts, Some(range), captures);
        };
        let had_diagnostic = facts.failure_diagnostic.is_some();
        for record in std::mem::take(&mut decoded.stream) {
            facts.apply(record);
        }
        let projected = decoder.project(&decoded, &facts);
        decoder.commit();
        // A line over the limit is reported by range only.
        let bytes = if line.len() > LINE_LIMIT {
            Vec::new()
        } else {
            [line.as_slice(), b"\n"].concat()
        };
        captures.push(DrainedLine {
            range,
            bytes,
            events: projected.events,
            omitted: projected.omitted,
            diagnostic: !had_diagnostic && facts.failure_diagnostic.is_some(),
        });
        offset = end;
    }
    (facts, None, captures)
}

fn drain_chunks(stdout: &[u8], size: usize) -> (CodexDrain, Vec<DrainedLine>) {
    let mut drain = CodexDrain::default();
    let mut captures = Vec::new();
    for mut chunk in stdout.chunks(size) {
        while !chunk.is_empty() {
            let (used, capture) = drain.feed(chunk);
            assert!((1..=chunk.len()).contains(&used));
            captures.extend(capture);
            chunk = &chunk[used..];
        }
    }
    assert!(drain.finish().is_none());
    (drain, captures)
}

#[test]
fn stdout_corpora_match_direct_replay_at_each_chunk_size() {
    for &(name, corpus) in CORPORA {
        for case in parse(corpus).unwrap().as_array().unwrap() {
            let id = string(field(case, "id"));
            let lines: Vec<_> = field(case, "lines")
                .as_array()
                .unwrap()
                .iter()
                .flat_map(expand)
                .collect();
            let stdout: Vec<_> = lines
                .iter()
                .flat_map(|line| line.iter().copied().chain(*b"\n"))
                .collect();
            let (facts, fault, expected) = direct(&lines);
            for size in [stdout.len().max(1), 1, 7] {
                let context = format!("{name}/{id}, chunk size {size}");
                let (drain, actual) = drain_chunks(&stdout, size);
                assert_eq!(drain.facts(), &facts, "{context}");
                assert_eq!(drain.fault(), fault, "{context}");
                assert_eq!(actual.len(), expected.len(), "{context}");
                for (got, want) in actual.iter().zip(&expected) {
                    assert_eq!(got.range, want.range, "{context}");
                    assert_eq!(got.bytes, want.bytes, "{context}");
                    assert_eq!(got.events, want.events, "{context}");
                    assert_eq!(got.omitted, want.omitted, "{context}");
                    assert_eq!(got.diagnostic, want.diagnostic, "{context}");
                }
            }
        }
    }
}
