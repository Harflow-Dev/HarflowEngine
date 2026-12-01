#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! The private statistics stream stages complete LF-terminated frames before exposure.
use hf_application::ctl::task_reads::{StatisticsObservation, StatsMeta};
use hf_domain::ctl::statistics::Diagnostic;
use hf_domain::ctl::statistics_time::Retention;
use hf_domain::{
    ctl::{statistics::StatItem, task_rows::ChainRoot},
    task_read::TaskId,
};
use hf_interfaces::ctl::statistics_stream::{
    LINE_BYTES, StatisticsStreamError, StatsDoc, render_statistics_stream,
};
use serde_json::Value;
use std::time::{Duration, Instant};

fn doc<'a>(root: &'a str, retention: Retention) -> StatsDoc<'a> {
    StatsDoc {
        root,
        bounds: None,
        now: None,
        retention,
    }
}

fn item(name: &str, title: String) -> StatItem {
    StatItem {
        task: TaskId::new(name.to_owned()).unwrap(),
        started_at: 1_768_039_200.0,
        finished_at: 1_768_039_201.0,
        status: "completed".into(),
        repo_path: "/repo".into(),
        title: Some(title),
        elapsed_seconds: 1.0,
        continuation_of: None,
        chain_root: ChainRoot::Absent,
        backend: "claude".into(),
        model: None,
    }
}

fn parsed(line: &str) -> Value {
    assert!(line.ends_with('\n'));
    serde_json::from_str(line.trim_end()).unwrap()
}

#[test]
fn escaped_items_split_by_encoded_bytes_with_ordered_frames_and_exact_counts() {
    let title = "\u{0001}".repeat(25_000);
    let items = vec![
        item("task-001", title.clone()),
        item("task-002", title.clone()),
    ];
    let observation = StatisticsObservation::Ready {
        meta: StatsMeta {
            generation: "a".repeat(64),
            eligible: items.len(),
            diagnostics: Vec::new(),
        },
        items,
    };
    let days = "1000000000000000000000000000000";
    let stream = render_statistics_stream(
        observation,
        &doc("/state", Retention::Days(days.into())),
        Instant::now() + Duration::from_secs(10),
    )
    .unwrap();
    let frames = stream.frames();
    assert_eq!(frames.len(), 4);
    assert!(frames.iter().all(|frame| frame.len() <= LINE_BYTES));

    let begin = parsed(&frames[0]);
    assert_eq!(begin["kind"], "begin");
    assert_eq!(begin["sequence"], 0);
    assert!(frames[0].contains(&format!("\"days\": {days}")));

    let first_items = parsed(&frames[1]);
    let second_items = parsed(&frames[2]);
    assert_eq!(
        (
            first_items["kind"].as_str(),
            first_items["sequence"].as_u64()
        ),
        (Some("items"), Some(1))
    );
    assert_eq!(
        (
            second_items["kind"].as_str(),
            second_items["sequence"].as_u64()
        ),
        (Some("items"), Some(2))
    );
    assert_eq!(first_items["items"].as_array().unwrap().len(), 1);
    assert_eq!(second_items["items"].as_array().unwrap().len(), 1);
    assert_eq!(first_items["items"][0]["title"], title);
    assert_eq!(second_items["items"][0]["title"], title);

    let complete = parsed(&frames[3]);
    assert_eq!(complete["kind"], "complete");
    assert_eq!(complete["sequence"], 3);
    assert_eq!(complete["item_frame_count"], 2);
    assert_eq!(complete["item_count"], 2);
    assert_eq!(
        first_items["items"].as_array().unwrap().len()
            + second_items["items"].as_array().unwrap().len(),
        complete["item_count"].as_u64().unwrap() as usize
    );
}

#[test]
fn unavailable_and_preparing_are_terminal_metadata_frames() {
    let diagnostic = Diagnostic::new("source_unavailable", "not complete");
    for (observation, kind, state) in [
        (
            StatisticsObservation::Unavailable(vec![diagnostic.clone()]),
            "unavailable",
            "unavailable",
        ),
        (
            StatisticsObservation::Preparing(vec![diagnostic.clone()]),
            "preparing",
            "preparing",
        ),
    ] {
        let stream = render_statistics_stream(
            observation,
            &doc("/state", Retention::Disabled),
            Instant::now() + Duration::from_secs(10),
        )
        .unwrap();
        assert_eq!(stream.frames().len(), 1);
        let frame = parsed(&stream.frames()[0]);
        assert_eq!(frame["kind"], kind);
        assert_eq!(frame["sequence"], 0);
        assert_eq!(frame["metadata"]["state"], state);
        assert!(
            !frame["metadata"].as_object().unwrap().contains_key("items"),
            "terminal metadata must not carry a partial item list"
        );
    }
}

#[test]
fn expired_render_deadline_returns_no_staged_stream() {
    let observation = StatisticsObservation::Ready {
        meta: StatsMeta {
            generation: "g".repeat(64),
            eligible: 0,
            diagnostics: Vec::new(),
        },
        items: Vec::new(),
    };
    let expired = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
    assert_eq!(
        render_statistics_stream(observation, &doc("/state", Retention::Disabled), expired)
            .unwrap_err(),
        StatisticsStreamError::Deadline
    );
}
