use super::{A, fixture_support, token_of, world};

#[test]
fn history_token_binds_the_optional_session_id() {
    let w = world();
    let mut running = fixture_support::task(A, "running", None, false);
    running.facts.session_id = None;
    w.add(&running);
    let before = token_of(&w);
    w.raw()
        .execute("UPDATE task_facts SET session_id='s' WHERE id=?1", [A])
        .unwrap();
    assert_ne!(token_of(&w), before);
}
