//! Production conversation rows stay separate from reserved fixture records.
use super::fixture::{
    Fixture, cancel_and_release_source, cancel_intent, claim_intent, deadline, evidence, id,
    receipt, release_source, restore_cancelled_source_for_test, seed, seed_with_payload,
    send_intent,
};
use crate::{Error, Limits, MAX_BINDING_BYTES};
use hf_application::conversation::{Command, ConversationStorePort};
use hf_domain::conversation::{Enrollment, Error as DomainError, MAX_FRAME, MessageState};
use rusqlite::{OptionalExtension, params};

fn production_row_counts(fixture: &Fixture) -> (i64, i64) {
    let raw = fixture.raw();
    let bindings = raw
        .query_row("SELECT count(*) FROM conversation_bindings", [], |row| {
            row.get(0)
        })
        .unwrap();
    let frames = raw
        .query_row("SELECT count(*) FROM conversation_ledgers", [], |row| {
            row.get(0)
        })
        .unwrap();
    (bindings, frames)
}

fn production_bytes(fixture: &Fixture, enrollment: &Enrollment) -> (Vec<u8>, Vec<u8>, i64) {
    let raw = fixture.raw();
    raw.query_row(
        "SELECT binding,source_revision FROM conversation_bindings WHERE conversation=?1",
        [enrollment.conversation.as_str()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .and_then(|(binding, revision)| {
        raw.query_row(
            "SELECT frame FROM conversation_ledgers WHERE conversation=?1",
            [enrollment.conversation.as_str()],
            |row| Ok((binding, row.get(0)?, revision)),
        )
    })
    .unwrap()
}

fn production_setup(fixture: &Fixture, queued: bool, boundary: bool) -> Enrollment {
    let store = fixture.store();
    let enrollment = seed(&store);
    let port = store.conversation_ledger();
    port.enroll(&enrollment, deadline()).unwrap();
    if queued {
        let ledger = port.observe(&enrollment.conversation, deadline()).unwrap();
        port.apply(
            &enrollment.conversation,
            Command::Send(send_intent(&ledger, 30, "m")),
            deadline(),
        )
        .unwrap();
    }
    if boundary {
        let ledger = port.observe(&enrollment.conversation, deadline()).unwrap();
        port.apply(
            &enrollment.conversation,
            Command::Boundary(evidence(&ledger, 12)),
            deadline(),
        )
        .unwrap();
    }
    enrollment
}

fn production_snapshot(fixture: &Fixture, enrollment: &Enrollment) -> (Vec<u8>, Vec<u8>, i64) {
    production_bytes(fixture, enrollment)
}

fn with_conversation(enrollment: &Enrollment, conversation: u32) -> Enrollment {
    let mut other = enrollment.clone();
    other.conversation = id(conversation);
    other
}

mod durability;

#[test]
fn production_adapter_uses_schema_rows_without_fixture_namespace_fallback() {
    let _guard = crate::tests::fixture_guard();
    let fixture = Fixture::new("production-empty");
    let store = fixture.store_with(Limits::default());
    let enrollment = seed(&store);
    let port = store.conversation_ledger();
    let enrolled = port.enroll(&enrollment, deadline()).unwrap();
    assert_eq!(
        enrolled,
        port.observe(&enrollment.conversation, deadline()).unwrap()
    );
    assert!(fixture.private_rows().is_empty());
    assert_eq!(production_row_counts(&fixture), (1, 1));

    let raw = fixture.raw();
    let binding_len: i64 = raw
        .query_row(
            "SELECT length(binding) FROM conversation_bindings WHERE conversation=?1",
            [enrollment.conversation.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    let frame_len: i64 = raw
        .query_row(
            "SELECT length(frame) FROM conversation_ledgers WHERE conversation=?1",
            [enrollment.conversation.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(binding_len > 0 && binding_len as usize <= MAX_BINDING_BYTES);
    assert!(frame_len > 0 && frame_len as usize <= MAX_FRAME);
}

#[test]
fn maximum_source_payload_round_trips_through_the_compact_production_binding() {
    let _guard = crate::tests::fixture_guard();
    let fixture = Fixture::new("maximum-binding");
    let store = fixture.store();
    let payload = vec![0xA5; MAX_BINDING_BYTES];
    let enrollment = seed_with_payload(&store, payload.clone());
    let port = store.conversation_ledger();

    let enrolled = port.enroll(&enrollment, deadline()).unwrap();
    assert_eq!(enrolled.enrollment.source.payload, payload);
    assert_eq!(
        port.observe(&enrollment.conversation, deadline()).unwrap(),
        enrolled
    );
    let binding_len: i64 = fixture
        .raw()
        .query_row(
            "SELECT length(binding) FROM conversation_bindings WHERE conversation=?1",
            [enrollment.conversation.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(binding_len > 0 && binding_len as usize <= MAX_BINDING_BYTES);
}

#[test]
fn production_admission_at_the_domain_outstanding_limit_recovers_after_cancel() {
    let _guard = crate::tests::fixture_guard();
    let fixture = Fixture::new("production-outstanding-limit");
    let store = fixture.store();
    let enrollment = seed(&store);
    let port = store.conversation_ledger();
    port.enroll(&enrollment, deadline()).unwrap();

    for n in 0..32 {
        let ledger = port.observe(&enrollment.conversation, deadline()).unwrap();
        port.apply(
            &enrollment.conversation,
            Command::Send(send_intent(&ledger, 30 + n, "m")),
            deadline(),
        )
        .unwrap();
    }
    let full = port.observe(&enrollment.conversation, deadline()).unwrap();
    assert_eq!(full.outstanding(), 32);
    let refused = port.apply(
        &enrollment.conversation,
        Command::Send(send_intent(&full, 90, "another")),
        deadline(),
    );
    assert!(
        matches!(refused, Err(Error::Conversation(DomainError::Capacity))),
        "{refused:?}"
    );

    let cancelled = port
        .apply(
            &enrollment.conversation,
            Command::Cancel(cancel_intent(&full, 91, 30)),
            deadline(),
        )
        .unwrap();
    assert_eq!(cancelled.ledger.outstanding(), 31);
    let admitted = port
        .apply(
            &enrollment.conversation,
            Command::Send(send_intent(&cancelled.ledger, 92, "after cancel")),
            deadline(),
        )
        .unwrap();
    assert_eq!(admitted.ledger.outstanding(), 32);
    assert_eq!(admitted.ledger.messages.len(), 33);
}

#[test]
fn either_missing_production_half_keeps_the_remaining_binding_reserved() {
    let _guard = crate::tests::fixture_guard();
    for table in ["conversation_bindings", "conversation_ledgers"] {
        let fixture = Fixture::new(table);
        let store = fixture.store();
        let enrollment = seed(&store);
        let port = store.conversation_ledger();
        port.enroll(&enrollment, deadline()).unwrap();
        let before = production_bytes(&fixture, &enrollment);
        {
            let raw = fixture.raw_write();
            let changed = raw
                .execute(
                    &format!("DELETE FROM {table} WHERE conversation=?1"),
                    [enrollment.conversation.as_str()],
                )
                .unwrap();
            assert_eq!(changed, 1, "{table}");
        }

        assert!(port.observe(&enrollment.conversation, deadline()).is_err());
        assert!(port.enroll(&enrollment, deadline()).is_err());
        for other in [
            with_conversation(&enrollment, 70),
            {
                let mut value = with_conversation(&enrollment, 71);
                value.context = id(72);
                value
            },
            {
                let mut value = with_conversation(&enrollment, 73);
                value.source.operation = id(74);
                value.fence.operation = id(74);
                value
            },
        ] {
            assert!(
                port.enroll(&other, deadline()).is_err(),
                "{table} loss released an existing source or context binding"
            );
        }
        let counts = production_row_counts(&fixture);
        assert_eq!(counts.0 + counts.1, 1, "{table}");
        let raw = fixture.raw();
        let remaining_binding: Option<Vec<u8>> = raw
            .query_row(
                "SELECT binding FROM conversation_bindings WHERE conversation=?1",
                [enrollment.conversation.as_str()],
                |row| row.get(0),
            )
            .optional()
            .unwrap();
        if table == "conversation_bindings" {
            assert!(remaining_binding.is_none());
        } else {
            assert_eq!(remaining_binding.as_deref(), Some(before.0.as_slice()));
        }
        assert!(fixture.private_rows().is_empty());
    }
}

#[test]
fn stored_lengths_are_checked_before_decoding_either_production_blob() {
    let _guard = crate::tests::fixture_guard();
    for (table, column, maximum) in [
        ("conversation_bindings", "binding", MAX_BINDING_BYTES),
        ("conversation_ledgers", "frame", MAX_FRAME),
    ] {
        let fixture = Fixture::new(table);
        let store = fixture.store();
        let enrollment = seed(&store);
        let port = store.conversation_ledger();
        port.enroll(&enrollment, deadline()).unwrap();
        let raw = fixture.raw_write();
        raw.execute(
            &format!("UPDATE {table} SET {column}=zeroblob(?2) WHERE conversation=?1"),
            params![
                enrollment.conversation.as_str(),
                i64::try_from(maximum + 1).unwrap()
            ],
        )
        .unwrap();
        let result = port.observe(&enrollment.conversation, deadline());
        assert!(
            matches!(result, Err(Error::LimitExceeded)),
            "{table}: {result:?}"
        );
    }
}

#[test]
fn released_source_advances_the_revision_high_water_and_refuses_rollback() {
    let _guard = crate::tests::fixture_guard();
    let fixture = Fixture::new("revision-high-water");
    let store = fixture.store();
    let enrollment = seed(&store);
    let port = store.conversation_ledger();
    port.enroll(&enrollment, deadline()).unwrap();

    let ledger = port.observe(&enrollment.conversation, deadline()).unwrap();
    let sent = port
        .apply(
            &enrollment.conversation,
            Command::Send(send_intent(&ledger, 30, "m")),
            deadline(),
        )
        .unwrap();
    let bounded = port
        .apply(
            &enrollment.conversation,
            Command::Boundary(evidence(&sent.ledger, 12)),
            deadline(),
        )
        .unwrap();
    let claimed = port
        .apply(
            &enrollment.conversation,
            Command::Claim(claim_intent(&bounded.ledger, 31, 80)),
            deadline(),
        )
        .unwrap();
    let claim = claimed.grant.expect("new claim grants once").into_claim();
    let cancelled = cancel_and_release_source(&store, &enrollment);

    let released_revision = store
        .ownership_observe(&enrollment.source.operation, deadline())
        .unwrap()
        .unwrap()
        .revision;
    let consumed = port
        .apply(
            &enrollment.conversation,
            receipt(claim.clone(), 40),
            deadline(),
        )
        .unwrap();
    assert!(consumed.grant.is_none());
    assert_eq!(consumed.ledger.messages[0].state, MessageState::Consumed);
    let replay = port
        .apply(&enrollment.conversation, receipt(claim, 40), deadline())
        .unwrap();
    assert!(replay.grant.is_none());
    assert_eq!(replay.ledger, consumed.ledger);

    let (binding, frame, high_water) = production_bytes(&fixture, &enrollment);
    assert_eq!(high_water as u64, released_revision);
    assert!(high_water as u64 > enrollment.fence.revision);
    let regressed = high_water - 1;
    assert!(regressed as u64 > enrollment.fence.revision);
    assert_eq!(regressed as u64, cancelled.revision);
    restore_cancelled_source_for_test(&fixture, &store, &cancelled);
    assert!(matches!(
        port.observe(&enrollment.conversation, deadline()),
        Err(Error::StaleOwnership)
    ));
    assert!(matches!(
        port.enroll(&enrollment, deadline()),
        Err(Error::StaleOwnership)
    ));
    assert_eq!(
        production_bytes(&fixture, &enrollment),
        (binding, frame, high_water),
        "a refused source regression must not rewrite the ledger or binding"
    );
    assert!(fixture.private_rows().is_empty());
}

#[test]
fn retained_replay_and_receipt_after_release_do_not_issue_a_second_grant() {
    let _guard = crate::tests::fixture_guard();
    let fixture = Fixture::new("release-replay");
    let store = fixture.store();
    let enrollment = seed(&store);
    let port = store.conversation_ledger();
    port.enroll(&enrollment, deadline()).unwrap();
    let ledger = port.observe(&enrollment.conversation, deadline()).unwrap();
    let sent = port
        .apply(
            &enrollment.conversation,
            Command::Send(send_intent(&ledger, 30, "m")),
            deadline(),
        )
        .unwrap();
    let bounded = port
        .apply(
            &enrollment.conversation,
            Command::Boundary(evidence(&sent.ledger, 12)),
            deadline(),
        )
        .unwrap();
    let intent = claim_intent(&bounded.ledger, 31, 80);
    let claimed = port
        .apply(
            &enrollment.conversation,
            Command::Claim(intent.clone()),
            deadline(),
        )
        .unwrap();
    let claim = claimed.grant.expect("new claim grants once").into_claim();
    release_source(&store, &enrollment);

    let replay = port
        .apply(&enrollment.conversation, Command::Claim(intent), deadline())
        .unwrap();
    assert!(replay.grant.is_none());
    let completed = port
        .apply(&enrollment.conversation, receipt(claim, 40), deadline())
        .unwrap();
    assert!(completed.grant.is_none());
    assert_eq!(completed.ledger.messages[0].state, MessageState::Consumed);
}
