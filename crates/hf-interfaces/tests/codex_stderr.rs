#![allow(clippy::unwrap_used)]

use hf_domain::stream_observation::{DiagnosticSource, FailureDiagnostic};
use hf_interfaces::codex_ndjson::{CodexDrain, DrainedLine};
use serde_json::{Value, json};

const REFUSAL: &str = "ERROR codex_core::tools::router: error=approval policy is Never; reject command — you cannot ask for escalated permissions if the approval policy is Never";
const STDERR_LIMIT: &str = "Error: usage_limit_reached";
const STDOUT_LIMIT: &[u8] = b"{\"type\":\"error\",\"error\":{\"code\":\"usage_limit_reached\"}}\n";

fn assert_denials(drain: &CodexDrain, count: usize) {
    assert_eq!(drain.facts().denials.len(), count);
    for denial in &drain.facts().denials {
        assert_eq!(denial.tool_use_id, None);
        assert_eq!(
            serde_json::from_str::<Value>(&denial.body.0).unwrap(),
            json!({
                "tool_use_id": null,
                "tool_name": "escalation",
                "tool_input": {},
                "source": "stderr",
                "stderr_kind": "approval_policy_never",
                "denial_category": "approval_policy_never",
                "denial_remedy": "This run could not ask for escalation (approval policy never). Start the task with caller_approvals (write_in_repo or publish, macOS, a qualified Codex version) so a caller can approve the exact command, or use a freedom that needs none.",
                "classification_basis": {"evidence": "stderr_router_line"}
            })
        );
    }
}

fn assert_diagnostic(drain: &CodexDrain, source: Option<DiagnosticSource>) {
    assert_eq!(
        drain.facts().failure_diagnostic,
        source.map(|source| FailureDiagnostic {
            category: "usage_limit",
            reason: "Provider rejected this turn because its usage limit was reached.",
            source,
            reset_at: None,
        })
    );
    assert_eq!(drain.facts().error_result_seen, source.is_some());
}

fn feed_stdout(drain: &mut CodexDrain, bytes: &[u8]) -> DrainedLine {
    let (used, line) = drain.feed(bytes);
    assert_eq!(used, bytes.len());
    line.unwrap()
}

#[test]
fn records_exact_escalation_denial_without_failing_the_run() {
    for line in [
        REFUSAL.to_owned(),
        format!("2026-12-28T01:02:03.456Z {REFUSAL}"),
        format!("\x1b[1;31mERROR\x1b[0m{}", &REFUSAL[5..]),
        format!("{REFUSAL} \t\r\u{a0}"),
        format!("warning {REFUSAL}"),
        format!("warning   {REFUSAL}"),
        format!("{REFUSAL}\u{1c}\u{1d}\u{1e}\u{1f}"),
    ] {
        let mut drain = CodexDrain::default();
        assert!(!drain.feed_stderr_line(&line), "{line:?}");
        assert_denials(&drain, 1);
        assert_diagnostic(&drain, None);
        assert_eq!(drain.facts().terminal, None);
    }
}

#[test]
fn rejects_lines_outside_the_router_format() {
    let mut drain = CodexDrain::default();
    for line in [
        format!(" {REFUSAL}"),
        format!("time warning {REFUSAL}"),
        format!("time warning extra {REFUSAL}"),
        format!("{REFUSAL} extra"),
        REFUSAL.replace('—', "-"),
        REFUSAL.replace("Never", "untrusted"),
        r#"ERROR codex_core::tools::router: error=exec_command failed: CreateProcess { message: "Rejected(\"`echo blocked` rejected: forbidden\")" }"#.to_owned(),
        format!("warning\t{REFUSAL}"),
        format!("warning\u{1c} {REFUSAL}"),
        format!("\x1b[31K{REFUSAL}"),
        format!("\x1b[31m{REFUSAL}\x1b[0"),
    ] {
        assert!(!drain.feed_stderr_line(&line), "{line:?}");
        assert_denials(&drain, 0);
        assert_diagnostic(&drain, None);
    }
}

#[test]
fn caps_denials_but_keeps_observing_diagnostics() {
    let mut drain = CodexDrain::default();
    for count in 1..=65 {
        assert!(!drain.feed_stderr_line(REFUSAL));
        assert_eq!(drain.facts().denials.len(), count.min(64));
    }
    assert!(drain.feed_stderr_line(STDERR_LIMIT));
    assert_denials(&drain, 64);
    assert_diagnostic(&drain, Some(DiagnosticSource::Stderr));
}

#[test]
fn usage_limit_matcher_receives_the_original_colour_codes() {
    let mut drain = CodexDrain::default();
    assert!(!drain.feed_stderr_line("\x1b[31mError:\x1b[0m usage_limit_reached"));
    // The code's final letter joins the word, so the code is not matched on its own.
    assert!(!drain.feed_stderr_line("Error: \x1b[31musage_limit_reached\x1b[0m"));
    assert_diagnostic(&drain, None);
    assert!(drain.feed_stderr_line("Error: usage_limit_reached\x1b[0m"));
    assert_diagnostic(&drain, Some(DiagnosticSource::Stderr));
    assert_denials(&drain, 0);
}

#[test]
fn stdout_text_does_not_record_denials() {
    let mut drain = CodexDrain::default();
    for item in [
        json!({"type": "agent_message", "id": "message", "text": REFUSAL}),
        json!({
            "type": "command_execution", "id": "command", "command": "echo",
            "aggregated_output": REFUSAL, "status": "completed", "exit_code": 0
        }),
    ] {
        let line = format!("{}\n", json!({"type": "item.completed", "item": item}));
        assert!(!feed_stdout(&mut drain, line.as_bytes()).diagnostic);
        assert_denials(&drain, 0);
        assert_diagnostic(&drain, None);
    }
}

#[test]
fn stderr_marks_only_the_first_usage_limit() {
    let mut drain = CodexDrain::default();
    assert!(drain.feed_stderr_line(STDERR_LIMIT));
    assert_diagnostic(&drain, Some(DiagnosticSource::Stderr));
    assert!(!drain.feed_stderr_line("API Error: insufficient_quota"));
    assert_diagnostic(&drain, Some(DiagnosticSource::Stderr));
    assert_denials(&drain, 0);
}

#[test]
fn first_diagnostic_wins_across_stdout_and_stderr() {
    let mut drain = CodexDrain::default();
    assert!(feed_stdout(&mut drain, STDOUT_LIMIT).diagnostic);
    assert!(!drain.feed_stderr_line(STDERR_LIMIT));
    assert_diagnostic(&drain, Some(DiagnosticSource::Stream("stream:error")));

    let mut drain = CodexDrain::default();
    assert!(drain.feed_stderr_line(STDERR_LIMIT));
    assert!(!feed_stdout(&mut drain, STDOUT_LIMIT).diagnostic);
    assert_diagnostic(&drain, Some(DiagnosticSource::Stderr));
}

#[test]
fn stderr_facts_are_kept_after_a_stdout_fault() {
    let mut drain = CodexDrain::default();
    let (used, line) = drain.feed(b"{\n");
    assert_eq!(used, 2);
    assert!(line.is_none());
    assert_eq!(drain.fault(), Some(0..2));
    assert!(!drain.feed_stderr_line(REFUSAL));
    assert_denials(&drain, 1);
    assert_diagnostic(&drain, None);
    assert!(drain.feed_stderr_line(STDERR_LIMIT));
    assert!(!drain.feed_stderr_line(STDERR_LIMIT));
    assert_diagnostic(&drain, Some(DiagnosticSource::Stderr));
    assert_eq!(drain.fault(), Some(0..2));
}
