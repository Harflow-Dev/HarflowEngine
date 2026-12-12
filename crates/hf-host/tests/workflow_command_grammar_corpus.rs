#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! The production backend table agrees with the R10-A recorded `allowed_commands` outcomes.
mod workflow_parity_support;

use hf_application::workflow::ports::BackendCatalog;
use hf_domain::workflow::json::Json;
use hf_domain::workflow::vocab::Freedom;
use hf_host::workflow_catalog::HostBackends;
use workflow_parity_support::read_fixture;

#[test]
fn recorded_command_outcomes_agree_with_the_production_table() {
    let Json::Object(document) = read_fixture("backend_facts.json") else {
        panic!("not an object");
    };
    let Some(Json::Array(outcomes)) = document.get("command_outcomes") else {
        panic!("no outcomes");
    };
    let mut failures = Vec::new();
    for entry in outcomes {
        let entry = entry.as_object().unwrap();
        let backend = entry.get("backend").and_then(Json::as_str).unwrap();
        let freedom = Freedom::parse(entry.get("freedom").and_then(Json::as_str).unwrap()).unwrap();
        let patterns = entry.get("patterns").unwrap();
        let outcome = entry.get("outcome").and_then(Json::as_object).unwrap();
        let want = match outcome.get("ok") {
            Some(Json::Bool(true)) => Ok(()),
            _ => Err(outcome
                .get("message")
                .and_then(Json::as_str)
                .unwrap()
                .to_string()),
        };
        let table = HostBackends;
        let got = table.command_bounds(patterns).and_then(|list| {
            if list.is_empty() {
                return Ok(());
            }
            table.check_allowed_commands(backend, &list, freedom)
        });
        if got != want {
            failures.push(format!(
                "{backend} {freedom:?} {patterns:?}: {got:?} != {want:?}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
