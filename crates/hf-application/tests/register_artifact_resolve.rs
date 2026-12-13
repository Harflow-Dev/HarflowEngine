#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! The verified caller resolver: every related candidate counts, the nearest ancestor wins,
//! hints and the bounds refuse, and the selected record is requalified.
mod register_artifact_support;
use hf_application::ctl::artifact_register::{
    ANCESTORS_MAX, Hints, Judged, Judgement, RELATED_MAX, judge, select,
};
use hf_domain::{
    ctl::{
        caller::IdentityVerdict::{Dead, Undecidable},
        task_rows::{CallerRow, ProcessRecord},
    },
    process::ProcessIdentity,
};
use register_artifact_support::{Live, OUTER, OWN, Snap, WRAPPER, chain, failure, id, row, task};

const UNAVAILABLE: &str = "Caller identity is unavailable";
const AMBIGUOUS: &str = "Caller task identity is ambiguous or unverifiable";

fn judged(rows: Vec<CallerRow>, live: &Live) -> Judgement {
    judge(
        &Snap {
            rows,
            ..Snap::default()
        },
        &chain(),
        live,
    )
    .unwrap()
}

fn hints(task: Option<&str>, root: bool) -> Hints {
    Hints {
        task: task.map(str::to_owned),
        root,
    }
}

fn winner(judgement: &Judgement) -> u32 {
    select(judgement, &Hints::default())
        .unwrap()
        .unwrap()
        .process
        .pid()
}

#[test]
fn a_live_ancestral_task_is_judged_with_its_rank() {
    let found = judged(vec![row(1, WRAPPER), row(2, OUTER)], &Live::alive());
    assert!(!found.unknown);
    let ranks: Vec<_> = found
        .alive
        .iter()
        .map(|j| (j.task.clone(), j.rank))
        .collect();
    assert_eq!(ranks, [(task(1), Some(0)), (task(2), Some(1))]);
}

#[test]
fn the_nearest_ancestor_wins_over_a_farther_live_task() {
    let found = judged(vec![row(2, OUTER), row(1, WRAPPER)], &Live::alive());
    assert_eq!(found.nearest().unwrap().task, task(1));
    assert_eq!(winner(&found), WRAPPER);
}

#[test]
fn dead_rows_are_ignored_and_a_task_beyond_a_dead_one_is_the_winner() {
    let live = Live::alive().with(WRAPPER, Dead);
    let found = judged(vec![row(1, WRAPPER), row(2, OUTER)], &live);
    assert_eq!(winner(&found), OUTER);
    let nobody = judged(vec![row(1, WRAPPER)], &live);
    assert_eq!(select(&nobody, &Hints::default()).unwrap(), None);
}

#[test]
fn an_undecidable_row_refuses_even_next_to_a_valid_match() {
    let live = Live::alive().with(OUTER, Undecidable);
    let found = judged(vec![row(1, WRAPPER), row(2, OUTER)], &live);
    assert!(found.unknown);
    assert_eq!(select(&found, &Hints::default()), Err(failure(UNAVAILABLE)));
    // The refusal does not depend on a hint that names the valid match.
    let named = hints(Some(task(1).as_str()), false);
    assert_eq!(select(&found, &named), Err(failure(UNAVAILABLE)));
}

#[test]
fn a_row_without_a_recorded_start_is_unknown() {
    let mut open = row(1, WRAPPER);
    open.process.start = None;
    let live = Live {
        fallback: Undecidable,
        ..Live::alive()
    };
    assert!(judged(vec![open], &live).unknown);
}

#[test]
fn the_same_pid_with_another_start_or_boot_is_not_a_match() {
    let other_start =
        ProcessIdentity::new(WRAPPER, 9_999, 5, register_artifact_support::BOOT.into()).unwrap();
    let other_boot = ProcessIdentity::new(
        WRAPPER,
        1_000 + u64::from(WRAPPER),
        5,
        "00000000-2345-6789-abcd-ef0123456789".into(),
    )
    .unwrap();
    for stored in [other_start, other_boot] {
        let mut moved = row(1, WRAPPER);
        moved.process = ProcessRecord {
            pid: WRAPPER,
            start: Some(stored),
        };
        // Observed dead: the recorded identity is not the running one.
        let dead = judged(vec![moved.clone()], &Live::alive().with(WRAPPER, Dead));
        assert_eq!(select(&dead, &Hints::default()).unwrap(), None);
        // Observed alive but not the chain's identity: never a match, and it refuses.
        let alive = judged(vec![moved], &Live::alive());
        assert!(alive.alive.is_empty() && alive.unknown);
        assert_eq!(select(&alive, &Hints::default()), Err(failure(UNAVAILABLE)));
    }
}

