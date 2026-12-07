use crate::Error;
use hf_domain::{
    ownership::{Digest, Id},
    process::ProcessExit,
    task_lifecycle::{
        Completeness, ExecutionObservation, LifecycleBinding, ObligationItem, ObligationWitness,
        Requirement, ResultWitness,
    },
    task_read::TaskId,
};

fn binding() -> LifecycleBinding {
    LifecycleBinding {
        task: TaskId::new("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".into()).unwrap(),
        operation: Id::new("00000000000000000000000000000001".into()).unwrap(),
        attempt: Id::new("00000000000000000000000000000002".into()).unwrap(),
        generation: Id::new("00000000000000000000000000000003".into()).unwrap(),
    }
}

fn natural(binding: &LifecycleBinding) -> ExecutionObservation {
    ExecutionObservation {
        result: Some(ResultWitness {
            turn: binding.attempt.clone(),
            digest: Digest::new("a".repeat(64)).unwrap(),
            source_end: 2,
            success: true,
        }),
        exit: ProcessExit::Code(0),
        drained: true,
        input_closed: true,
        stdout_end: 2,
        obligations: Completeness::Complete,
        obligation_witness: Some(ObligationWitness {
            turn: binding.attempt.clone(),
            record_digest: Digest::new("b".repeat(64)).unwrap(),
            source_start: 0,
            source_end: 2,
            observed_items: vec![ObligationItem {
                id: Id::new("00000000000000000000000000000004".into()).unwrap(),
                failed: false,
            }],
        }),
        requirement: Requirement::Incidental,
        ..ExecutionObservation::default()
    }
}

#[test]
fn natural_terminal_shape_requires_a_bound_complete_all_success_inventory() {
    let binding = binding();
    let valid = natural(&binding);
    super::super::lifecycle_invariants::validate_natural(&binding, &valid).unwrap();

    let mut failed_item = valid.clone();
    failed_item
        .obligation_witness
        .as_mut()
        .unwrap()
        .observed_items[0]
        .failed = true;
    assert!(matches!(
        super::super::lifecycle_invariants::validate_natural(&binding, &failed_item),
        Err(Error::InvalidOwnership)
    ));

    let mut duplicate = valid.clone();
    let repeated = duplicate
        .obligation_witness
        .as_ref()
        .unwrap()
        .observed_items[0]
        .clone();
    duplicate
        .obligation_witness
        .as_mut()
        .unwrap()
        .observed_items
        .push(repeated);
    assert!(matches!(
        super::super::lifecycle_invariants::validate_natural(&binding, &duplicate),
        Err(Error::InvalidOwnership)
    ));

    let mut wrong_attempt = valid.clone();
    wrong_attempt.result.as_mut().unwrap().turn =
        Id::new("00000000000000000000000000000009".into()).unwrap();
    assert!(matches!(
        super::super::lifecycle_invariants::validate_natural(&binding, &wrong_attempt),
        Err(Error::InvalidOwnership)
    ));

    let mut unbound = valid.clone();
    unbound.obligation_witness.as_mut().unwrap().turn =
        Id::new("00000000000000000000000000000009".into()).unwrap();
    assert!(matches!(
        super::super::lifecycle_invariants::validate_natural(&binding, &unbound),
        Err(Error::InvalidOwnership)
    ));

    let mut required = valid;
    required.requirement = Requirement::Required;
    assert!(matches!(
        super::super::lifecycle_invariants::validate_natural(&binding, &required),
        Err(Error::InvalidOwnership)
    ));
}
