use super::{A, FACTS_HEAD, done, failing, later, world};
use hf_domain::ctl::task_rows::BatchQuery;

#[test]
fn session_id_sql_and_typed_writer_enforce_their_bounds() {
    let w = world();
    for invalid in ["''".to_owned(), format!("'{}'", "x".repeat(1025))] {
        failing(
            &w,
            &format!(
                "{FACTS_HEAD}('invalid',1,'b','/r',{invalid},'running','t',1,0,NULL,NULL,NULL,NULL)"
            ),
        );
    }
    for alphabet in ["x", "é"] {
        let w = world();
        let mut task = done(A);
        for id in [String::new(), alphabet.repeat(257)] {
            task.facts.session_id = Some(id);
            assert!(matches!(
                w.store.add_task_fixture(&task, later(5)),
                Err(hf_storage::Error::LimitExceeded)
            ));
        }
        task.facts.session_id = Some(alphabet.repeat(256));
        w.add(&task);
    }
}

#[test]
fn sessionless_running_row_is_read_root_wide_and_excluded_by_sql_equality() {
    let w = world();
    let mut task = super::fixture_support::task(A, "running", None, false);
    task.facts.session_id = None;
    w.add(&task);
    let db = w.db();
    let stored: Option<String> = super::one(&db, "SELECT session FROM task_headers", []);
    assert_eq!(stored, None);
    w.session()
        .snapshot(later(5), |snapshot| {
            assert_eq!(
                snapshot.record(&task.facts.id)?.unwrap().facts.session_id,
                None
            );
            let query = BatchQuery {
                max_rows: 10,
                ..BatchQuery::default()
            };
            let rows = snapshot.batch(&query)?;
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].facts.session_id, None);
            let rows = snapshot.unobserved_rows(None, 10)?;
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].session, None);
            assert!(
                snapshot
                    .batch(&BatchQuery {
                        session: Some("s".into()),
                        ..query
                    })?
                    .is_empty()
            );
            Ok(())
        })
        .unwrap();
}
