use super::super::actor::{Actor, Spec, child_claim};
use super::super::fixture::{Fixture, deadline, id, release_source};
use super::{production_setup, production_snapshot};
use crate::tests::fixture_guard;
use hf_application::conversation::{Command, ConversationStorePort};
use hf_domain::conversation::MessageState;

#[test]
fn production_send_and_claim_cuts_preserve_binding_frame_and_high_water_atomically() {
    let _guard = fixture_guard();
    const BEFORE: &str = "conversation_before_commit";
    const AFTER: &str = "conversation_after_commit";
    for (op, hook) in [
        ("send", BEFORE),
        ("send", AFTER),
        ("claim", BEFORE),
        ("claim", AFTER),
        ("cancel", BEFORE),
        ("cancel", AFTER),
    ] {
        let fixture = Fixture::new(op);
        let enrollment = production_setup(&fixture, true, true);
        if op == "cancel" {
            release_source(&fixture.reopen(), &enrollment);
        }
        let baseline = production_snapshot(&fixture, &enrollment);
        let mut actor = Actor::spawn(&fixture, &Spec::new(op, 0).production().hook(hook));
        actor.ready();
        actor.go();
        actor.stage(hook);
        let staged = production_snapshot(&fixture, &enrollment);
        if hook == BEFORE {
            assert_eq!(staged, baseline, "{op} before commit exposed partial rows");
        } else {
            assert_ne!(staged.1, baseline.1, "{op} after commit missed frame");
            assert_eq!(staged.0, baseline.0, "{op} rewrote immutable binding");
            if op == "cancel" {
                assert!(
                    staged.2 > baseline.2,
                    "cancel did not persist observed source revision"
                );
            } else {
                assert_eq!(staged.2, baseline.2, "{op} changed the source high-water");
            }
        }
        actor.kill();
        let reopened_store = fixture.reopen();
        let reopened = reopened_store.conversation_ledger();
        let ledger = reopened
            .observe(&enrollment.conversation, deadline())
            .unwrap();
        assert_eq!(production_snapshot(&fixture, &enrollment), staged);
        if op == "claim" && hook == BEFORE {
            assert_eq!(ledger.messages[0].state, MessageState::Queued);
            assert_eq!(ledger.cumulative_issuances, 0);
        } else if op == "claim" {
            assert_eq!(ledger.messages[0].state, MessageState::Claimed);
            assert_eq!(ledger.cumulative_issuances, 1);
        } else if op == "cancel" && hook == BEFORE {
            assert_eq!(ledger.messages[0].state, MessageState::Queued);
        } else if op == "cancel" {
            assert_eq!(ledger.messages[0].state, MessageState::Cancelled);
        } else if hook == BEFORE {
            assert_eq!(ledger.messages.len(), 1);
        } else {
            assert_eq!(ledger.messages.len(), 2);
            assert_eq!(ledger.messages[1].intent.request, id(130));
        }
    }
}

#[test]
fn production_claim_lost_reply_replays_without_a_second_grant() {
    let _guard = fixture_guard();
    const AFTER: &str = "conversation_after_commit";
    let fixture = Fixture::new("production-lost-reply");
    let enrollment = production_setup(&fixture, true, true);
    let before_store = fixture.reopen();
    let before = before_store
        .conversation_ledger()
        .observe(&enrollment.conversation, deadline())
        .unwrap();
    let baseline = production_snapshot(&fixture, &enrollment);
    let mut actor = Actor::spawn(
        &fixture,
        &Spec::new("claim", 0)
            .production()
            .hook(AFTER)
            .deadline_ms(100),
    );
    actor.ready();
    actor.go();
    actor.stage(AFTER);
    actor.wait_past_own_deadline();
    actor.release();
    assert_eq!(actor.outcome(), "Err:CommitOutcomeUnknown");
    actor.exited();

    let reopened_store = fixture.reopen();
    let port = reopened_store.conversation_ledger();
    let committed = port.observe(&enrollment.conversation, deadline()).unwrap();
    assert_eq!(committed.messages[0].state, MessageState::Claimed);
    assert_eq!(committed.cumulative_issuances, 1);
    let after = production_snapshot(&fixture, &enrollment);
    assert_ne!(after.1, baseline.1);
    assert_eq!(after.0, baseline.0);
    let replay = port
        .apply(
            &enrollment.conversation,
            Command::Claim(child_claim(&before, 0)),
            deadline(),
        )
        .unwrap();
    assert!(replay.grant.is_none());
    assert_eq!(replay.ledger, committed);
    assert_eq!(production_snapshot(&fixture, &enrollment), after);
}

#[test]
fn concurrent_production_claims_issue_one_grant() {
    let _guard = fixture_guard();
    let fixture = Fixture::new("production-race");
    let enrollment = production_setup(&fixture, true, true);
    let mut actors: Vec<Actor> = Vec::new();
    for n in 0..4 {
        let actor = Actor::spawn(&fixture, &Spec::new("claim", n).production().retry_busy());
        actor.ready();
        actors.push(actor);
    }
    actors.iter_mut().for_each(Actor::go);
    let outcomes: Vec<String> = actors.iter().map(Actor::outcome).collect();
    actors.iter_mut().for_each(Actor::exited);
    let allowed = [
        "Ok:grant",
        "Ok:nogrant",
        "Err:Conversation(Blocked)",
        "Err:Conversation(Stale)",
    ];
    for outcome in &outcomes {
        assert!(allowed.contains(&outcome.as_str()), "outcome {outcome}");
    }
    assert_eq!(outcomes.iter().filter(|o| *o == "Ok:grant").count(), 1);
    let reopened_store = fixture.reopen();
    let ledger = reopened_store
        .conversation_ledger()
        .observe(&enrollment.conversation, deadline())
        .unwrap();
    assert_eq!(ledger.cumulative_issuances, 1);
    assert_eq!(ledger.messages[0].state, MessageState::Claimed);
}
