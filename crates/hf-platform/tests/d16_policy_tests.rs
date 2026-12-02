#[path = "d16_process/policy.rs"]
mod policy;

use policy::{Action, Observation, Policy, Role};

fn armed() -> Policy {
    let mut policy = Policy::new();
    assert_eq!(policy.seal(), Ok(()));
    policy.record(Role::Fake, Observation::Exited);
    policy.record(Role::Writer, Observation::Matching);
    policy.record(Role::Owner, Observation::Matching);
    policy
}

#[test]
fn only_registered_external_roles_receive_cleanup_grants() {
    let mut policy = armed();
    assert!(policy.authorize(Role::Fake, Action::Term, true).is_err());
    assert!(policy.authorize(Role::Writer, Action::Term, false).is_ok());
}

#[test]
fn unknown_or_mismatched_identities_refuse_signals() {
    for observation in [
        Observation::Unknown,
        Observation::Mismatch,
        Observation::Dead,
    ] {
        let mut policy = armed();
        policy.record(Role::Writer, observation);
        assert!(policy.authorize(Role::Writer, Action::Term, false).is_err());
    }
}

#[test]
fn writer_signal_requires_a_matching_original_owner_observation() {
    for observation in [
        Observation::Unknown,
        Observation::Dead,
        Observation::Mismatch,
        Observation::Exited,
    ] {
        let mut policy = armed();
        policy.record(Role::Owner, observation);
        assert!(policy.authorize(Role::Writer, Action::Term, false).is_err());
    }
    let mut policy = armed();
    assert_eq!(policy.authorize(Role::Writer, Action::Term, false), Ok(()));
}

#[test]
fn owner_waits_for_writer_and_discovered_helpers() {
    let mut policy = armed();
    assert!(policy.authorize(Role::Owner, Action::Term, true).is_err());
    policy.record(Role::Writer, Observation::Dead);
    assert!(policy.authorize(Role::Owner, Action::Term, false).is_err());
    assert!(policy.authorize(Role::Owner, Action::Term, true).is_ok());
}

#[test]
fn term_is_once_and_kill_requires_a_new_matching_observation() {
    let mut policy = armed();
    assert_eq!(policy.authorize(Role::Writer, Action::Term, false), Ok(()));
    assert!(policy.authorize(Role::Writer, Action::Term, false).is_err());
    assert!(policy.authorize(Role::Writer, Action::Kill, false).is_err());
    policy.record(Role::Writer, Observation::Unknown);
    assert!(policy.authorize(Role::Writer, Action::Kill, false).is_err());
    policy.record(Role::Writer, Observation::Matching);
    assert!(policy.authorize(Role::Writer, Action::Kill, false).is_err());
    policy.record(Role::Owner, Observation::Matching);
    assert_eq!(policy.authorize(Role::Writer, Action::Kill, false), Ok(()));
}

#[test]
fn signals_refuse_until_policy_is_sealed_and_fake_is_gone() {
    let mut policy = Policy::new();
    policy.record(Role::Writer, Observation::Matching);
    assert!(policy.authorize(Role::Writer, Action::Term, false).is_err());
    assert_eq!(policy.seal(), Ok(()));
    assert!(policy.authorize(Role::Writer, Action::Term, false).is_err());
    policy.record(Role::Fake, Observation::Exited);
    policy.record(Role::Owner, Observation::Matching);
    assert_eq!(policy.authorize(Role::Writer, Action::Term, false), Ok(()));
}
