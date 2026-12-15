//! Ordinary permission frames preserve correlation, raw evidence and result-only disclosure.
use super::{
    cancel_subprocess::require_case,
    driver::{Driver, SESSION},
    harness::WriterConfig,
    serial_case,
    writer_cases::{seeded, status},
};
use crate::task_runtime::stream::Stream;
use hf_application::owner_runtime::DigestPort;
use hf_domain::{
    process::ProcessExit, task_lifecycle::ExecutionObservation, task_runtime::CaptureLoss,
};

const R07: &str = include_str!(
    "../../../../hf-interfaces/tests/fixtures/claude_fake_r07_permission_denied/stdout.jsonl"
);
const ORIGINAL: &str = "00000000-0000-4000-8000-000000000001";
const SUMMARY: &str = "I couldn't read the file. The Read call was blocked because read permission for `/workspace/recordings/work/outside/other.txt` hasn't been granted. I haven't tried another way to read it, since that would get around the permission. If you approve read access to that path, I'll read it again and reply with its contents.";

pub(super) fn line(number: usize) -> Vec<u8> {
    format!(
        "{}\n",
        R07.lines()
            .nth(number - 1)
            .unwrap()
            .replace(ORIGINAL, SESSION)
    )
    .into_bytes()
}

fn recording(include: bool) -> Vec<u8> {
    R07.lines()
        .enumerate()
        .filter(|(index, _)| include || *index != 18)
        .map(|(_, text)| format!("{}\n", text.replace(ORIGINAL, SESSION)))
        .collect::<String>()
        .into_bytes()
}

fn consume(
    stream: &mut Stream,
    obs: &mut ExecutionObservation,
    raw: &[u8],
    split: bool,
) -> Vec<hf_storage::EventAppend> {
    let frame_start = 6465;
    let mut events = Vec::new();
    let segments: Vec<&[u8]> = if split {
        vec![
            &raw[..frame_start],
            &raw[frame_start..frame_start + 127],
            &raw[frame_start + 127..frame_start + 432],
            &raw[frame_start + 432..],
        ]
    } else {
        vec![raw]
    };
    for part in segments {
        events.extend(stream.consume(part, obs).unwrap());
    }
    events
}

// Event bodies are canonical JSON. Replace only the two fields expected to vary.
fn normalize_field(body: &str, key: &str) -> String {
    let marker = format!("\"{key}\":");
    let (head, tail) = body.split_once(&marker).unwrap();
    let end = if let Some(stripped) = tail.strip_prefix('"') {
        stripped.find('"').unwrap() + 2
    } else {
        tail.find([',', '}']).unwrap()
    };
    format!("{head}{marker}0{}", &tail[end..])
}

fn check_events(events: &[hf_storage::EventAppend], include: bool) -> Vec<(u64, String, String)> {
    let shift = if include { 0 } else { 432 };
    let expected = [
        ("task_started", 0),
        ("tool_call", 3923),
        ("tool_result", 6897 - shift),
        ("assistant_text", 20046 - shift),
        ("usage", 22646 - shift),
    ];
    assert_eq!(events.len(), expected.len());
    events
        .iter()
        .zip(expected)
        .enumerate()
        .map(|(index, (event, (kind, offset)))| {
            assert_eq!(event.seq, index as u64 + 1);
            assert_eq!(event.kind, kind);
            let body = std::str::from_utf8(&event.body).unwrap();
            assert!(
                body.contains(&format!("\"raw_offset\":{offset},")),
                "{body}"
            );
            let body = normalize_field(&normalize_field(body, "observed_at"), "raw_offset");
            (event.seq, event.kind.clone(), body)
        })
        .collect()
}

struct Replay {
    digest: String,
    summary: String,
    events: Vec<(u64, String, String)>,
    end: u64,
    stdout_end: u64,
}

fn replay(include: bool, split: bool) -> Replay {
    let (ctx, seed) = seeded(&format!("permission-{include}-{split}"));
    let raw = recording(include);
    let mut stream = Stream::new(&seed.invitation).unwrap();
    let mut observation = ExecutionObservation::default();
    let events = check_events(
        &consume(&mut stream, &mut observation, &raw, split),
        include,
    );
    assert!(!stream.malformed());
    let (summary, witness) = stream.summary().unwrap();
    assert_eq!(summary, SUMMARY);
    let summary = summary.to_owned();
    let witness = witness.clone();
    let expected_end = if include { 25059 } else { 24627 };
    assert_eq!(witness.source_end, expected_end);
    assert_eq!(
        witness.digest,
        hf_storage::Sha256Digest.digest_parts(&[&line(67)])
    );

    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    for part in raw.chunks(if split { 127 } else { 8192 }) {
        driver.capture(part);
    }
    assert_eq!(std::fs::read(driver.raw_file("stdout.raw")).unwrap(), raw);
    let captured = seed.evidence().observation;
    assert!(!captured.observation_gap);
    assert_eq!(captured.result.as_ref(), Some(&witness));
    assert_eq!(captured.stdout_end, raw.len() as u64);
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    let finished = seed.evidence().observation;
    assert_eq!(finished.result.as_ref(), Some(&witness));
    assert_eq!(finished.stdout_end, raw.len() as u64);
    assert!(!finished.observation_gap);
    assert_eq!(status(&seed).as_deref(), Some("completed"));
    let projection = seed.status_text().unwrap();
    for literal in [
        r#""tool_use_id":"toolu_SCRUBBED0002""#,
        r#""tool_name":"Read""#,
        r#""denial_category":"unclassified""#,
        r#""reason":"unmeasured_version""#,
        r#""claude_code_version":"2.1.322""#,
        r#""denial_categories":["unclassified"]"#,
    ] {
        assert!(projection.contains(literal), "{literal}: {projection}");
    }
    assert!(!projection.contains(r#""tool_input""#));
    assert!(projection.contains(&format!("\"summary\":\"{SUMMARY}\"")));
    seed.assert_never_accepted();
    Replay {
        digest: witness.digest.as_str().into(),
        summary,
        events,
        end: witness.source_end,
        stdout_end: finished.stdout_end,
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn pinned_permission_replay_preserves_result_and_events() {
    require_case(
        "task_runtime::tests::writer_permission_cases::pinned_permission_replay_preserves_result_and_events",
    );
    let _serial = serial_case();
    assert_eq!(R07.len(), 25214);
    assert_eq!(
        R07.lines().take(18).map(|l| l.len() + 1).sum::<usize>(),
        6465
    );
    assert_eq!(R07.lines().nth(18).unwrap().len() + 1, 432);
    assert_eq!(
        hf_storage::Sha256Digest
            .digest_parts(&[R07.as_bytes()])
            .as_str(),
        "768554230a9e44fe271cf0f1f5956c5c356344850d5a6e8bcaedf801773357ee"
    );
    for split in [false, true] {
        let included = replay(true, split);
        let omitted = replay(false, split);
        assert_eq!(included.digest, omitted.digest);
        assert_eq!(included.summary, omitted.summary);
        assert_eq!(included.events, omitted.events);
        assert_eq!(included.end, omitted.end + 432);
        assert_eq!(included.stdout_end, omitted.stdout_end + 432);
    }
}