#[test]
fn the_registering_process_is_excluded_everywhere() {
    let snap = Snap {
        rows: vec![row(9, OWN), row(1, WRAPPER)],
        ..Snap::default()
    };
    let live = Live::alive().with(OWN, Undecidable);
    let found = judge(&snap, &chain(), &live).unwrap();
    assert!(
        !found.unknown,
        "a task recorded against the registrar never counts"
    );
    assert_eq!(winner(&found), WRAPPER);
    assert_eq!(
        *snap.asked.borrow(),
        [vec![WRAPPER, OUTER]],
        "not asked for"
    );
    // A task recorded only against the registering process is never a match.
    let own_only = Snap {
        rows: vec![row(9, OWN)],
        ..Snap::default()
    };
    let none = judge(&own_only, &chain(), &Live::alive()).unwrap();
    assert_eq!(select(&none, &Hints::default()).unwrap(), None);
}

#[test]
fn the_ancestry_bound_counts_ancestors_and_not_the_registrar() {
    let build = |ancestors: u32| {
        let mut links = vec![id(OWN)];
        links.extend((0..ancestors).map(|n| id(100 + n)));
        links
    };
    let snap = Snap::default();
    assert!(judge(&snap, &build(ANCESTORS_MAX as u32), &Live::alive()).is_ok());
    let over = judge(&snap, &build(ANCESTORS_MAX as u32 + 1), &Live::alive());
    assert_eq!(
        over,
        Err(failure("Caller ancestry exceeds authority bounds"))
    );
}

#[test]
fn a_missing_chain_is_unavailable() {
    let none = judge(&Snap::default(), &[], &Live::alive());
    assert_eq!(none, Err(failure("Caller ancestry is unavailable")));
}

#[test]
fn a_hundred_related_identities_are_judged_and_a_hundred_and_first_refuses() {
    let rows = |count: u32| -> Vec<CallerRow> { (0..count).map(|n| row(n + 1, WRAPPER)).collect() };
    assert!(
        judge(
            &Snap {
                rows: rows(RELATED_MAX as u32),
                ..Snap::default()
            },
            &chain(),
            &Live::alive()
        )
        .is_ok()
    );
    let over = judge(
        &Snap {
            rows: rows(RELATED_MAX as u32 + 1),
            ..Snap::default()
        },
        &chain(),
        &Live::alive(),
    );
    assert_eq!(
        over,
        Err(failure(
            "More than 100 related caller identities require reconciliation"
        ))
    );
}

#[test]
fn two_tasks_on_the_nearest_process_are_ambiguous() {
    let found = judged(vec![row(1, WRAPPER), row(2, WRAPPER)], &Live::alive());
    assert_eq!(select(&found, &Hints::default()), Err(failure(AMBIGUOUS)));
}

#[test]
fn a_hint_must_name_the_single_winner() {
    let found = judged(vec![row(1, WRAPPER)], &Live::alive());
    let named = |text: &str| select(&found, &hints(Some(text), false));
    assert_eq!(named(task(1).as_str()).unwrap().unwrap().task, task(1));
    assert_eq!(named(task(2).as_str()), Err(failure(AMBIGUOUS)));
    // A hint with no match at all is also unverifiable.
    let nobody = judged(vec![], &Live::alive());
    assert_eq!(
        select(&nobody, &hints(Some(task(1).as_str()), false)),
        Err(failure(AMBIGUOUS))
    );
}

#[test]
fn a_root_marker_alone_is_unverifiable_and_beside_a_match_it_is_harmless() {
    let nobody = judged(vec![], &Live::alive());
    assert_eq!(
        select(&nobody, &hints(None, true)),
        Err(failure("Caller task identity is unverifiable"))
    );
    let found = judged(vec![row(1, WRAPPER)], &Live::alive());
    assert_eq!(
        select(&found, &hints(None, true)).unwrap().unwrap().task,
        task(1)
    );
    assert_eq!(select(&nobody, &Hints::default()).unwrap(), None);
}

#[test]
fn hints_read_only_non_empty_values() {
    let env = |pairs: &'static [(&'static str, &'static str)]| {
        Hints::from_env(&move |key| {
            pairs
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, v)| (*v).to_owned())
        })
    };
    assert_eq!(env(&[]), Hints::default());
    assert_eq!(
        env(&[("HARFLOW_TASK_ID", ""), ("HARFLOW_ROOT_TASK_ID", "")]),
        Hints::default()
    );
    assert_eq!(
        env(&[("HARFLOW_TASK_ID", "t"), ("HARFLOW_ROOT_TASK_ID", "r")]),
        hints(Some("t"), true)
    );
}

/// Synthetic input: no Rust record is related by session only, so the ported reference
/// case (a session-only rival next to an ancestral match) builds the judgement by hand.
#[test]
fn a_session_only_rival_beside_an_ancestral_match_is_ambiguous_synthetic() {
    let ancestral = Judged {
        task: task(1),
        process: id(WRAPPER),
        rank: Some(0),
    };
    let rival = Judged {
        task: task(2),
        process: id(77),
        rank: None,
    };
    let both = Judgement {
        alive: vec![ancestral.clone(), rival.clone()],
        unknown: false,
    };
    assert_eq!(
        select(&both, &Hints::default()),
        Err(failure("Caller task identity is ambiguous"))
    );
    assert_eq!(
        both.nearest().unwrap().task,
        task(1),
        "the rival has no rank"
    );
    let alone = Judgement {
        alive: vec![rival],
        unknown: false,
    };
    assert!(alone.nearest().is_none());
}
