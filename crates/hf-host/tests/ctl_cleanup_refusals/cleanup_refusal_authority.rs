use super::ctl_workflow_support::Scratch;
use super::support::*;

#[test]
fn direct_valid_and_malformed_targets_are_refused_without_lookup_or_store_changes() {
    let scratch = Scratch::new("cleanup-direct-refusal");
    initialized_store(&scratch);
    let before = store_snapshot(&scratch);
    let cases: &[(&[&str], &str)] = &[
        (
            &["worktree-remove", "--task-id", TASK_ID],
            "Worktree removal is unavailable.",
        ),
        (
            &["worktree-remove", "--task-id", "not-a-uuid"],
            "Worktree removal is unavailable.",
        ),
        (
            &["scratch", "clean", "--group", "missing-group"],
            "Scratch cleanup is unavailable.",
        ),
        (
            &["scratch", "clean", "--chain", "not-a-uuid"],
            "Scratch cleanup is unavailable.",
        ),
    ];
    for (args, message) in cases {
        let ran = run_json(&scratch, args);
        assert_refusal(&ran, "invalid_params", message);
        assert_store_read_only(&scratch, &before);
    }
}

#[test]
fn live_agent_and_undecidable_callers_are_classified_before_target_lookup() {
    for (identity, code, detail, label) in [
        (
            true,
            "agent_caller",
            "an agent caller was detected",
            "known",
        ),
        (
            false,
            "caller_undecidable",
            "it could not be established that no agent is running this",
            "unknown",
        ),
    ] {
        let scratch = Scratch::new(&format!("cleanup-caller-{label}"));
        add_related_caller(&scratch, identity);
        let before = store_snapshot(&scratch);
        for args in [
            &["worktree-remove", "--task-id", TASK_ID][..],
            &["scratch", "clean", "--group", "absent-group"][..],
        ] {
            let ran = run_json(&scratch, args);
            let verb = if args[0] == "worktree-remove" {
                "remove a task or workflow worktree"
            } else {
                "clean a shared scratch folder"
            };
            assert_refusal(
                &ran,
                code,
                &format!("Only a verified human may {verb}: {detail}"),
            );
            assert_store_read_only(&scratch, &before);
        }
    }
}

#[test]
fn missing_root_is_undecidable_and_remains_missing_for_each_cleanup_command() {
    let scratch = Scratch::new("cleanup-missing-root");
    for (args, verb) in [
        (
            &["worktree-remove", "--task-id", TASK_ID][..],
            "remove a task or workflow worktree",
        ),
        (
            &["scratch", "clean", "--group", "absent-group"][..],
            "clean a shared scratch folder",
        ),
    ] {
        let ran = run_json(&scratch, args);
        assert_refusal(
            &ran,
            "caller_undecidable",
            &format!(
                "Only a verified human may {verb}: it could not be established that no agent is running this"
            ),
        );
        assert!(!scratch.root().exists());
    }
}
