//! Ordinary completed-result denial evidence through the acknowledged writer.
use super::{
    cancel_subprocess::require_case,
    driver::{Driver, SESSION},
    harness::{Ctx, WriterConfig, deadline},
    serial_case,
    writer_cases::{seeded, status},
};
use hf_application::owner_runtime::DigestPort;
use hf_domain::{
    event_read::{EventFilter, EventQuery},
    process::ProcessExit,
    task_lifecycle::CancelRequest,
    task_runtime::CaptureLoss,
};

const R07: &[u8] = include_bytes!(
    "../../../../hf-interfaces/tests/fixtures/claude_fake_r07_permission_denied/stdout.jsonl"
);
const ORIGINAL: &str = "00000000-0000-4000-8000-000000000001";

fn recorded_line(number: usize) -> Vec<u8> {
    let text = std::str::from_utf8(R07).unwrap();
    format!(
        "{}\n",
        text.lines()
            .nth(number - 1)
            .unwrap()
            .replace(ORIGINAL, SESSION)
    )
    .into_bytes()
}

fn capture(driver: &mut Driver, bytes: &[u8]) {
    for part in bytes.chunks(4096) {
        driver.capture(part);
    }
}

fn result_without_summary() -> Vec<u8> {
    format!(
        "{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"session_id\":\"{SESSION}\",\"result\":null,\"permission_denials\":[{{\"tool_use_id\":\"id1\",\"tool_name\":\"Read\",\"tool_input\":{{\"secret\":\"not retained\"}}}}]}}\n"
    ).into_bytes()
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn pinned_result_discloses_only_bounded_identity() {
    require_case(
        "task_runtime::tests::writer_denial_cases::pinned_result_discloses_only_bounded_identity",
    );
    let _serial = serial_case();
    assert_eq!(
        hf_storage::Sha256Digest.digest_parts(&[R07]).as_str(),
        "768554230a9e44fe271cf0f1f5956c5c356344850d5a6e8bcaedf801773357ee"
    );
    let ctx = Ctx::new("denial-r07-long-prompt");
    let seed = ctx.seed_prompt(
        "read",
        hf_backends::backend_launch::CLAUDE_VERSION,
        &"🦀".repeat(2001),
    );
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    assert!(seed.evidence().observation.event_projection_truncated);
    let init = recorded_line(1);
    let result = recorded_line(67);
    capture(&mut driver, &init);
    capture(&mut driver, &result);
    let accepted = seed.evidence().observation;
    let witness = accepted.result.as_ref().unwrap();
    assert!(witness.success);
    assert_eq!(witness.turn, seed.binding.attempt);
    assert_eq!(witness.source_end, (init.len() + result.len()) as u64);
    assert_eq!(
        witness.digest,
        hf_storage::Sha256Digest.digest_parts(&[&result])
    );
    assert!(!accepted.observation_gap);
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    let finished = seed.evidence().observation;
    assert!(finished.event_projection_truncated);
    assert_eq!(finished.result, accepted.result);
    assert_eq!(status(&seed).as_deref(), Some("completed"));
    let projection = seed.status_text().unwrap();
    for field in [
        "\"tool_use_id\":\"toolu_SCRUBBED0002\"",
        "\"tool_name\":\"Read\"",
        "\"denial_category\":\"unclassified\"",
        "\"denial_remedy\":\"Inspect the refusal text. No remedy is inferred.\"",
        "\"reason\":\"unmeasured_version\"",
        "\"claude_code_version\":\"2.1.322\"",
        "\"denial_categories\":[\"unclassified\"]",
    ] {
        assert!(projection.contains(field), "missing {field}: {projection}");
    }
    assert!(!projection.contains("\"tool_input\""));
    assert_finished_denials(&seed);
    seed.assert_never_accepted();
}

fn assert_finished_denials(seed: &super::harness::Seed) {
    let events = seed
        .store()
        .event_read(
            &EventQuery {
                task: seed.binding.task.clone(),
                limit: 200,
                filter: EventFilter::All,
                from_oldest: true,
                cursor: None,
            },
            deadline(),
        )
        .unwrap()
        .events;
    assert_eq!(
        events
            .iter()
            .filter(|e| e.kind.as_deref() == Some("usage"))
            .count(),
        1
    );
    let event = events
        .iter()
        .find(|e| e.kind.as_deref() == Some("task_finished"))
        .unwrap();
    let body = std::str::from_utf8(&event.body).unwrap();
    assert!(
        body.contains("\"tool_use_id\":\"toolu_SCRUBBED0002\""),
        "{body}"
    );
    assert!(
        body.contains("\"denial_category\":\"unclassified\""),
        "{body}"
    );
    assert!(!body.contains("\"tool_input\""));
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn denial_without_summary_and_late_gap() {
    require_case("task_runtime::tests::writer_denial_cases::denial_without_summary_and_late_gap");
    let _serial = serial_case();
    for gap in [false, true] {
        let (ctx, seed) = seeded(if gap {
            "denial-late-gap"
        } else {
            "denial-no-summary"
        });
        let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
        driver.spawn_child();
        capture(&mut driver, &recorded_line(1));
        capture(&mut driver, &result_without_summary());
        let accepted = seed.evidence().observation.result.unwrap();
        if gap {
            driver.capture(b"not json\n");
        }
        assert!(
            driver
                .finish(ProcessExit::Code(0), CaptureLoss::None)
                .terminal
        );
        let observation = seed.evidence().observation;
        assert_eq!(observation.result.as_ref(), Some(&accepted));
        assert_eq!(observation.observation_gap, gap);
        assert_eq!(status(&seed).as_deref(), Some("completed"));
        let projection = seed.status_text().unwrap();
        assert_eq!(
            projection.contains("\"tool_use_id\":\"id1\""),
            !gap,
            "{projection}"
        );
        assert!(!projection.contains("not retained"));
        seed.assert_never_accepted();
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn loss_quota_cancel_and_full_recording_do_not_disclose() {
    require_case(
        "task_runtime::tests::writer_denial_cases::loss_quota_cancel_and_full_recording_do_not_disclose",
    );
    let _serial = serial_case();
    for mode in ["loss", "quota", "cancel", "full"] {
        let (ctx, seed) = seeded(mode);
        let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
        driver.spawn_child();
        if mode == "full" {
            // Keep the full recording as a negative control by changing only the
            // permission frame's tool ID. The outstanding root call remains unchanged.
            let text = std::str::from_utf8(R07)
                .unwrap()
                .lines()
                .enumerate()
                .map(|(index, line)| {
                    let line = line.replace(ORIGINAL, SESSION);
                    let line = if index == 18 {
                        line.replace("toolu_SCRUBBED0002", "toolu_FOREIGN")
                    } else {
                        line
                    };
                    format!("{line}\n")
                })
                .collect::<String>();
            capture(&mut driver, text.as_bytes());
        } else {
            capture(&mut driver, &recorded_line(1));
            capture(&mut driver, &recorded_line(67));
        }
        if mode == "quota" {
            driver.capture_stderr(b"api_error: insufficient_quota");
        }
        if mode == "cancel" {
            let request = CancelRequest {
                binding: seed.binding.clone(),
                reason: "user_requested".into(),
                requested_at: "2026-11-20T10:01:00Z".into(),
            };
            seed.store().request_cancel(&request, deadline()).unwrap();
            driver.command_with_outcome(
                hf_domain::task_runtime::WriterOperation::PollCancel,
                hf_domain::task_runtime::WriterOutcome::Adopted,
            );
        }
        let loss = if mode == "loss" {
            CaptureLoss::Stall
        } else {
            CaptureLoss::None
        };
        assert!(driver.finish(ProcessExit::Code(0), loss).terminal);
        let projection = seed.status_text().unwrap();
        assert!(
            !projection.contains("\"tool_use_id\":\"toolu_SCRUBBED0002\""),
            "{mode}: {projection}"
        );
        if mode == "full" {
            assert!(seed.evidence().observation.observation_gap);
            assert!(seed.evidence().observation.result.is_none());
        }
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn strict_result_scope_and_array_limit() {
    require_case("task_runtime::tests::writer_denial_cases::strict_result_scope_and_array_limit");
    let _serial = serial_case();
    let base = String::from_utf8(result_without_summary()).unwrap();
    let foreign = base.replace(SESSION, "123e4567-e89b-42d3-a456-426614174001");
    let nested = base.replace(
        "\"result\":null",
        "\"parent_tool_use_id\":\"parent\",\"result\":null",
    );
    for (name, line, admitted) in [
        ("denial-foreign", foreign.into_bytes(), false),
        ("denial-nested", nested.into_bytes(), false),
        ("denial-128", many_denials(128), true),
        ("denial-129", many_denials(129), false),
    ] {
        let (ctx, seed) = seeded(name);
        let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
        driver.spawn_child();
        capture(&mut driver, &recorded_line(1));
        capture(&mut driver, &line);
        let observation = seed.evidence().observation;
        assert_eq!(observation.result.is_some(), admitted, "{name}");
        if name == "denial-129" {
            assert!(observation.observation_gap);
        }
        assert!(
            driver
                .finish(ProcessExit::Code(0), CaptureLoss::None)
                .terminal
        );
        let projection = seed.status_text().unwrap();
        assert_eq!(
            projection.contains("\"tool_use_id\":\"id0\""),
            admitted,
            "{name}: {projection}"
        );
        if admitted {
            assert!(projection.contains("Denial entries omitted: 96."));
        }
    }
}

fn many_denials(count: usize) -> Vec<u8> {
    let items = (0..count)
        .map(|i| format!(r#"{{"tool_use_id":"id{i}","tool_name":"Read"}}"#))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        r#"{{"type":"result","subtype":"success","is_error":false,"session_id":"{SESSION}","result":null,"permission_denials":[{items}]}}"#
    ).bytes().chain(*b"\n").collect()
}
