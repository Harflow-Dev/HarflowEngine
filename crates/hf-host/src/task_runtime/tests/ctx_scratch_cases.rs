//! Scratch directory allocation regression coverage.
use super::{ctx::Ctx, serial_case};

#[test]
fn long_fixture_labels_keep_distinct_short_gate_paths() {
    let _serial = serial_case();
    let label = "long-fixture-label-".repeat(6);
    let first = Ctx::new(&label);
    let second = Ctx::new(&label);
    let temp = std::fs::canonicalize(std::env::temp_dir()).unwrap();
    let first_desc = first.fake.gates.join("desc");
    let second_desc = second.fake.gates.join("desc");

    assert_ne!(first.dir, second.dir);
    assert_eq!(first.dir.parent(), Some(temp.as_path()));
    assert_eq!(second.dir.parent(), Some(temp.as_path()));
    assert!(first_desc.exists());
    assert!(second_desc.exists());

    drop(first);
    assert!(!first_desc.exists());
    assert!(second_desc.exists());
}
