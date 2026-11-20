#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

mod ctl_reads_support;

use ctl_reads_support::{ID, fake, identity, task};
use hf_domain::ctl::{caller::PidObservation, task_rows::ProcessRecord};
use hf_interfaces::ctl::dispatch::dispatch;
use serde_json::Value;

#[test]
fn owner_loss_overlays_capture_and_input_without_changing_agent_or_task_state() {
    let mut alive_owner = fake("running", None, PidObservation::Present(identity(40)));
    alive_owner.owner = Some(ProcessRecord {
        pid: 41,
        start: Some(identity(41)),
    });
    alive_owner.owner_seen = Some(PidObservation::Present(identity(41)));
    let alive_document = task(&alive_owner, &[]);
    assert_eq!(alive_document["output_capture"], "live");
    assert_eq!(alive_document["input_channel"], serde_json::Value::Null);
    assert_eq!(
        alive_document["supervision"]["live_input_state"],
        serde_json::Value::Null
    );

    let mut fake = fake("running", None, PidObservation::Present(identity(40)));
    fake.owner = Some(ProcessRecord {
        pid: 41,
        start: Some(identity(41)),
    });
    fake.owner_seen = Some(PidObservation::Absent);
    let document = task(&fake, &[]);

    assert_eq!(document["task_id"], ID);
    assert_eq!(document["status"], "running");
    assert_eq!(document["exit_code"], serde_json::Value::Null);
    assert_eq!(document["output_drained"], false);
    assert_eq!(document["process_identity_state"], "alive");
    assert_eq!(document["output_capture"], "lost_with_owner");
    assert_eq!(document["input_channel"], "closed_with_owner");
    assert_eq!(document["supervision"]["owner_state"], "dead");
    assert_eq!(document["supervision"]["process_state"], "alive");
    assert_eq!(document["supervision"]["capture_state"], "lost_with_owner");
    assert_eq!(
        document["supervision"]["live_input_state"],
        "closed_with_owner"
    );
}

#[test]
fn undecidable_owner_keeps_capture_conservative_and_terminal_projection_untouched() {
    let mut running = fake("running", None, PidObservation::Present(identity(40)));
    running.owner = Some(ProcessRecord {
        pid: 41,
        start: Some(identity(41)),
    });
    running.owner_seen = Some(PidObservation::Unknown);
    let document = task(&running, &[]);
    assert_eq!(document["output_capture"], "unknown");
    assert_eq!(document["supervision"]["owner_state"], "undecidable");
    assert_eq!(document["supervision"]["process_state"], "alive");
    assert_eq!(document["input_channel"], serde_json::Value::Null);
    assert_eq!(
        document["supervision"]["live_input_state"],
        serde_json::Value::Null
    );

    let mut terminal = fake("completed", Some(0), PidObservation::Absent);
    terminal.owner = Some(ProcessRecord {
        pid: 41,
        start: Some(identity(41)),
    });
    terminal.owner_seen = Some(PidObservation::Absent);
    terminal.status_extra =
        r#","output_capture":"observed_terminal","input_channel":"not_applicable""#;
    let terminal = task(&terminal, &[]);
    assert_eq!(terminal["output_capture"], "observed_terminal");
    assert_eq!(terminal["input_channel"], "not_applicable");
    assert_eq!(terminal["supervision"], serde_json::Value::Null);
}

#[test]
fn oversized_history_keeps_live_supervision_and_terminal_trimming() {
    let oversized: &'static str = Box::leak(
        format!(r#","supervision":{{"history":"{}"}}"#, "x".repeat(12_000)).into_boxed_str(),
    );
    let mut running = fake("running", None, PidObservation::Present(identity(40)));
    running.owner = Some(ProcessRecord {
        pid: 41,
        start: Some(identity(41)),
    });
    running.owner_seen = Some(PidObservation::Absent);
    running.header_extra = oversized;
    for args in [
        vec!["status", ID, "--brief", "--json"],
        vec!["task-list-page", "--limit", "1", "--json"],
    ] {
        let out = dispatch(
            &args.iter().map(|s| (*s).to_string()).collect::<Vec<_>>(),
            &running,
        );
        assert_eq!(out.code, 0, "{}", out.stderr);
        let value: Value = serde_json::from_str(&out.stdout).unwrap();
        let document = if args[0] == "status" {
            &value["task"]
        } else {
            &value["result"]["items"][0]
        };
        assert_eq!(document["output_capture"], "lost_with_owner");
        assert_eq!(document["supervision"]["owner_state"], "dead");
        assert_eq!(document["supervision"]["capture_state"], "lost_with_owner");
    }

    let mut terminal = fake("completed", Some(0), PidObservation::Absent);
    terminal.header_extra = oversized;
    let out = dispatch(
        &["task-list-page", "--limit", "1", "--json"].map(str::to_string),
        &terminal,
    );
    assert_eq!(out.code, 0, "{}", out.stderr);
    let value: Value = serde_json::from_str(&out.stdout).unwrap();
    assert!(value["result"]["items"][0].get("supervision").is_none());
}
