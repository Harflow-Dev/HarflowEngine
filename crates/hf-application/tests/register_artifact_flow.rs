#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! `register`: the generic marker gate, the note, the verified caller, the target and the
//! write, in the reference's order, with no effect before a refusal.
mod register_artifact_support;
use hf_application::ctl::artifact_register::{
    METHOD, PARENT_MISSING, RegisterFailure, RegisterRequest, STALE, TEXT_MAX, Target, isoformat,
    register,
};
use register_artifact_support::{
    NOTE_MESSAGE, OWN, Port, failure, observation, port, request, row, task,
};

const NO_CALLER: &str = "Artifact registration requires a verified task caller";
const MISMATCH: &str = "HARFLOW_TASK_ID/PB_TASK_ID does not match the confirmed live caller; unset stale worker variables in a human shell";

fn undecidable(message: &str) -> RegisterFailure {
    RegisterFailure::Undecidable(message.to_owned())
}

fn marked(value: &str) -> Port {
    port().env("HARFLOW_TASK_ID", value)
}

fn with_note(note: String) -> RegisterRequest {
    RegisterRequest { note, ..request() }
}

fn count(port: &Port, call: &str) -> usize {
    port.calls().iter().filter(|seen| *seen == call).count()
}

#[test]
fn a_verified_caller_registers_its_own_task_and_the_item_is_complete() {
    let port = port();
    let done = register(&port, &request()).unwrap();
    assert_eq!(done.task, task(1));
    let item = &done.item;
    assert_eq!(
        (
            item.artifact_id.as_str(),
            item.path.as_str(),
            item.kind.as_str(),
            item.note.as_str()
        ),
        ("art-1", "/repo/out.txt", "report", "n")
    );
    assert_eq!(
        (item.method.as_str(), item.registered, item.plan.clone()),
        ("verified_process_lineage", observation(), None)
    );
    assert_eq!(METHOD, "verified_process_lineage");
    // The target is judged against the task's repository and the requested spelling.
    assert_eq!(
        port.calls(),
        ["read", "target /repo out.txt", "mint", "append"]
    );
    let appended = port.appended.borrow();
    let (stored_task, _, admission) = &appended[0];
    assert_eq!(*stored_task, task(1));
    assert_eq!(admission.chain, register_artifact_support::chain());
    assert_eq!(admission.expected.repo_path, "/repo");
    assert_eq!(admission.expected.lineage, [(task(1), None)]);
}

#[test]
fn a_duplicate_returns_the_stored_item_not_the_new_one() {
    let mut stored = register(&port(), &request()).unwrap().item;
    stored.artifact_id = "earlier".into();
    let mut again = port();
    again.append_answer = Some(Ok(stored.clone()));
    assert_eq!(register(&again, &request()).unwrap().item, stored);
}

#[test]
fn the_marker_gate_comes_before_note_validation_and_uses_the_generic_messages() {
    let overlong = with_note("x".repeat(TEXT_MAX + 1));
    // A signal with no related task: the gate refuses before the note is looked at.
    let mut empty = marked(task(1).as_str());
    empty.snap().rows.clear();
    assert_eq!(
        register(&empty, &overlong),
        Err(undecidable(PARENT_MISSING))
    );
    assert_eq!(
        register(&marked(task(2).as_str()), &overlong),
        Err(undecidable(MISMATCH))
    );
    // Without a signal the note is judged next.
    assert_eq!(register(&port(), &overlong), Err(failure(NOTE_MESSAGE)));
}

