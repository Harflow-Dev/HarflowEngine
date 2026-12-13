use super::{refusal, worker_marked};
use std::collections::HashMap;

fn env(pairs: &[(&str, &[u8])]) -> impl Fn(&str) -> Option<Vec<u8>> + use<> {
    let map: HashMap<String, Vec<u8>> = pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), value.to_vec()))
        .collect();
    move |key| map.get(key).cloned()
}

const STALE: &str =
    "unset stale HARFLOW_TASK_ID, PB_TASK_ID, HARFLOW_DEPTH and PB_DEPTH in a human shell";
const UNCONFIRMED: &str = "HARFLOW_TASK_ID/PB_TASK_ID parent is missing or unconfirmed; ";

fn foreign() -> String {
    format!("Foreign or conflicting HARFLOW_TASK_ID/PB_TASK_ID; {STALE}")
}

#[test]
fn unmarked_environment_passes() {
    let lookup = env(&[("HOME", b"/h")]);
    assert!(!worker_marked(&lookup));
    assert_eq!(refusal(&lookup), None);
}

#[test]
fn depth_must_be_nonempty_ascii_digits() {
    for bad in [&b""[..], b"x", b"1.0", b"-1", b" 1", b"\xff"] {
        for key in ["HARFLOW_DEPTH", "PB_DEPTH"] {
            let lookup = env(&[(key, bad)]);
            assert_eq!(
                refusal(&lookup),
                Some(format!("{key} is malformed; {STALE}"))
            );
        }
    }
    let lookup = env(&[("HARFLOW_DEPTH", b"2")]);
    assert_eq!(refusal(&lookup), Some(foreign()));
}

#[test]
fn empty_and_root_only_markers_are_foreign() {
    for pairs in [
        vec![("HARFLOW_TASK_ID", &b""[..])],
        vec![("HARFLOW_ROOT_TASK_ID", &b"0123"[..])],
        vec![("PB_ROOT_TASK_ID", &b""[..])],
        vec![("PB_TASK_ID", &b"0123"[..])],
    ] {
        let lookup = env(&pairs);
        assert!(worker_marked(&lookup));
        assert_eq!(refusal(&lookup), Some(foreign()));
    }
}

#[test]
fn conflicting_legacy_task_id_is_foreign() {
    let lookup = env(&[("HARFLOW_TASK_ID", b"0123"), ("PB_TASK_ID", b"0124")]);
    assert_eq!(refusal(&lookup), Some(foreign()));
}

#[test]
fn invalid_task_ids_are_named_by_repr() {
    let lookup = env(&[("HARFLOW_TASK_ID", b"bad id")]);
    assert_eq!(
        refusal(&lookup),
        Some("not a valid task id: 'bad id'".into())
    );
    let lookup = env(&[("HARFLOW_TASK_ID", b"ab\xff")]);
    let text = refusal(&lookup).unwrap();
    assert!(text.starts_with("not a valid task id: '"), "{text}");
}

#[test]
fn valid_task_id_is_unconfirmed() {
    let lookup = env(&[("HARFLOW_TASK_ID", b"0123"), ("PB_TASK_ID", b"0123")]);
    assert_eq!(refusal(&lookup), Some(format!("{UNCONFIRMED}{STALE}")));
}
