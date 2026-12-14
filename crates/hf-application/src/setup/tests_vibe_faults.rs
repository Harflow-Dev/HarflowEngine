//! Mistral Vibe and opencode installs and uninstalls when a command cannot be trusted, times out,
//! cannot start or prints bytes that are not text: each step keeps Python's row, an untrusted run
//! is `unknown`, and nothing destructive follows it.
use super::{
    port::RunOutcome,
    tests_cli_faults::classes,
    tests_cli_install::{install_row, out, remove_row},
    tests_install::with_server,
    tests_vibe_flow::{ABSENT, ADD, ADDED, ALREADY, CONFLICT, NOTE, REMOVED, rig, with_config},
};
use hf_domain::setup::{client::ClientId, outcome::Status};

#[test]
fn an_untrusted_run_is_unknown_at_every_step_and_nothing_destructive_follows() {
    let bases = [out(0, ADDED), out(0, ALREADY), out(2, CONFLICT)];
    for base in &bases {
        for (why, fault) in classes() {
            let fake = rig(vec![fault(base.clone()), out(0, REMOVED), out(0, ADDED)]);
            let row = install_row(&fake, ClientId::Vibe, false);
            assert_eq!(row.status, Status::Unknown, "{why}");
            assert_eq!(row.diagnostics, [why]);
            assert_eq!(fake.runs.borrow().len(), 1, "no replacement after {why}");
        }
    }
    for base in [out(0, REMOVED), out(0, ABSENT)] {
        for (why, fault) in classes() {
            let fake = rig(vec![out(0, ALREADY), fault(base.clone()), out(0, ADDED)]);
            let row = install_row(&fake, ClientId::Vibe, false);
            assert_eq!(row.status, Status::Unknown, "{why}");
            assert_eq!(fake.runs.borrow().len(), 2, "no re-add after {why}");
            assert!(row.detail.contains("removing it could not be confirmed"));
            assert_eq!(row.diagnostics.last().map(String::as_str), Some(why));
        }
    }
    for (why, fault) in classes() {
        let replies = vec![out(0, ALREADY), out(0, REMOVED), fault(out(0, ADDED))];
        let fake = rig(replies);
        let row = install_row(&fake, ClientId::Vibe, false);
        assert_eq!(row.status, Status::Unknown, "{why}");
        assert_eq!(row.steps.len(), 3);
        assert!(row.diagnostics[0].starts_with("if nothing is registered, run: vibe mcp add"));
        assert_eq!(row.diagnostics.last().map(String::as_str), Some(why));
    }
}

#[test]
fn an_untrusted_opencode_add_is_unknown() {
    for (why, fault) in classes() {
        let fake = with_server().tool("opencode", "/c/opencode");
        fake.scripted.borrow_mut().push_back(fault(out(0, "")));
        let row = install_row(&fake, ClientId::Opencode, false);
        assert_eq!(row.status, Status::Unknown, "{why}");
        assert_eq!(row.diagnostics, [why]);
    }
}

#[test]
fn timeouts_and_launch_failures_keep_the_python_rows() {
    let late = || RunOutcome {
        timed_out: true,
        ..RunOutcome::default()
    };
    let launch = || RunOutcome {
        launch_error: Some("could not run vibe: [Errno 2] No such file".into()),
        ..RunOutcome::default()
    };
    let fake = rig(vec![late()]);
    assert_eq!(
        install_row(&fake, ClientId::Vibe, false).detail,
        "timed out after 60s; the config may have changed"
    );
    let fake = rig(vec![out(0, ALREADY), late()]);
    assert_eq!(
        install_row(&fake, ClientId::Vibe, false).detail,
        "an entry already existed; removing it timed out, so it may or may not still be there"
    );
    let fake = rig(vec![out(0, ALREADY), out(0, REMOVED), late()]);
    assert!(
        install_row(&fake, ClientId::Vibe, false)
            .detail
            .ends_with("replacement timed out \u{2014} assume harflow_mcp is NOT registered with vibe until confirmed otherwise")
    );
    let fake = rig(vec![launch()]);
    let row = install_row(&fake, ClientId::Vibe, false);
    assert_eq!(
        (row.status, row.detail.as_str()),
        (Status::Failed, "add command failed (exit None)")
    );
    assert_eq!(
        row.diagnostics,
        ["could not run vibe: [Errno 2] No such file"]
    );
    let fake = rig(vec![out(0, ALREADY), launch()]);
    assert!(
        install_row(&fake, ClientId::Vibe, false)
            .detail
            .contains("could not be removed (exit None)")
    );
    let fake = with_config(rig(vec![late()]));
    let row = remove_row(&fake, ClientId::Vibe);
    assert_eq!(
        row.detail,
        "timed out after 60s; the entry may or may not still be there"
    );
    assert_eq!(row.diagnostics, [NOTE]);
}

#[test]
fn undecodable_output_fails_the_row_and_after_a_removal_carries_the_restore_line() {
    let bad = || RunOutcome {
        exit: Some(0),
        stdout: vec![0xff],
        ..RunOutcome::default()
    };
    let fake = rig(vec![bad()]);
    let row = install_row(&fake, ClientId::Vibe, false);
    assert_eq!(row.status, Status::Failed);
    assert!(
        row.detail
            .starts_with("'utf-8' codec can't decode byte 0xff")
    );
    assert!(row.diagnostics.is_empty());
    let fake = rig(vec![out(0, ALREADY), bad(), out(0, ADDED)]);
    let row = install_row(&fake, ClientId::Vibe, false);
    assert_eq!(
        row.diagnostics,
        [format!("if it is gone, restore it with: {ADD}")]
    );
    assert_eq!(fake.runs.borrow().len(), 2);
    let fake = rig(vec![out(0, ALREADY), out(0, REMOVED), bad()]);
    let row = install_row(&fake, ClientId::Vibe, false);
    assert_eq!(row.diagnostics, [format!("restore it with: {ADD}")]);
    let fake = with_config(rig(vec![bad()]));
    let row = remove_row(&fake, ClientId::Vibe);
    assert_eq!(row.status, Status::Failed);
    assert!(
        row.diagnostics.is_empty(),
        "Python's row has no backup note here"
    );
}
