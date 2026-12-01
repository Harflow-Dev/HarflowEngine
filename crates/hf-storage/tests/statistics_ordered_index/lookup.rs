//! Exact-task lookup behavior for the optional ordered statistics index.

use super::*;

fn lookup(
    root: &Root,
    limits: Limits,
    tasks: &[TaskId],
    until: std::time::Instant,
) -> hf_storage::Result<Option<Vec<Option<StatisticsIndexRow>>>> {
    let session = ReadSession::open(&root.path, limits, deadline(), common::lease::lease_port())?;
    let mut result = None;
    session.snapshot(deadline(), |snapshot| {
        result = Some(snapshot.statistics_index_lookup(tasks, until)?);
        Ok(())
    })?;
    Ok(result.unwrap())
}

fn publish_rows(root: &Root, rows: &[StatisticsIndexRow]) {
    let writer = open_writer(root, default_limits());
    let stamp = writer.enable_statistics_index(deadline()).unwrap();
    assert_eq!(
        writer
            .publish_statistics_rows(&stamp, b"meta", rows, deadline())
            .unwrap(),
        StatisticsIndexPublish::Published
    );
}

#[test]
fn lookup_preserves_input_order_duplicates_and_missing_tasks_without_range_filtering() {
    let root = make_root(vec![task("seed")]);
    publish_rows(
        &root,
        &[
            row("early", -100.0, b"early"),
            row("zero", -0.0, b"zero"),
            row("late", 10_000.0, b"late"),
        ],
    );

    let found = lookup(
        &root,
        host(),
        &[
            id("late"),
            id("missing"),
            id("early"),
            id("late"),
            id("zero"),
        ],
        deadline(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        found,
        [
            Some(row("late", 10_000.0, b"late")),
            None,
            Some(row("early", -100.0, b"early")),
            Some(row("late", 10_000.0, b"late")),
            Some(row("zero", 0.0, b"zero")),
        ]
    );
}

#[test]
fn lookup_returns_empty_for_present_index_and_none_for_missing_or_stale_index() {
    let absent = make_root(vec![task("seed")]);
    assert!(lookup(&absent, host(), &[], deadline()).unwrap().is_none());

    let present = make_root(vec![task("seed")]);
    publish_rows(&present, &[]);
    assert_eq!(
        lookup(&present, host(), &[], deadline()).unwrap(),
        Some(vec![])
    );

    let stale = make_root(vec![task("seed")]);
    publish_rows(&stale, &[row("seed", 1.0, b"payload")]);
    let writer = open_writer(&stale, default_limits());
    writer
        .add_task_fixture(&task("changed"), deadline())
        .unwrap();
    drop(writer);
    assert!(
        lookup(&stale, host(), &[id("seed")], deadline())
            .unwrap()
            .is_none()
    );
}

#[test]
fn lookup_rejects_more_than_one_hundred_or_session_row_limit() {
    let root = make_root(vec![task("seed")]);
    publish_rows(&root, &[]);

    let hundred_and_one = (0..101)
        .map(|n| id(&format!("missing-{n}")))
        .collect::<Vec<_>>();
    assert!(matches!(
        lookup(&root, host(), &hundred_and_one, deadline()),
        Err(Error::InvalidTaskQuery)
    ));

    let narrow = Limits {
        max_rows: 2,
        max_bytes: 1024,
    };
    assert!(matches!(
        lookup(&root, narrow, &[id("a"), id("b"), id("c")], deadline()),
        Err(Error::InvalidTaskQuery)
    ));
}

#[test]
fn lookup_duplicate_payloads_count_again_and_budget_refusal_is_atomic() {
    let root = make_root(vec![task("seed")]);
    publish_rows(&root, &[row("large", 1.0, b"123456")]);
    let narrow = Limits {
        max_rows: 10,
        max_bytes: 10,
    };
    let with_miss = lookup(
        &root,
        Limits {
            max_rows: 2,
            max_bytes: 6,
        },
        &[id("missing"), id("large")],
        deadline(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(with_miss, [None, Some(row("large", 1.0, b"123456"))]);

    let result = lookup(
        &root,
        narrow,
        &[id("large"), id("missing"), id("large")],
        deadline(),
    );
    assert!(matches!(result, Err(Error::LimitExceeded)), "{result:?}");

    // A single payload that fits still succeeds and demonstrates the row returned before
    // the duplicated hit exhausts the aggregate byte budget.
    let at_limit = lookup(
        &root,
        Limits {
            max_rows: 10,
            max_bytes: 6,
        },
        &[id("large")],
        deadline(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(at_limit, [Some(row("large", 1.0, b"123456"))]);
}

#[test]
fn lookup_digest_corruption_and_expired_foreground_deadline_are_refused() {
    let root = make_root(vec![task("seed")]);
    publish_rows(&root, &[row("seed", 1.0, b"intact")]);

    let past = std::time::Instant::now()
        .checked_sub(std::time::Duration::from_secs(1))
        .unwrap();
    assert!(matches!(
        lookup(&root, host(), &[id("seed")], past),
        Err(Error::DeadlineExceeded)
    ));

    edit_main(
        &root.path,
        "UPDATE statistics_ordered_rows SET payload=x'626164' WHERE task='seed'",
    );
    assert!(matches!(
        lookup(&root, host(), &[id("seed")], deadline()),
        Err(Error::StatisticsIndexUnavailable)
    ));

    let malformed = make_root(vec![task("seed")]);
    publish_rows(&malformed, &[row("seed", 1.0, b"intact")]);
    edit_main(
        &malformed.path,
        "UPDATE statistics_ordered_rows SET started_at='bad' WHERE task='seed'",
    );
    assert!(matches!(
        lookup(&malformed, host(), &[id("seed")], deadline()),
        Err(Error::StatisticsIndexUnavailable)
    ));
}
