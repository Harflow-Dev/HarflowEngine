#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::{
    bound::{HEADER_BYTES, bound_header, python_size},
    dispatch_observation::{apply, header as apply_header},
    task_docs::task_document,
};
use hf_application::ctl::task_reads::TaskView;
use hf_domain::{
    ctl::{
        caller::IdentityVerdict,
        task_projection::Projection,
        task_rows::{ChainRoot, DispatchObservation, TaskFacts, TaskRecord},
    },
    process::ProcessIdentity,
    task_read::TaskId,
};
use serde_json::{Map, Value, json};

const ID: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";

fn identity(pid: u32) -> ProcessIdentity {
    ProcessIdentity::new(
        pid,
        1_700_000_000,
        123_456,
        "abcdef01-2345-6789-abcd-ef0123456789".into(),
    )
    .unwrap()
}

fn view(header: Map<String, Value>) -> TaskView {
    let origin = identity(90);
    TaskView {
        record: TaskRecord {
            facts: TaskFacts {
                id: TaskId::new(ID.to_owned()).unwrap(),
                backend: "claude".into(),
                repo_path: "/repo".into(),
                session_id: "session".into(),
                status: "running".into(),
                exit_code: None,
                started_at: "2026-01-01T00:00:00+00:00".into(),
                started_at_us: 1_767_225_600_000_000,
                finished_at: None,
                finished_at_us: None,
                output_drained: false,
                title: None,
                model: None,
                continuation_of: None,
                chain_root: ChainRoot::Absent,
            },
            header: serde_json::to_vec(&header).unwrap(),
            status_blob: Some(
                json!({
                    "task_id": ID,
                    "adopted_after_restart": true,
                    "supervision": {
                        "dispatch_origin_state": "alive",
                        "adopted_after_restart": true,
                        "unrelated": "preserved"
                    }
                })
                .to_string()
                .into_bytes(),
            ),
            process: None,
            owner: None,
        },
        projection: Projection {
            status: "running".into(),
            active: true,
            identity_state: "uncertain",
            needs_reconciliation: true,
            note: None,
            observation_mode: "unknown",
            recovered: true,
        },
        supervision: None,
        observation: Some(DispatchObservation {
            origin: Some(origin.clone()),
            responder: Some(identity(91)),
            origin_state: Some(IdentityVerdict::Alive),
        }),
    }
}

fn protected_only_header() -> Map<String, Value> {
    let mut header = Map::new();
    header.insert("task_id".into(), json!(ID));
    for key in [
        "workflow_run_id",
        "parent_workflow_run_id",
        "root_workflow_run_id",
        "orchestrator_session_owner_run_id",
        "workflow_session_owner_run_id",
        "parent_task_id",
        "root_task_id",
        "spawned_by",
        "workflow_id",
        "workflow_builder",
    ] {
        header.insert(key.into(), json!("p".repeat(110)));
    }
    for index in 0..32 {
        header.insert(format!("optional_{index:02}"), json!("o".repeat(100)));
    }
    header.insert("transient".into(), json!({"payload": "x".repeat(3_000)}));
    header
}

#[test]
fn protected_only_pruning_preserves_the_admitted_header_and_neutralizes_diagnostics() {
    let task = view(protected_only_header());
    let document = task_document(&task, None).unwrap();
    let mut header = bound_header(&document);
    assert!(python_size(&Value::Object(header.clone())) <= HEADER_BYTES);
    assert!(header.contains_key("workflow_run_id"));
    assert!(header.contains_key("workflow_session_owner_run_id"));
    assert!(!header.contains_key("transient"));
    assert!(header.get("observation_mode").is_none());
    assert!(header.get("recovered").is_none());
    assert!(header.get("optional_00").is_none());
    assert!(header.get("supervision").is_none());

    let base_size = python_size(&Value::Object(header.clone()));
    let mut full = header.clone();
    apply(&mut full, &task, &None);
    let full_size = python_size(&Value::Object(full));
    assert!(full_size > HEADER_BYTES || full_size - base_size > 60);

    let mut spare = 60;
    let prior_spare = spare;
    apply_header(&mut header, &task, &mut spare);

    assert_eq!(header["task_id"], ID);
    assert_eq!(header["observation_mode"], "unknown");
    assert_eq!(header["recovered"], true);
    assert!(header.get("dispatch_origin").is_none_or(Value::is_null));
    assert!(header.get("responding_server").is_none());
    assert!(header.get("adopted_after_restart").is_none());
    assert!(header.get("supervision").is_none());
    assert!(spare < prior_spare);
    assert_eq!(
        prior_spare - spare,
        python_size(&Value::Object(header.clone())) - base_size
    );
    assert!(python_size(&Value::Object(header)) <= HEADER_BYTES);
}

#[test]
fn protected_header_at_zero_spare_keeps_its_shape_without_optional_diagnostics() {
    let task = view(protected_only_header());
    let document = task_document(&task, None).unwrap();
    let mut header = bound_header(&document);
    let original = header.clone();
    let mut spare = 0;
    apply_header(&mut header, &task, &mut spare);

    assert_eq!(header, original);
    assert!(header.get("observation_mode").is_none());
    assert!(header.get("recovered").is_none());
    assert!(header.get("needs_direct_lookup").is_none());
    assert!(header.get("dispatch_origin").is_none());
    assert!(header.get("responding_server").is_none());
    assert_eq!(spare, 0);
}

#[test]
fn legacy_direct_lookup_at_zero_page_spare_keeps_its_canonical_shape() {
    let task = view(Map::new());
    let mut oversized = Map::new();
    oversized.insert("task_id".into(), json!(ID));
    oversized.insert("status".into(), json!("running"));
    for key in [
        "workflow_run_id",
        "parent_workflow_run_id",
        "root_workflow_run_id",
        "orchestrator_session_owner_run_id",
        "workflow_session_owner_run_id",
        "parent_task_id",
        "last_output_tail",
        "summary",
        "root_task_id",
        "spawned_by",
        "kind",
        "execution_contract",
        "sessions",
        "finished_at",
        "resumed_at",
        "workflow_id",
        "workflow_builder",
        "settling",
        "status_reconciled",
        "needs_reconciliation",
    ] {
        oversized.insert(key.into(), json!("p".repeat(128)));
    }
    let mut header = bound_header(&oversized);
    assert_eq!(header["needs_direct_lookup"], true);
    assert_eq!(header["index_blocker"], "header_metadata_budget");
    let mut spare = 0;
    let original = header.clone();
    apply_header(&mut header, &task, &mut spare);

    assert_eq!(header, original);
    assert_eq!(header["task_id"], ID);
    assert_eq!(header["needs_direct_lookup"], true);
    assert_eq!(header["index_blocker"], "header_metadata_budget");
    assert!(header.get("observation_mode").is_none());
    assert!(header.get("recovered").is_none());
    assert!(header.get("dispatch_origin").is_none());
    assert!(header.get("responding_server").is_none());
    assert!(header.get("adopted_after_restart").is_none());
    assert!(python_size(&Value::Object(header)) <= HEADER_BYTES);
}
