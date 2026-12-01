#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use hf_domain::{
    ctl::{
        statistics::{Diagnostic, StatFacts, StatSource, analyze, generation_entries},
        statistics_time::{bound_micros, bounds},
        task_rows::ChainRoot,
    },
    task_read::TaskId,
};

fn id(text: &str) -> TaskId {
    TaskId::new(text.to_owned()).unwrap()
}

fn facts(
    task_id: &str,
    status: &str,
    started_at: &str,
    started_at_us: i64,
    finished_at: Option<&str>,
    finished_at_us: Option<i64>,
    continuation_of: Option<&str>,
) -> StatSource {
    StatSource::Task(Box::new(StatFacts {
        id: id(task_id),
        status: status.to_owned(),
        started_at: started_at.to_owned(),
        started_at_us,
        finished_at: finished_at.map(str::to_owned),
        finished_at_us,
        exit_code: Some(0),
        title: Some(task_id.to_owned()),
        backend: "claude".to_owned(),
        model: None,
        repo_path: "/repo".to_owned(),
        continuation_of: continuation_of.map(id),
        chain_root: ChainRoot::qualify(None),
    }))
}

fn instant(text: &str) -> i64 {
    bound_micros(text).unwrap()
}

fn window(since: &str, before: &str) -> hf_domain::ctl::statistics_time::Bounds {
    bounds(since, before).unwrap()
}

fn never_expired() -> bool {
    false
}

#[test]
fn one_ancestry_analysis_projects_multiple_windows_with_expected_order() {
    // Sources arrive in task-id order. Both windows are projected from the
    // same qualified source snapshot, while results retain the established
    // ascending start-time then task-id order.
    let sources = vec![
        facts(
            "a-earlier",
            "completed",
            "2026-01-10T09:00:00Z",
            instant("2026-01-10T09:00:00Z"),
            Some("2026-01-10T09:01:00Z"),
            Some(instant("2026-01-10T09:01:00Z")),
            None,
        ),
        facts(
            "b-later",
            "failed",
            "2026-01-10T09:02:00Z",
            instant("2026-01-10T09:02:00Z"),
            Some("2026-01-10T09:03:00Z"),
            Some(instant("2026-01-10T09:03:00Z")),
            None,
        ),
        facts(
            "c-next-day",
            "completed",
            "2026-01-11T09:00:00Z",
            instant("2026-01-11T09:00:00Z"),
            Some("2026-01-11T09:01:00Z"),
            Some(instant("2026-01-11T09:01:00Z")),
            None,
        ),
    ];
    let analysis = analyze(&sources, &never_expired).unwrap();

    let first = analysis
        .project_window(
            &window("2026-01-10T00:00:00Z", "2026-01-11T00:00:00Z"),
            &never_expired,
        )
        .unwrap();
    assert!(first.complete);
    assert_eq!(
        first
            .items
            .iter()
            .map(|row| row.task.as_str())
            .collect::<Vec<_>>(),
        ["a-earlier", "b-later"],
    );
    assert_eq!(first.diagnostics, Vec::<Diagnostic>::new());

    let second = analysis
        .project_window(
            &window("2026-01-11T00:00:00Z", "2026-01-12T00:00:00Z"),
            &never_expired,
        )
        .unwrap();
    assert!(second.complete);
    assert_eq!(
        second
            .items
            .iter()
            .map(|row| row.task.as_str())
            .collect::<Vec<_>>(),
        ["c-next-day"],
    );
    assert_eq!(second.relevant, ["c-next-day"]);
}

