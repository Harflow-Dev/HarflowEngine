#![cfg(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux"))]
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! Scratch-only command composition checks for the experimental watch command.
mod ctl_reads_store_support;
use ctl_reads_store_support::*;

fn body(output: &std::process::Output) -> String {
    assert_eq!(output.status.code(), Some(0), "{}", text(output));
    text(output)
}

fn cursor(document: &str) -> String {
    const KEY: &str = "\"cursor\":\"";
    let value = &document[document.find(KEY).expect("cursor key") + KEY.len()..];
    value[..value.find('"').expect("cursor end")].to_owned()
}

#[test]
fn missing_root_is_not_created_and_version_info_advertises_watch() {
    let _one = exclusive();
    let scratch = scratch("watch-missing");
    let missing = scratch.0.join("missing");
    let output = ctl(&missing, &["task-list-watch"]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output));
    let missing_result = text(&output);
    assert!(missing_result.contains("\"state\":\"unavailable\""));
    assert!(missing_result.contains("\"cursor\":null"));
    assert!(missing_result.contains("\"reason\":\"state_missing\""));
    assert!(!missing.exists(), "watch must not create a missing root");

    let version = body(&ctl(&missing, &["version-info"]));
    assert!(version.contains("\"task-list-watch.v1\""));
}

#[test]
fn initialized_empty_store_produces_baseline_then_zero_wait_timeout() {
    let _one = exclusive();
    let scratch = scratch("watch-roundtrip");
    let root = scratch.0.join("store");
    let writer = store(&root);
    drop(writer);

    let baseline = body(&ctl(&root, &["task-list-watch"]));
    assert!(baseline.contains("\"format\":\"harflow.ctl\""));
    assert!(baseline.contains("\"v\":1"));
    assert!(baseline.contains("\"product\":\"harflow\""));
    assert!(baseline.contains("\"product_version\":"));
    assert!(baseline.contains("\"state\":\"baseline\""));
    assert!(!baseline.contains("\"reason\":"));

    let cursor = cursor(&baseline);
    let timeout = body(&ctl(
        &root,
        &[
            "task-list-watch",
            "--cursor",
            &cursor,
            "--wait-seconds",
            "0",
        ],
    ));
    assert!(timeout.contains("\"state\":\"timeout\""));
    assert!(timeout.contains("\"cursor\":\""));
    assert!(!timeout.contains("\"reason\":"));
}

#[test]
fn empty_present_marker_refuses_even_a_missing_root_without_creating_it() {
    let _one = exclusive();
    let scratch = scratch("watch-empty-marker");
    let missing = scratch.0.join("missing");
    let output = ctl_env(&missing, &["task-list-watch"], &[("HARFLOW_TASK_ID", "")]);
    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    let failure = text(&output);
    assert!(failure.contains("\"code\":\"agent_caller\""));
    assert!(failure.contains("Task-list watch requires a verified direct caller:"));
    assert!(
        !missing.exists(),
        "a marker refusal must not create the root"
    );
}
