//! Mistral Vibe's replacement and removal rows over every way a command can end, and opencode's
//! manual-removal rows. Matchers and the first add are in `tests_vibe_rows`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use super::tests_vibe_rows::{ABSENT, ADDED, ALREADY, REMOVED, RESTORE, exit, shape, steps};
use hf_domain::setup::{
    cli_client::Observed,
    cli_result::opencode_removal,
    outcome::{ClientResult, Status},
    vibe_result::{Replacement, after_readd, after_remove, removal},
};

fn stopped(replacement: Replacement) -> ClientResult {
    match replacement {
        Replacement::Stop(row) => row,
        Replacement::Proceed { .. } => panic!("expected a stop"),
    }
}

#[test]
fn the_replacement_removal_decides_whether_to_add_again() {
    let go = |observed: &Observed| after_remove(steps(2), RESTORE, observed);
    assert!(matches!(
        go(&exit(0, REMOVED)),
        Replacement::Proceed { removed: true }
    ));
    assert!(matches!(
        go(&exit(0, ABSENT)),
        Replacement::Proceed { removed: false }
    ));
    let both = go(&exit(0, &format!("{ABSENT}\n{REMOVED}")));
    assert!(matches!(both, Replacement::Proceed { removed: true }));
    let if_gone = format!("if it is gone, restore it with: {RESTORE}");
    let timed = stopped(go(&Observed::TimedOut));
    assert_eq!(
        shape(&timed),
        (
            Status::Unknown,
            "an entry already existed; removing it timed out, so it may or may not still be there"
        )
    );
    assert_eq!(timed.diagnostics, std::slice::from_ref(&if_gone));
    let failed = stopped(go(&exit(2, "locked\n")));
    assert_eq!(failed.status, Status::Failed);
    assert_eq!(
        failed.detail,
        "an entry already existed and could not be removed (exit 2); no replacement was attempted, so assume harflow_mcp may no longer be registered with vibe"
    );
    assert_eq!(failed.diagnostics, ["locked".to_owned(), if_gone.clone()]);
    let none = stopped(go(&Observed::Exit {
        code: None,
        output: "could not run vibe: x".into(),
    }));
    assert!(none.detail.contains("(exit None)"));
    let odd = stopped(go(&exit(0, "hello\n")));
    assert_eq!(odd.status, Status::Unknown);
    assert!(
        odd.detail
            .starts_with("clearing the existing entry exited 0 but did not report")
    );
    assert_eq!(odd.diagnostics, ["hello".to_owned(), if_gone]);
    for text in [REMOVED, ABSENT] {
        let row = stopped(go(&exit(1, text)));
        assert_eq!(row.status, Status::Failed, "{text} at exit 1");
    }
}

#[test]
fn an_untrusted_replacement_removal_stops_even_when_it_says_removed_or_absent() {
    for text in [REMOVED, ABSENT] {
        let observed = Observed::Untrusted(format!("could not be read: {text}"));
        let row = stopped(after_remove(steps(2), RESTORE, &observed));
        assert_eq!(
            shape(&row),
            (
                Status::Unknown,
                "an entry already existed; removing it could not be confirmed, so it may or may not still be there"
            )
        );
        assert_eq!(row.diagnostics.len(), 2);
        assert!(row.diagnostics[0].starts_with("if it is gone, restore it with: "));
    }
}