#[test]
fn malformed_or_conflicting_markers_are_undecidable() {
    let conflict = format!("Foreign or conflicting HARFLOW_TASK_ID/PB_TASK_ID; {STALE}");
    let cases: [(&[(&str, &str)], String); 5] = [
        (
            &[("HARFLOW_DEPTH", "x")],
            format!("HARFLOW_DEPTH is malformed; {STALE}"),
        ),
        (
            &[("PB_DEPTH", "")],
            format!("PB_DEPTH is malformed; {STALE}"),
        ),
        (&[("HARFLOW_DEPTH", "1")], conflict.clone()),
        (&[("HARFLOW_TASK_ID", "a"), ("PB_TASK_ID", "b")], conflict),
        (
            &[("HARFLOW_TASK_ID", "-bad")],
            "not a valid task id: '-bad'".to_owned(),
        ),
    ];
    for (pairs, message) in cases {
        let mut port = port();
        for (key, value) in pairs {
            port = port.env(key, value);
        }
        assert_eq!(
            register(&port, &request()),
            Err(undecidable(&message)),
            "{pairs:?}"
        );
        assert_eq!(count(&port, "append"), 0, "no effect");
    }
}

#[test]
fn a_confirmed_marker_passes_and_a_root_only_marker_is_judged_by_the_caller_decision() {
    assert_eq!(
        register(&marked(task(1).as_str()), &request())
            .unwrap()
            .task,
        task(1)
    );
    let both = port()
        .env("PB_TASK_ID", task(1).as_str())
        .env("HARFLOW_TASK_ID", task(1).as_str());
    assert!(register(&both, &request()).is_ok());
    // HARFLOW_ROOT_TASK_ID is not a signal: it passes the gate.
    let root = port().env("HARFLOW_ROOT_TASK_ID", task(1).as_str());
    assert_eq!(register(&root, &request()).unwrap().task, task(1));
    let mut lone = port().env("HARFLOW_ROOT_TASK_ID", task(1).as_str());
    lone.snap().rows.clear();
    assert_eq!(
        register(&lone, &request()),
        Err(failure("Caller task identity is unverifiable"))
    );
}

#[test]
fn the_note_bound_is_in_utf8_bytes_and_refuses_nul() {
    assert!(register(&port(), &with_note("é".repeat(TEXT_MAX / 2))).is_ok());
    let over = with_note(format!("{}x", "é".repeat(TEXT_MAX / 2)));
    assert_eq!(register(&port(), &over), Err(failure(NOTE_MESSAGE)));
    assert!(register(&port(), &with_note("x".repeat(TEXT_MAX))).is_ok());
    let nul = port();
    assert_eq!(
        register(&nul, &with_note("a\0b".into())),
        Err(failure(NOTE_MESSAGE))
    );
    assert_eq!(count(&nul, "append"), 0);
}

#[test]
fn no_related_task_is_a_human_caller_and_nothing_is_written() {
    let mut none = port();
    none.snap().rows.clear();
    assert_eq!(register(&none, &request()), Err(failure(NO_CALLER)));
    assert_eq!(none.calls(), ["read"]);
    // A root with no store reads as no related task and runs nothing else.
    let mut missing = port();
    missing.store = None;
    assert_eq!(register(&missing, &request()), Err(failure(NO_CALLER)));
    assert_eq!(missing.calls(), ["read"]);
    let mut marked_missing = marked(task(1).as_str());
    marked_missing.store = None;
    assert_eq!(
        register(&marked_missing, &request()),
        Err(undecidable(PARENT_MISSING))
    );
}

#[test]
fn an_unavailable_chain_is_refused_after_the_note_and_nothing_is_written() {
    let mut port = port();
    port.chain = Err(failure("Caller ancestry is unavailable"));
    assert_eq!(
        register(&port, &request()),
        Err(failure("Caller ancestry is unavailable"))
    );
    assert_eq!(
        register(&port, &with_note("a\0".into())),
        Err(failure(NOTE_MESSAGE)),
        "the note is judged before the caller"
    );
    port.chain = Ok(vec![]);
    assert_eq!(
        register(&port, &request()),
        Err(failure("Caller ancestry is unavailable"))
    );
    assert_eq!(count(&port, "append"), 0);
}

