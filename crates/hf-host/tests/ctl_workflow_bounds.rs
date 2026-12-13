#![cfg(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! The stored-read bound of get and list, and (macOS arm64) the catalog bound through save and
//! delete. The read tests seed the catalog directly, so they run wherever the reads do.
mod ctl_workflow_support;
use ctl_workflow_support::{
    Scratch, catalog_with_flow, ctl, names, seed_id, serial, variant, with_rows,
};

const STORED_LIMIT: usize = 4 << 20;

#[test]
fn a_stored_document_of_exactly_four_mebibytes_reads_and_one_byte_more_is_refused() {
    let _serial = serial();
    let scratch = Scratch::new("stored-size");
    let (text, id) = catalog_with_flow(&scratch);
    let at = variant(&text, &id, "edge", &seed_id(1), Some(STORED_LIMIT));
    let over = variant(&text, &id, "over", &seed_id(2), Some(STORED_LIMIT + 1));
    with_rows(&scratch.root(), |rows| {
        let _ = rows.put("edge", &at)?;
        Ok(())
    });
    let got = ctl(&scratch, &["workflow-get", "edge", "--json"]);
    assert_eq!(got.code, 0, "{:.300}", got.stderr);
    assert_eq!(names(&scratch), ["edge", "flow"]);
    with_rows(&scratch.root(), |rows| {
        let _ = rows.put("over", &over)?;
        Ok(())
    });
    for args in [
        &["workflow-get", "over", "--json"][..],
        &["workflow-list", "--json"][..],
    ] {
        let ran = ctl(&scratch, args);
        assert_eq!(ran.code, 1, "{args:?}: {ran:?}");
        assert!(
            ran.stdout.contains("workflow_definition_incompatible"),
            "{:.300}",
            ran.stdout
        );
        assert!(
            ran.stderr.contains("larger than 4194304 bytes"),
            "{:.300}",
            ran.stderr
        );
    }
}