#[test]
fn the_second_add_rows_name_what_became_of_the_old_entry() {
    let go = |removed: bool, observed: &Observed| after_readd(steps(3), RESTORE, removed, observed);
    let nothing = format!("if nothing is registered, run: {RESTORE}");
    let applied = go(true, &exit(0, ADDED));
    assert_eq!(
        shape(&applied),
        (
            Status::Applied,
            "the previous entry was removed; add command succeeded (~/.vibe/config.toml)"
        )
    );
    assert_eq!(
        go(false, &exit(0, ADDED)).detail,
        "no entry was found to remove; add command succeeded (~/.vibe/config.toml)"
    );
    let timed = go(true, &Observed::TimedOut);
    assert_eq!(
        shape(&timed),
        (
            Status::Unknown,
            "the previous entry was removed and the replacement timed out \u{2014} assume harflow_mcp is NOT registered with vibe until confirmed otherwise"
        )
    );
    assert_eq!(timed.diagnostics, std::slice::from_ref(&nothing));
    let failed = go(false, &exit(3, "no\n"));
    assert_eq!(
        shape(&failed),
        (
            Status::Failed,
            "no entry was found to remove and the replacement failed (exit 3) \u{2014} assume harflow_mcp is NOT registered with vibe"
        )
    );
    assert_eq!(
        failed.diagnostics,
        [format!("restore it with: {RESTORE}"), "no".to_owned()]
    );
    for text in ["", ALREADY, "hello\n"] {
        let row = go(true, &exit(0, text));
        assert_eq!(row.status, Status::Unknown, "{text}");
        assert!(
            row.detail
                .contains("exited 0 but did not report a recognised confirmation")
        );
        assert_eq!(row.diagnostics[0], nothing);
        assert_eq!(
            row.diagnostics.len(),
            1 + usize::from(!text.trim().is_empty())
        );
    }
    let untrusted = go(true, &Observed::Untrusted("why".into()));
    assert_eq!(untrusted.status, Status::Unknown);
    assert!(untrusted.detail.contains("could not be confirmed"));
    assert_eq!(untrusted.diagnostics, [nothing, "why".to_owned()]);
    assert_eq!(untrusted.steps.len(), 3);
}

#[test]
fn removal_rows_follow_the_exit_and_the_sentence_and_keep_the_backup_note() {
    let kept = || vec!["backed up b".to_owned()];
    let row = |observed: &Observed| removal(steps(1), observed, kept());
    let removed = row(&exit(0, &format!("{REMOVED}\n")));
    assert_eq!(
        shape(&removed),
        (
            Status::Removed,
            "remove command succeeded (~/.vibe/config.toml)"
        )
    );
    assert_eq!(removed.diagnostics, ["backed up b"]);
    let absent = row(&exit(0, ABSENT));
    assert_eq!(shape(&absent), (Status::NotInstalled, "nothing registered"));
    assert_eq!(absent.diagnostics, ["backed up b"]);
    let both = row(&exit(0, &format!("{ABSENT}\n{REMOVED}")));
    assert_eq!(both.status, Status::Removed, "removed is checked first");
    let failed = row(&exit(1, &format!("{REMOVED}\n")));
    assert_eq!(
        shape(&failed),
        (Status::Failed, "remove command failed (exit 1)")
    );
    assert_eq!(failed.diagnostics, [REMOVED, "backed up b"]);
    let odd = row(&exit(0, "hello\n"));
    assert_eq!(
        shape(&odd),
        (
            Status::Unknown,
            "remove exited 0 but did not report a recognised outcome; the entry may or may not still be there"
        )
    );
    assert_eq!(odd.diagnostics, ["hello", "backed up b"]);
    let timed = row(&Observed::TimedOut);
    assert_eq!(
        shape(&timed),
        (
            Status::Unknown,
            "timed out after 60s; the entry may or may not still be there"
        )
    );
    assert_eq!(timed.diagnostics, ["backed up b"]);
    let silent = removal(steps(1), &exit(2, ""), Vec::new());
    assert!(silent.diagnostics.is_empty());
    let mixed = row(&Observed::Untrusted(format!("lost: {REMOVED}")));
    assert_eq!(mixed.status, Status::Unknown);
    assert!(mixed.detail.contains("could not be confirmed"));
    assert_eq!(mixed.diagnostics.len(), 2);
}

#[test]
fn opencode_names_the_files_to_edit_and_never_removes() {
    let none = opencode_removal(&[]);
    assert_eq!(shape(&none), (Status::NotInstalled, "nothing registered"));
    assert!(none.steps.is_empty() && none.diagnostics.is_empty());
    let files = ["/c/config.json".to_owned(), "/c/opencode.jsonc".to_owned()];
    let one = opencode_removal(&files[..1]);
    assert_eq!(
        shape(&one),
        (
            Status::Skipped,
            "opencode has no `mcp remove`; remove `mcp.harflow` manually from /c/config.json"
        )
    );
    assert_eq!(
        opencode_removal(&files).detail,
        "opencode has no `mcp remove`; remove `mcp.harflow` manually from /c/config.json, /c/opencode.jsonc"
    );
}
