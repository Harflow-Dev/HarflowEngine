use super::*;

#[test]
fn two_publications_against_one_revision_commit_only_once() {
    let w = world();
    let s = spawn_with_session(&w, A, 101, "session", None);
    let watch = w.watch();
    let results = std::thread::scope(|scope| {
        let first = scope.spawn(|| publish(&w, &s, SESSION, 1, 0));
        let second = scope.spawn(|| publish(&w, &s, OTHER, 1, 0));
        [first.join().unwrap(), second.join().unwrap()]
    });
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert!(
        results
            .iter()
            .any(|result| matches!(result, Err(Error::StaleOwnership | Error::Busy))),
        "{results:?}"
    );
    assert_eq!(w.watch(), watch + 1);
    assert!(matches!(
        unchanged(&w, || publish(&w, &s, OTHER, 1, 0)),
        Error::StaleOwnership
    ));
}

#[test]
fn publication_and_settlement_against_one_revision_commit_only_once_in_either_order() {
    for publish_first in [false, true] {
        let w = world();
        let s = spawn_with_session(&w, A, 102, "session", None);
        if publish_first {
            publish(&w, &s, SESSION, 1, 0).unwrap();
            let before = snapshot(&w);
            assert!(publish_with_session(&w, &s, "completed", 0, false, None).is_err());
            assert_eq!(snapshot(&w), before);
        } else {
            publish_with_session(&w, &s, "completed", 0, false, None).unwrap();
            assert!(matches!(
                unchanged(&w, || publish(&w, &s, SESSION, 1, 0)),
                Error::OwnershipConflict
            ));
        }
    }
}

#[test]
fn concurrent_publication_and_settlement_have_one_winner() {
    let w = world();
    let s = spawn_with_session(&w, A, 104, "session", None);
    let watch = w.watch();
    let (capture, settlement) = std::thread::scope(|scope| {
        let capture = scope.spawn(|| publish(&w, &s, SESSION, 1, 0));
        let settlement = scope.spawn(|| publish_with_session(&w, &s, "completed", 0, false, None));
        (capture.join().unwrap(), settlement.join().unwrap())
    });
    assert!(
        matches!(
            (&capture, &settlement),
            (Ok(_), Err(Error::StaleOwnership | Error::Busy))
                | (Err(Error::OwnershipConflict | Error::Busy), Ok(_))
        ),
        "{capture:?} {settlement:?}"
    );
    assert_eq!(w.watch(), watch + 1);
    let record = w
        .session()
        .snapshot(later(5), |snap| snap.record(&s.evidence.binding.task))
        .unwrap()
        .unwrap();
    if capture.is_ok() {
        assert_eq!(record.facts.status, "running");
        assert_eq!(record.facts.session_id.as_deref(), Some(SESSION));
    } else {
        assert_eq!(record.facts.status, "completed");
        assert_eq!(record.facts.session_id, None);
    }
}
