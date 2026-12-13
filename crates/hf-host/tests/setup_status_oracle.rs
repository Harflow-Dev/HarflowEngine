#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

//! Replays the Python reference runs of `harflow-setup` (status, help, usage and setup_error
//! paths) against the built binary on temporary roots. Only the scenario root (`<ROOT>`) and the
//! value of `product_version` are normalized, and on Linux the default desktop config location,
//! which the capture made on macOS spells differently. Every other recorded difference is listed
//! in `DIFFERENCES` with the parity ledger row that owns it.
mod setup_status_support;
use hf_domain::workflow::json::Json;
use setup_status_support::{
    Root,
    differences::{Expect, differences},
    get, materialize, read_json, run_setup, text,
};

const FIXTURE: &str = "tests/fixtures/setup_status_oracle";

fn normalize(text: &str, root: &Root) -> String {
    let text = text.replace(root.text(), "<ROOT>");
    let marker = "\"product_version\": \"";
    match text.find(marker) {
        None => text,
        Some(at) => {
            let start = at + marker.len();
            let end = text[start..].find('"').map_or(text.len(), |n| start + n);
            format!("{}<VERSION>{}", &text[..start], &text[end..])
        }
    }
}

/// The macOS capture in the spelling of this platform: the default desktop config location and
/// the number of the "too many symbolic links" error.
fn platform_spelling(text: &str) -> String {
    if cfg!(target_os = "macos") {
        return text.to_owned();
    }
    text.replace(
        "Library/Application Support/Claude/claude_desktop_config.json",
        ".config/Claude/claude_desktop_config.json",
    )
    .replace("[Errno 62] Too many levels", "[Errno 40] Too many levels")
}

fn expected_for(id: &str, recorded: (i32, String, String)) -> (i32, String, String) {
    let recorded = (
        recorded.0,
        platform_spelling(&recorded.1),
        platform_spelling(&recorded.2),
    );
    let listed = differences();
    match listed
        .iter()
        .find(|entry| entry.id == id)
        .map(|entry| &entry.expect)
    {
        None => recorded,
        Some(Expect::Explicit {
            exit,
            stdout,
            stderr,
        }) => (*exit, stdout.clone(), stderr.clone()),
        Some(Expect::Spans { exit, pairs }) => {
            for (from, _) in pairs {
                let from = platform_spelling(from);
                let found = recorded.1.matches(&from).count() + recorded.2.matches(&from).count();
                assert_eq!(found, 1, "{id}: the span must occur exactly once: {from}");
            }
            let apply = |text: String| {
                pairs.iter().fold(text, |acc, (from, to)| {
                    acc.replace(&platform_spelling(from), &platform_spelling(to))
                })
            };
            (
                exit.unwrap_or(recorded.0),
                apply(recorded.1),
                apply(recorded.2),
            )
        }
    }
}

fn recorded_outcome(entry: &Json) -> (i32, String, String) {
    let exit = get(entry, "exit")
        .and_then(Json::as_int)
        .and_then(|n| n.to_i64())
        .unwrap();
    (
        i32::try_from(exit).unwrap(),
        text(entry, "stdout").unwrap().to_owned(),
        text(entry, "stderr").unwrap().to_owned(),
    )
}

#[test]
fn recorded_reference_runs_replay() {
    let scenarios = read_json(&format!("{FIXTURE}/scenarios.json"));
    let expected = read_json(&format!("{FIXTURE}/expected.json"));
    let (scenarios, expected) = (scenarios.as_array().unwrap(), expected.as_array().unwrap());
    assert_eq!(scenarios.len(), expected.len());
    let mut failures = Vec::new();
    for (scenario, recorded) in scenarios.iter().zip(expected) {
        let id = text(scenario, "id").unwrap();
        assert_eq!(text(recorded, "id"), Some(id));
        let root = Root::new("oracle");
        let (argv, env) = materialize(&root, scenario);
        let ran = run_setup(&root, &argv, &env);
        let actual = (
            ran.exit,
            normalize(&ran.stdout, &root),
            normalize(&ran.stderr, &root),
        );
        let want = expected_for(id, recorded_outcome(recorded));
        let plain = {
            let (exit, out, err) = recorded_outcome(recorded);
            (exit, platform_spelling(&out), platform_spelling(&err))
        };
        if differences().iter().any(|entry| entry.id == id) && want == plain {
            failures.push(format!(
                "{id}: the listed difference changes nothing in the recording"
            ));
        }
        if actual != want {
            failures.push(format!(
                "{id} {argv:?}\n  expected {want:?}\n  recorded {:?}\n  actual   {actual:?}",
                recorded_outcome(recorded)
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} scenarios differ:\n{}",
        failures.len(),
        scenarios.len(),
        failures.join("\n")
    );
}

#[test]
fn every_listed_difference_names_a_recorded_scenario_and_a_ledger_row() {
    let expected = read_json(&format!("{FIXTURE}/expected.json"));
    let ids: Vec<&str> = expected
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| text(entry, "id"))
        .collect();
    for entry in &differences() {
        assert!(
            ids.contains(&entry.id.as_str()),
            "unknown scenario {}",
            entry.id
        );
        assert!(entry.row.starts_with("P28A-"), "{}", entry.id);
        assert!(!entry.reason.is_empty());
    }
}