#[test]
fn a_stored_document_nested_past_the_envelope_level_is_refused() {
    let _serial = serial();
    let scratch = Scratch::new("stored-depth");
    let (text, id) = catalog_with_flow(&scratch);
    // 65 levels is the stored bound (the envelope's own level included): 66 is refused by
    // the reader, while 65 passes it (and is refused later, for its shape, not its depth).
    let nested = |levels: usize, name: &str, index: usize| {
        let inner = format!("{}0{}", "[".repeat(levels), "]".repeat(levels));
        let text = text.replacen(
            "\"description\": \"\"",
            &format!("\"description\": {inner}"),
            1,
        );
        variant(&text, &id, name, &seed_id(index), None)
    };
    let (deep, edge) = (nested(64, "deep", 3), nested(63, "edge", 4));
    with_rows(&scratch.root(), |rows| {
        let _ = rows.put("deep", &deep)?;
        let _ = rows.put("edge", &edge)?;
        Ok(())
    });
    let ran = ctl(&scratch, &["workflow-get", "edge", "--json"]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(!ran.stderr.contains("nests deeper"), "{:.300}", ran.stderr);
    let ran = ctl(&scratch, &["workflow-get", "deep", "--json"]);
    assert_eq!(ran.code, 1, "{:.300}", ran.stdout);
    assert!(
        ran.stdout.contains("workflow_definition_incompatible"),
        "{:.300}",
        ran.stdout
    );
    assert!(
        ran.stderr.contains("nests deeper than 64 levels"),
        "{:.300}",
        ran.stderr
    );
}

/// The write bounds need `workflow-save` and `workflow-delete`: macOS arm64 until slice L6.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod write_bounds {
    use super::{
        STORED_LIMIT,
        ctl_workflow_support::{
            Scratch, catalog_with_flow, ctl, definition, save, seed_id, serial, stored, tree_under,
            variant, with_rows,
        },
    };
    use hf_storage::{CatalogTotals, MAX_CATALOG_BYTES, MAX_CATALOG_DEFINITIONS};
    fn totals(scratch: &Scratch) -> CatalogTotals {
        with_rows(&scratch.root(), |rows| rows.totals())
    }

    fn limit_text() -> String {
        format!(
            "Workflow catalog exceeds {MAX_CATALOG_DEFINITIONS} definitions or {MAX_CATALOG_BYTES} bytes"
        )
    }

    fn assert_limit_refusal(ran: &super::ctl_workflow_support::Ran) {
        assert_eq!(ran.code, 1, "{:.300}", ran.stderr);
        assert!(ran.stderr.contains(&limit_text()), "{:.300}", ran.stderr);
        assert!(
            ran.stdout.contains("\"code\": \"workflow_error\""),
            "{:.300}",
            ran.stdout
        );
    }

    #[test]
    fn a_new_name_past_the_count_bound_is_refused_and_delete_still_works() {
        let _serial = serial();
        let scratch = Scratch::new("count-bound");
        let (text, id) = catalog_with_flow(&scratch);
        with_rows(&scratch.root(), |rows| {
            for index in 1..MAX_CATALOG_DEFINITIONS {
                let name = format!("s{index}");
                let bytes = variant(&text, &id, &name, &seed_id(index.try_into().unwrap()), None);
                assert!(matches!(
                    rows.put(&name, &bytes)?,
                    hf_storage::Put::Inserted
                ));
            }
            Ok(())
        });
        let at_bound = totals(&scratch);
        assert_eq!(at_bound.count, MAX_CATALOG_DEFINITIONS);
        let before = stored(&scratch.root(), "s1").unwrap();
        let ran = save(&scratch, "extra", &definition("extra", None), &[]);
        assert_limit_refusal(&ran);
        assert_eq!(totals(&scratch), at_bound, "state unchanged");
        assert_eq!(stored(&scratch.root(), "extra"), None);
        assert_eq!(stored(&scratch.root(), "s1").unwrap(), before);
        // Replacing an existing name at the bound is not growth, and delete frees a slot.
        let replaced = save(
            &scratch,
            "flow",
            &definition("flow", Some("again")),
            &["--expected-revision", "1"],
        );
        assert_eq!(replaced.code, 0, "{:.300}", replaced.stderr);
        let deleted = ctl(&scratch, &["workflow-delete", "s1", "--json"]);
        assert_eq!(deleted.code, 0, "{:.300}", deleted.stderr);
        assert_eq!(totals(&scratch).count, MAX_CATALOG_DEFINITIONS - 1);
        let extra = save(&scratch, "extra", &definition("extra", None), &[]);
        assert_eq!(extra.code, 0, "{:.300}", extra.stderr);
        assert_eq!(totals(&scratch).count, MAX_CATALOG_DEFINITIONS);
    }

    #[test]
    fn growth_past_the_byte_bound_is_refused_and_delete_still_works() {
        let _serial = serial();
        let scratch = Scratch::new("byte-bound");
        let (text, id) = catalog_with_flow(&scratch);
        let small = u64::try_from(text.len()).unwrap();
        // Valid documents of the largest stored size fill the catalog to exactly its bound.
        let full = usize::try_from((MAX_CATALOG_BYTES - small) / STORED_LIMIT as u64).unwrap();
        let rest = usize::try_from((MAX_CATALOG_BYTES - small) % STORED_LIMIT as u64).unwrap();
        assert!(rest > text.len(), "the last row must hold a whole document");
        with_rows(&scratch.root(), |rows| {
            for index in 1..=full {
                let name = format!("big{index}");
                let bytes = variant(&text, &id, &name, &seed_id(index), Some(STORED_LIMIT));
                assert!(matches!(
                    rows.put(&name, &bytes)?,
                    hf_storage::Put::Inserted
                ));
            }
            let name = "rest";
            let bytes = variant(&text, &id, name, &seed_id(full + 1), Some(rest));
            assert!(matches!(rows.put(name, &bytes)?, hf_storage::Put::Inserted));
            Ok(())
        });
        let at_bound = totals(&scratch);
        assert_eq!(at_bound.bytes, MAX_CATALOG_BYTES);
        let ran = save(&scratch, "extra", &definition("extra", None), &[]);
        assert_limit_refusal(&ran);
        assert_eq!(totals(&scratch), at_bound, "state unchanged");
        assert_eq!(stored(&scratch.root(), "extra"), None);
        let deleted = ctl(&scratch, &["workflow-delete", "big1", "--json"]);
        assert_eq!(deleted.code, 0, "{:.300}", deleted.stderr);
        let extra = save(&scratch, "extra", &definition("extra", None), &[]);
        assert_eq!(extra.code, 0, "{:.300}", extra.stderr);
    }

    #[test]
    fn a_save_fails_whole_when_another_stored_source_cannot_be_read() {
        let _serial = serial();
        let scratch = Scratch::new("stored-size-save");
        let (text, id) = catalog_with_flow(&scratch);
        let over = variant(&text, &id, "over", &seed_id(2), Some(STORED_LIMIT + 1));
        with_rows(&scratch.root(), |rows| {
            let _ = rows.put("over", &over)?;
            Ok(())
        });

        // A save fails whole when another stored source cannot be read.
        let before = tree_under(&scratch.root());
        let ran = save(&scratch, "extra", &definition("extra", None), &[]);
        assert_eq!(ran.code, 1, "{:.300}", ran.stderr);
        assert_eq!(stored(&scratch.root(), "extra"), None);
        assert_eq!(tree_under(&scratch.root()).len(), before.len());
    }
}
