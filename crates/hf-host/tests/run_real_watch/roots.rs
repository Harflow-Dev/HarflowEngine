use super::{Budget, command::Capture, cursor::field, scratch};
use hf_domain::workflow::json::Json;
use std::{fs, time::Duration};

pub fn check(budget: &Budget) {
    for kind in ["missing", "empty", "locks"] {
        let scratch = scratch(kind);
        let _retain = super::RetainFailure(&scratch);
        if kind != "missing" {
            fs::create_dir(&scratch.root).unwrap();
        }
        if kind == "locks" {
            for name in ["store.lock", "io.lock"] {
                fs::write(scratch.root.join(name), []).unwrap();
            }
        }
        let before = entries(&scratch.root);
        let reply = Capture::spawn(&scratch, "", &["task-list-watch", "--json"], &[])
            .within(budget, Duration::from_secs(3));
        assert_eq!(reply.code, Some(0), "{reply:?}");
        let document = reply.json();
        let result = field(&document, "result");
        assert_eq!(field(result, "state").as_str(), Some("unavailable"));
        assert_eq!(field(result, "reason").as_str(), Some("state_missing"));
        assert_eq!(field(result, "cursor"), &Json::Null);
        assert_eq!(entries(&scratch.root), before);
        assert_eq!(scratch.root.exists(), kind != "missing");
    }
    let scratch = scratch("marker");
    let _retain = super::RetainFailure(&scratch);
    let reply = Capture::spawn(
        &scratch,
        "",
        &["task-list-watch", "--json"],
        &[("HARFLOW_TASK_ID", "")],
    )
    .within(budget, Duration::from_secs(3));
    assert_eq!(reply.code, Some(1), "{reply:?}");
    assert_eq!(
        field(field(&reply.json(), "error"), "code").as_str(),
        Some("agent_caller"),
        "{reply:?}"
    );
    assert!(!scratch.root.exists());
}
fn entries(root: &std::path::Path) -> Vec<(std::ffi::OsString, bool, bool, Vec<u8>)> {
    let mut entries = Vec::new();
    if root.exists() {
        for entry in fs::read_dir(root).unwrap() {
            let entry = entry.unwrap();
            let kind = entry.file_type().unwrap();
            assert!(kind.is_file(), "unexpected root entry");
            entries.push((
                entry.file_name(),
                kind.is_file(),
                kind.is_symlink(),
                fs::read(entry.path()).unwrap(),
            ));
        }
    }
    entries.sort();
    entries
}
