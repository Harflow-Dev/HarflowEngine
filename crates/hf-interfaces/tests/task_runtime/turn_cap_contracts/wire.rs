pub(super) fn assert_turn_cap_wire_shape(
    header: &[u8],
    status: &[u8],
    event: &[u8],
    task: &hf_domain::task_read::TaskId,
    baseline_header: &[u8],
) {
    assert_eq!(header, status);
    let expected = expected_terminal(task.as_str(), baseline_header);
    assert_eq!(header, expected.as_slice());
    assert_eq!(status, expected.as_slice());
    let projected: serde_json::Value = serde_json::from_slice(header).unwrap();
    assert_eq!(projected["task_id"], task.as_str());
    assert_eq!(projected["backend"], "claude");
    assert_eq!(projected["status"], "timed_out");
    assert_eq!(projected["exit_code"], 0);
    assert_eq!(projected["output_drained"], true);
    assert_eq!(projected["summary"], serde_json::Value::Null);
    assert_eq!(projected["failure_diagnostic"], serde_json::Value::Null);
    let expected_event = serde_json::to_vec(&serde_json::json!({
        "seq": 7, "observed_at": "2026-01-10T10:05:00+00:00", "source_ts": null,
        "raw_offset": null, "task_id": task.as_str(), "kind": "task_finished",
        "status": "timed_out", "exit_code": 0, "summary": null, "observed": true,
        "product": "harflow", "format": "harflow.event", "v": 1,
        "product_version": hf_domain::ctl::identity::PRODUCT_VERSION
    }))
    .unwrap();
    assert_eq!(event, expected_event.as_slice());
}

fn expected_terminal(task: &str, baseline_header: &[u8]) -> Vec<u8> {
    let document: serde_json::Value = serde_json::from_str(r#"{
        "task_id": null, "backend": "claude", "repo_path": "/workspace/repo",
        "session_id": "123e4567-e89b-12d3-a456-426614174000",
        "status": "timed_out", "started_at": "2026-01-10T10:00:00+00:00",
        "title": "Initial task", "model": null, "continuation_of_task_id": null,
        "chain_root_task_id": null, "exit_code": 0, "finished_at": "2026-01-10T10:05:00+00:00",
        "output_drained": true, "output_capture": "observed_terminal",
        "duration_seconds": null, "parent_task_id": null, "auto_continue": 0,
        "spawned_by": null, "root_task_id": null, "depth": 0, "max_depth": null,
        "group": null, "lineage_detected": null, "live_input": true,
        "background_idle_seconds": null, "summary": null, "failure_diagnostic": null,
        "is_error": null, "total_cost_usd": null, "num_turns": null,
        "permission_denials": [], "denial_categories": [], "last_output_tail": [],
        "raw_stream_log": null, "reasoning_effort": null, "max_turns": null,
        "mcp_servers": [], "available_tool_count": null, "usage": null, "notices": [],
        "owner": null, "owned_by_live_server": null, "base_commit": null, "start_dirty": null,
        "outcome": null, "events_log": null, "resume_command": null, "extra_writable_paths": [],
        "extra_path_certification": null, "allowed_commands": [], "metadata_persisted": true,
        "note": "Runtime observer identity and backend metrics are not asserted by the durable projection.",
        "caller_approvals": false, "caller_write_approvals": false, "dispatch_origin": null,
        "interaction_owner": "caller", "last_captured_output_at": null, "messages": [],
        "pending_messages": [], "phase_slots": [], "queued_followup_count": null,
        "recovered": true, "responding_server": null, "observation_mode": "unknown",
        "observation_note": "Current responding-process identity is not persisted as historical task authority.",
        "queued_followups": {"state": "unavailable", "items": [], "omitted_final": 0},
        "artifact_summary": {"count": 0, "state": "unavailable"},
        "approval_summary": {"pending_count": 0, "awaiting_decision_count": 0,
            "delivery_uncertain_count": 0, "interaction_state": "approval_state_uncertain",
            "requests": [], "uncertainty_requests": [],
            "error": "Approval ledger unavailable; execution must be reconciled"},
        "recovery_activity": {"source": "backend_transcript", "display_only": true,
            "events": [], "next_cursor": null, "has_more": false, "reset": false,
            "notices": ["Transcript recovery requires confirmed capture loss"]},
        "input_channel": "closed", "freedom": "unrestricted",
        "supervision": {"capture_state": "observed_terminal", "last_captured_output_at": null,
            "last_captured_output_source": null, "live_input_state": "closed",
            "owner_state": "undecidable", "process_state": "undecidable"}
    }"#).unwrap();
    let mut document = document;
    document["task_id"] = task.into();
    let mut baseline: serde_json::Value = serde_json::from_slice(baseline_header).unwrap();
    document["enforcement"] = baseline
        .as_object_mut()
        .unwrap()
        .remove("enforcement")
        .unwrap();
    serde_json::to_vec(&document).unwrap()
}
