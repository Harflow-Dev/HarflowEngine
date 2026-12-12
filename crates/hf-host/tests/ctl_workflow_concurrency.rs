#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Concurrent `harflow-ctl` processes mutating one catalog.
mod ctl_workflow_support;
use ctl_workflow_support::{
    Ran, Scratch, ctl, definition, finish, names, parent_definition, save, spawn, string_field,
    workflow_id,
};

const ROUNDS: usize = 6;

/// Starts both children first and releases their stdin together, so they run side by side.
fn side_by_side(scratch: &Scratch, first: &[&str], second: &[&str], input: [&str; 2]) -> [Ran; 2] {
    let children = [
        spawn(scratch, first, input[0].as_bytes(), &[]),
        spawn(scratch, second, input[1].as_bytes(), &[]),
    ];
    children.map(finish)
}

#[test]
fn two_saves_with_the_same_expected_revision_have_exactly_one_winner() {
    for round in 0..ROUNDS {
        let scratch = Scratch::new("race-save");
        assert_eq!(
            save(&scratch, "flow", &definition("flow", None), &[]).code,
            0
        );
        let (one, two) = (
            definition("flow", Some("first")),
            definition("flow", Some("second")),
        );
        let args = [
            "workflow-save",
            "flow",
            "--definition",
            "-",
            "--expected-revision",
            "1",
            "--json",
        ];
        let ran = side_by_side(&scratch, &args, &args, [&one, &two]);
        let winners: Vec<&Ran> = ran.iter().filter(|r| r.code == 0).collect();
        let losers: Vec<&Ran> = ran.iter().filter(|r| r.code != 0).collect();
        assert_eq!(
            (winners.len(), losers.len()),
            (1, 1),
            "round {round}: {ran:?}"
        );
        let loser = losers[0];
        assert_eq!(loser.code, 1, "{loser:?}");
        assert!(
            loser
                .stderr
                .contains("Stale workflow revision: expected 1, current 2"),
            "{loser:?}"
        );
        let got = ctl(&scratch, &["workflow-get", "flow", "--json"]);
        assert_eq!(
            got.stdout, winners[0].stdout,
            "the winner's document is the stored one"
        );
        assert!(got.stdout.contains("\"revision\": 2"), "{}", got.stdout);
        assert_eq!(names(&scratch), ["flow"]);
    }
}

#[test]
fn two_creating_saves_of_one_name_never_both_win() {
    for round in 0..ROUNDS {
        // No root exists: both race to create it, and then to create the definition. The
        // loser's text depends on where it lost (stale revision or busy state), so only the
        // outcome is judged: one winner, one refusal, one revision-1 document.
        let scratch = Scratch::new("race-create");
        let (one, two) = (
            definition("flow", Some("first")),
            definition("flow", Some("second")),
        );
        let args = ["workflow-save", "flow", "--definition", "-", "--json"];
        let ran = side_by_side(&scratch, &args, &args, [&one, &two]);
        let winners = ran.iter().filter(|r| r.code == 0).count();
        assert_eq!(winners, 1, "round {round}: {ran:?}");
        let loser = ran.iter().find(|r| r.code != 0).unwrap();
        assert_eq!(loser.code, 1, "{loser:?}");
        assert!(loser.stdout.contains("\"error\""), "{loser:?}");
        assert_eq!(names(&scratch), ["flow"]);
        let got = ctl(&scratch, &["workflow-get", "flow", "--json"]);
        assert!(got.stdout.contains("\"revision\": 1"), "{}", got.stdout);
    }
}

#[test]
fn saving_a_dependent_while_deleting_its_dependency_leaves_a_coherent_catalog() {
    let mut orders = [0usize; 2];
    for round in 0..ROUNDS {
        let scratch = Scratch::new("race-dependency");
        let child = workflow_id(&save(&scratch, "child", &definition("child", None), &[]));
        let parent = parent_definition("parent", &child);
        let [saved, deleted] = side_by_side(
            &scratch,
            &["workflow-save", "parent", "--definition", "-", "--json"],
            &["workflow-delete", "child", "--json"],
            [&parent, ""],
        );
        let listed = names(&scratch);
        if deleted.code == 0 && deleted.stdout.contains("\"referenced_by\": [\"parent\"]") {
            // The save committed first: the delete reports its referrer and is not refused.
            assert_eq!(saved.code, 0, "round {round}: {saved:?}");
            assert_eq!(listed, ["parent"]);
            orders[0] += 1;
        } else {
            // The delete committed first: the save sees the missing reference and refuses.
            assert_eq!(deleted.code, 0, "round {round}: {deleted:?}");
            assert_eq!(saved.code, 1, "round {round}: {saved:?}");
            assert!(
                saved.stdout.contains("\"code\": \"workflow_error\""),
                "{saved:?}"
            );
            assert!(listed.is_empty(), "{listed:?}");
            orders[1] += 1;
        }
        // Whichever ran first, every stored document still reads.
        let listed = ctl(&scratch, &["workflow-list", "--json"]);
        assert_eq!(listed.code, 0, "{listed:?}");
        if saved.code == 0 {
            let got = ctl(&scratch, &["workflow-get", "parent", "--json"]);
            assert_eq!(got.code, 0, "{got:?}");
            assert_eq!(string_field(&got.stdout, "workflow_id").len(), 32);
        }
    }
    assert_eq!(orders.iter().sum::<usize>(), ROUNDS);
}