#[test]
fn a_target_failure_is_returned_and_nothing_is_minted_or_written() {
    let mut port = port();
    port.target = Err(failure("Artifact must be an existing regular file"));
    assert_eq!(
        register(&port, &request()),
        Err(failure("Artifact must be an existing regular file"))
    );
    assert_eq!(port.calls(), ["read", "target /repo out.txt"]);
}

#[test]
fn a_task_recorded_against_the_registering_process_is_not_a_caller() {
    let mut own = port();
    own.snap().rows = vec![row(9, OWN)];
    assert_eq!(register(&own, &request()), Err(failure(NO_CALLER)));
}

#[test]
fn an_unknown_commit_outcome_is_returned_once_and_never_replayed() {
    let mut port = port();
    port.append_answer = Some(Err(RegisterFailure::Unknown("unknown".into())));
    assert_eq!(
        register(&port, &request()),
        Err(RegisterFailure::Unknown("unknown".into()))
    );
    assert_eq!((count(&port, "append"), count(&port, "mint")), (1, 1));
}

#[test]
fn the_canonical_path_and_a_negative_mtime_are_stored_as_the_target_gave_them() {
    let mut port = port();
    port.target = Ok(Target {
        path: "/canonical/real.txt".into(),
        observation: observation(),
    });
    let done = register(&port, &request()).unwrap();
    assert_eq!(done.item.path, "/canonical/real.txt");
    assert_eq!(done.item.registered.mtime_ns, -4);
}

#[test]
fn the_minted_id_and_time_are_stored_unchanged() {
    for stamp in [
        "2026-12-13T10:20:30+00:00",
        "2026-12-13T10:20:30.000000+00:00",
        "2026-12-13T10:20:30.123456+00:00",
    ] {
        let mut port = port();
        port.minted = Some(("minted-id".into(), stamp.into()));
        let done = register(&port, &request()).unwrap();
        assert_eq!(done.item.artifact_id, "minted-id");
        assert_eq!(done.item.registered_at, stamp, "register does not reformat");
        assert_eq!(port.appended.borrow()[0].1.registered_at, stamp);
    }
}

#[test]
fn isoformat_drops_only_a_zero_fraction() {
    let cases = [
        (
            "2026-12-13T10:20:30.000000+00:00",
            "2026-12-13T10:20:30+00:00",
        ),
        (
            "2026-12-13T10:20:30.000001+00:00",
            "2026-12-13T10:20:30.000001+00:00",
        ),
        (
            "2026-12-13T10:20:30.123456+00:00",
            "2026-12-13T10:20:30.123456+00:00",
        ),
        (
            "2026-12-13T10:20:30.100000+00:00",
            "2026-12-13T10:20:30.100000+00:00",
        ),
        ("2026-12-13T10:20:30+00:00", "2026-12-13T10:20:30+00:00"),
    ];
    for (input, expected) in cases {
        assert_eq!(isoformat(input), expected, "{input}");
        assert_eq!(isoformat(&isoformat(input)), expected, "idempotent");
    }
}

#[test]
fn without_a_marker_an_invalid_note_is_refused_before_the_store_is_read() {
    for note in ["x".repeat(TEXT_MAX + 1), "a\0b".to_owned()] {
        let port = port();
        assert_eq!(
            register(&port, &with_note(note)),
            Err(failure(NOTE_MESSAGE))
        );
        assert!(port.calls().is_empty(), "{:?}", port.calls());
    }
}

#[test]
fn with_a_marker_the_gate_decision_reads_the_store_before_the_note_is_judged() {
    let overlong = with_note("x".repeat(TEXT_MAX + 1));
    let confirmed = marked(task(1).as_str());
    assert_eq!(register(&confirmed, &overlong), Err(failure(NOTE_MESSAGE)));
    assert_eq!(confirmed.calls(), ["read"]);
    let mut refused = marked(task(1).as_str());
    refused.snap().rows.clear();
    assert_eq!(
        register(&refused, &overlong),
        Err(undecidable(PARENT_MISSING))
    );
    assert_eq!(refused.calls(), ["read"]);
}