#[test]
fn unrelated_out_of_window_missing_ancestry_does_not_poison_window() {
    let sources = vec![
        facts(
            "child-in-window",
            "completed",
            "2026-01-10T09:00:00Z",
            instant("2026-01-10T09:00:00Z"),
            Some("2026-01-10T09:01:00Z"),
            Some(instant("2026-01-10T09:01:00Z")),
            None,
        ),
        facts(
            "old-orphan",
            "completed",
            "2025-12-01T09:00:00Z",
            instant("2025-12-01T09:00:00Z"),
            Some("2025-12-01T09:01:00Z"),
            Some(instant("2025-12-01T09:01:00Z")),
            Some("missing-parent"),
        ),
    ];
    let analysis = analyze(&sources, &never_expired).unwrap();
    let projected = analysis
        .project_window(
            &window("2026-01-10T00:00:00Z", "2026-01-11T00:00:00Z"),
            &never_expired,
        )
        .unwrap();

    assert!(projected.complete);
    assert_eq!(projected.diagnostics, Vec::<Diagnostic>::new());
    assert_eq!(projected.relevant, ["child-in-window"]);
    assert_eq!(projected.items.len(), 1);
}

#[test]
fn in_window_continuation_includes_pre_window_parent_in_generation_dependencies() {
    let sources = vec![
        facts(
            "child-finished",
            "completed",
            "2026-01-10T09:00:00Z",
            instant("2026-01-10T09:00:00Z"),
            Some("2026-01-10T09:02:00Z"),
            Some(instant("2026-01-10T09:02:00Z")),
            Some("parent-running"),
        ),
        facts(
            "parent-running",
            "running",
            "2026-01-01T09:00:00Z",
            instant("2026-01-01T09:00:00Z"),
            None,
            None,
            None,
        ),
    ];
    let analysis = analyze(&sources, &never_expired).unwrap();
    let projected = analysis
        .project_window(
            &window("2026-01-10T00:00:00Z", "2026-01-11T00:00:00Z"),
            &never_expired,
        )
        .unwrap();

    assert!(projected.complete);
    assert_eq!(projected.items.len(), 1);
    assert_eq!(projected.items[0].execution_kind(), "continuation");
    assert_eq!(projected.relevant, ["child-finished", "parent-running"]);

    let entries = generation_entries(&sources, &projected.relevant);
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.facts.id.as_str())
            .collect::<Vec<_>>(),
        ["child-finished", "parent-running"]
    );
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.identity_only)
            .collect::<Vec<_>>(),
        [false, true]
    );
}

#[test]
fn each_window_observes_its_own_deadline_and_expiration_does_not_consume_analysis() {
    let sources = vec![facts(
        "one",
        "completed",
        "2026-01-10T09:00:00Z",
        instant("2026-01-10T09:00:00Z"),
        Some("2026-01-10T09:01:00Z"),
        Some(instant("2026-01-10T09:01:00Z")),
        None,
    )];
    assert!(analyze(&sources, &|| true).is_err());

    let analysis = analyze(&sources, &never_expired).unwrap();
    assert!(
        analysis
            .project_window(
                &window("2026-01-10T00:00:00Z", "2026-01-11T00:00:00Z"),
                &|| true,
            )
            .is_err()
    );
    let fresh_window_budget = analysis
        .project_window(
            &window("2026-01-10T00:00:00Z", "2026-01-11T00:00:00Z"),
            &never_expired,
        )
        .unwrap();
    assert!(fresh_window_budget.complete);
    assert_eq!(fresh_window_budget.items.len(), 1);
}

#[test]
fn unreadable_source_remains_a_global_failure_after_reuse() {
    let sources = vec![
        facts(
            "one",
            "completed",
            "2026-01-10T09:00:00Z",
            instant("2026-01-10T09:00:00Z"),
            Some("2026-01-10T09:01:00Z"),
            Some(instant("2026-01-10T09:01:00Z")),
            None,
        ),
        StatSource::Unreadable {
            id: "opaque".into(),
            code: "source_oversized",
        },
    ];
    let analysis = analyze(&sources, &never_expired).unwrap();
    for bounds in [
        window("2026-01-10T00:00:00Z", "2026-01-11T00:00:00Z"),
        window("2026-01-11T00:00:00Z", "2026-01-12T00:00:00Z"),
    ] {
        let projected = analysis.project_window(&bounds, &never_expired).unwrap();
        assert!(!projected.complete);
        assert_eq!(
            projected.diagnostics,
            [Diagnostic {
                code: "source_oversized".into(),
                message: "task:opaque".into(),
            }]
        );
    }
}
