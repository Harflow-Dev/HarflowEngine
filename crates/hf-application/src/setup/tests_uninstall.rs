//! Uninstall and the mutation gate over a fake port, for the Claude desktop app.
use super::{
    install::{mutation_gate, uninstall},
    port::{EnvValue, FileRead},
    tests::{Fake, compact},
    tests_install::{DESKTOP, ask, object},
};
use hf_domain::{
    setup::{client::ClientId, config_edit::server_entry, outcome::Status},
    workflow::json::Json,
};
use std::collections::VecDeque;

const SERVER: &str = "/s/harflow-server";
const PATH_ENV: &str = "/s:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";

#[test]
fn uninstall_drops_only_our_entry_with_a_backup_and_needs_no_server() {
    let servers = object(vec![
        ("other", Json::int(1)),
        ("harflow", server_entry(SERVER, PATH_ENV)),
    ]);
    let fake = Fake::new().json_file(DESKTOP, object(vec![("mcpServers", servers)]));
    let report = uninstall(&fake, &ask(&[ClientId::ClaudeDesktop], &[], false));
    let row = &report.results[0];
    assert_eq!(row.status, Status::Removed);
    assert_eq!(row.detail, format!("removed harflow from {DESKTOP}"));
    assert_eq!(row.diagnostics.len(), 1);
    let want = compact(&object(vec![(
        "mcpServers",
        object(vec![("other", Json::int(1))]),
    )]));
    assert_eq!(fake.writes.borrow()[0].1, format!("{want}\n").into_bytes());
}

#[test]
fn uninstall_with_nothing_registered_writes_and_backs_up_nothing() {
    for file in [None, Some(object(vec![("mcpServers", object(Vec::new()))]))] {
        let mut fake = Fake::new();
        if let Some(config) = file {
            fake = fake.json_file(DESKTOP, config);
        }
        let report = uninstall(&fake, &ask(&[ClientId::ClaudeDesktop], &[], false));
        assert_eq!(report.results[0].status, Status::NotInstalled);
        assert_eq!(
            report.results[0].detail,
            format!("no harflow entry in {DESKTOP}")
        );
        assert!(fake.writes.borrow().is_empty() && fake.copies.borrow().is_empty());
    }
}

#[test]
fn an_uninstall_that_meets_a_concurrent_edit_or_a_bad_config_fails_that_row() {
    let servers = object(vec![("harflow", Json::int(1))]);
    let config = object(vec![("mcpServers", servers)]);
    let fake = Fake::new().json_file(DESKTOP, config.clone());
    let text = compact(&config);
    fake.queued.borrow_mut().insert(
        DESKTOP.into(),
        VecDeque::from([
            FileRead::Text(text.clone()),
            FileRead::Text(text),
            FileRead::Text("changed".into()),
        ]),
    );
    let report = uninstall(&fake, &ask(&[ClientId::ClaudeDesktop], &[], false));
    assert_eq!(report.results[0].status, Status::Failed);
    assert_eq!(
        report.results[0].diagnostics,
        ["Quit the Claude desktop app and try again."]
    );
    assert!(fake.writes.borrow().is_empty());
    let bad = Fake::new().file(DESKTOP, "bad");
    let report = uninstall(&bad, &ask(&[ClientId::ClaudeDesktop], &[], false));
    assert_eq!(report.results[0].status, Status::Failed);
}

#[test]
fn the_gate_refuses_every_marked_environment_and_passes_a_clean_one() {
    let mut fake = Fake::new();
    assert_eq!(mutation_gate(&fake), None);
    fake.env
        .insert("HARFLOW_ROOT_TASK_ID".into(), EnvValue::Utf8("abc".into()));
    assert!(
        mutation_gate(&fake)
            .unwrap()
            .starts_with("Foreign or conflicting")
    );
    let mut bad = Fake::new();
    bad.env.insert("HARFLOW_DEPTH".into(), EnvValue::Other);
    assert!(
        mutation_gate(&bad)
            .unwrap()
            .starts_with("HARFLOW_DEPTH is malformed")
    );
}
