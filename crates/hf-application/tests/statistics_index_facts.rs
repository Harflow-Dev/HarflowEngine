#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! The typed, window-independent facts exported from a qualified Statistics snapshot.

use hf_domain::{
    ctl::{
        statistics::{StatFacts, StatOutcome, StatSource, analyze},
        statistics_time::bound_micros,
        task_rows::ChainRoot,
    },
    task_read::TaskId,
};

fn id(text: &str) -> TaskId {
    TaskId::new(text.to_owned()).unwrap()
}

fn micros(text: &str) -> i64 {
    bound_micros(text).unwrap()
}

fn task(
    name: &str,
    status: &str,
    started_at_us: i64,
    finished_at_us: Option<i64>,
    continuation_of: Option<&str>,
) -> StatSource {
    StatSource::Task(Box::new(StatFacts {
        id: id(name),
        status: status.into(),
        started_at: "source spelling is not used".into(),
        started_at_us,
        finished_at: None,
        finished_at_us,
        exit_code: None,
        title: Some(name.into()),
        backend: "claude".into(),
        model: None,
        repo_path: "/repo".into(),
        continuation_of: continuation_of.map(id),
        chain_root: ChainRoot::qualify(None),
    }))
}

fn never_expired() -> bool {
    false
}

#[test]
fn facts_export_ready_unresolved_invalid_and_nonterminal_with_normalized_seconds() {
    let sources = vec![
        task(
            "a-ready",
            "completed",
            micros("2026-01-10T10:00:00.123456Z"),
            Some(micros("2026-01-10T10:00:02.123456Z")),
            None,
        ),
        task(
            "b-invalid",
            "failed",
            micros("2026-01-10T10:01:00Z"),
            Some(micros("2026-01-10T10:00:59Z")),
            None,
        ),
        task(
            "c-unresolved",
            "completed",
            micros("2026-01-10T10:02:00Z"),
            None,
            Some("missing-parent"),
        ),
        task(
            "d-running",
            "running",
            micros("2026-01-10T10:03:00Z"),
            None,
            Some("missing-running-parent"),
        ),
    ];
    let qualified = analyze(&sources, &never_expired).unwrap();
    let facts: Vec<_> = qualified.facts().collect();

    assert_eq!(
        facts
            .iter()
            .map(|row| row.facts.id.as_str())
            .collect::<Vec<_>>(),
        ["a-ready", "b-invalid", "c-unresolved", "d-running",]
    );
    assert_eq!(facts[0].start_seconds, 1_768_039_200.123456);
    let StatOutcome::Ready(item) = &facts[0].outcome else {
        panic!("expected ready item, got {:?}", facts[0].outcome);
    };
    assert_eq!(item.elapsed_seconds, 2.0);
    assert!(matches!(facts[1].outcome, StatOutcome::InvalidCompletion));
    assert!(matches!(facts[2].outcome, StatOutcome::UnknownAncestry));
    assert!(matches!(facts[3].outcome, StatOutcome::NonTerminal));
}

#[test]
fn linked_ancestors_and_issue_scope_preserve_the_qualified_closure() {
    let sources = vec![
        task(
            "a-child",
            "completed",
            micros("2026-01-10T10:00:00Z"),
            Some(micros("2026-01-10T10:01:00Z")),
            Some("b-parent"),
        ),
        task(
            "b-parent",
            "completed",
            micros("2026-01-10T09:00:00Z"),
            Some(micros("2026-01-10T09:01:00Z")),
            Some("missing-grandparent"),
        ),
    ];
    let qualified = analyze(&sources, &never_expired).unwrap();
    let facts: Vec<_> = qualified.facts().collect();
    assert_eq!(facts[0].facts.id.as_str(), "a-child");
    assert_eq!(
        facts[0].linked_ancestors().collect::<Vec<_>>(),
        ["b-parent", "missing-grandparent"]
    );

    let issues: Vec<_> = qualified
        .ancestry_issues()
        .map(|(scope, diagnostic)| (scope.to_vec(), diagnostic.code.clone()))
        .collect();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].0, ["a-child", "b-parent", "missing-grandparent"]);
    assert_eq!(issues[0].1, "ownership_unavailable");
}

#[test]
fn unreadable_sources_export_global_diagnostics_in_source_order() {
    let sources = vec![
        StatSource::Unreadable {
            id: "a-bad".into(),
            code: "unreadable_first",
        },
        task(
            "b-valid",
            "completed",
            micros("2026-01-10T10:00:00Z"),
            Some(micros("2026-01-10T10:01:00Z")),
            None,
        ),
        StatSource::Unreadable {
            id: "c-bad".into(),
            code: "unreadable_second",
        },
    ];
    let qualified = analyze(&sources, &never_expired).unwrap();
    let unreadable: Vec<_> = qualified.unreadable_diagnostics().collect();
    assert_eq!(
        unreadable
            .iter()
            .map(|d| d.code.as_str())
            .collect::<Vec<_>>(),
        ["unreadable_first", "unreadable_second",]
    );
    assert_eq!(unreadable[0].message, "task:a-bad");
    assert_eq!(unreadable[1].message, "task:c-bad");
}
