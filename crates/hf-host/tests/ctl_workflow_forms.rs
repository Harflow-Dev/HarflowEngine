#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Input bounds, name conflicts, workflow ids and the byte forms of the workflow paths.
mod ctl_workflow_support;
use ctl_workflow_support::{
    Scratch, ctl, ctl_env, definition, names, parent_definition, save, stored, workflow_id,
};
use hf_domain::ctl::identity::PRODUCT_VERSION;

const LIMIT: usize = 1 << 20;

fn tail() -> String {
    format!(
        ", \"product\": \"harflow\", \"format\": \"harflow.ctl\", \"product_version\": \"{PRODUCT_VERSION}\"}}\n"
    )
}

/// A definition of exactly `size` bytes, padded through its description.
fn padded(name: &str, size: usize) -> String {
    let empty = definition(name, Some("")).len();
    definition(name, Some(&"a".repeat(size - empty)))
}

#[test]
fn input_over_one_mebibyte_is_refused_from_a_file_and_from_stdin() {
    let scratch = Scratch::new("big-input");
    let text = padded("flow", LIMIT + 1);
    assert_eq!(text.len(), LIMIT + 1);
    let path = scratch.write("big.json", &text);
    let message = "Workflow definition is larger than 1048576 bytes";
    for args in [
        vec![
            "workflow-save",
            "flow",
            "--definition",
            path.as_str(),
            "--json",
        ],
        vec!["workflow-validate", "--definition", path.as_str(), "--json"],
        vec!["workflow-save", "flow", "--definition", "-", "--json"],
        vec!["workflow-validate", "--definition", "-", "--json"],
    ] {
        let ran = ctl_env(&scratch, &args, text.as_bytes(), &[]);
        assert_eq!(ran.code, 1, "{args:?}: {:.300}", ran.stderr);
        assert!(
            ran.stderr.contains(message),
            "{args:?}: {:.300}",
            ran.stderr
        );
        assert!(
            ran.stdout.contains("\"code\": \"workflow_error\""),
            "{ran:?}"
        );
    }
    assert!(!scratch.root().exists(), "a refused input created the root");
}

#[test]
fn input_of_exactly_one_mebibyte_is_accepted_from_a_file_and_from_stdin() {
    let scratch = Scratch::new("edge-input");
    let text = padded("flow", LIMIT);
    assert_eq!(text.len(), LIMIT);
    let path = scratch.write("edge.json", &text);
    let validated = ctl(
        &scratch,
        &["workflow-validate", "--definition", &path, "--json"],
    );
    assert_eq!(validated.code, 0, "{:.300}", validated.stderr);
    assert!(validated.stdout.contains("\"valid\": true"));
    let saved = ctl_env(
        &scratch,
        &["workflow-save", "flow", "--definition", "-", "--json"],
        text.as_bytes(),
        &[],
    );
    assert_eq!(saved.code, 0, "{:.300}", saved.stderr);
    // The near-limit document reads back whole.
    let got = ctl(&scratch, &["workflow-get", "flow", "--json"]);
    assert_eq!(got.code, 0, "{:.300}", got.stderr);
    assert!(got.stdout.contains(&"a".repeat(LIMIT / 2)));
}

#[test]
fn a_missing_input_file_and_empty_stdin_are_refusals() {
    let scratch = Scratch::new("bad-input");
    let missing = scratch.base.join("work/none.json");
    let missing = missing.to_str().unwrap();
    let ran = ctl(&scratch, &["workflow-validate", "--definition", missing]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(
        ran.stderr.contains("[Errno 2] No such file or directory"),
        "{ran:?}"
    );
    let ran = ctl(&scratch, &["workflow-save", "flow", "--definition", "-"]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(
        ran.stderr
            .starts_with("harflow-ctl: error: Expecting value"),
        "{ran:?}"
    );
    assert!(!scratch.root().exists());
}

#[test]
fn a_name_differing_only_by_case_conflicts_and_writes_nothing() {
    let scratch = Scratch::new("case");
    assert_eq!(save(&scratch, "foo", &definition("foo", None), &[]).code, 0);
    let before = stored(&scratch.root(), "foo").unwrap();
    let ran = save(&scratch, "Foo", &definition("Foo", None), &[]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(
        ran.stderr
            .contains("Workflow name Foo conflicts with existing workflow foo"),
        "{ran:?}"
    );
    assert!(
        ran.stdout.contains("\"code\": \"workflow_error\""),
        "{ran:?}"
    );
    assert_eq!(names(&scratch), ["foo"]);
    assert_eq!(stored(&scratch.root(), "Foo"), None);
    assert_eq!(stored(&scratch.root(), "foo").unwrap(), before);
    let got = ctl(&scratch, &["workflow-get", "FOO", "--json"]);
    assert_eq!(got.code, 1, "{got:?}");
    assert!(got.stderr.contains("Workflow FOO not found"), "{got:?}");
    let deleted = ctl(&scratch, &["workflow-delete", "FOO", "--json"]);
    assert_eq!(deleted.code, 1, "{deleted:?}");
    assert_eq!(names(&scratch), ["foo"]);
}

#[test]
fn workflow_ids_are_lowercase_hex_uuid4() {
    let scratch = Scratch::new("ids");
    let mut seen = std::collections::BTreeSet::new();
    for index in 0..24 {
        let name = format!("flow{index}");
        let id = workflow_id(&save(&scratch, &name, &definition(&name, None), &[]));
        assert_eq!(id.len(), 32, "{id}");
        assert!(
            id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
            "{id}"
        );
        assert_eq!(&id[12..13], "4", "{id}");
        assert!(matches!(&id[16..17], "8" | "9" | "a" | "b"), "{id}");
        assert!(seen.insert(id), "an id was drawn twice");
    }
}

#[test]
fn json_form_has_the_envelope_key_order_and_one_trailing_newline() {
    let scratch = Scratch::new("json-form");
    let empty = ctl(&scratch, &["workflow-list", "--json"]);
    assert_eq!(
        empty.stdout,
        format!("{{\"v\": 1, \"result\": {{\"workflows\": []}}{}", tail())
    );
    let described = definition("flow", Some("caf\u{e9} \u{20ac}"));
    let saved = save(&scratch, "flow", &described, &[]);
    let id = workflow_id(&saved);
    let get = ctl(&scratch, &["workflow-get", "flow", "--json"]);
    let list = ctl(&scratch, &["workflow-list", "--json"]);
    for (ran, prefix) in [
        (&saved, "{\"v\": 1, \"result\": {\"name\": \"flow\", "),
        (&get, "{\"v\": 1, \"result\": {\"name\": \"flow\", "),
        (
            &list,
            "{\"v\": 1, \"result\": {\"workflows\": [{\"name\": \"flow\", ",
        ),
    ] {
        assert_eq!(ran.code, 0, "{ran:?}");
        assert!(ran.stdout.starts_with(prefix), "{}", ran.stdout);
        assert!(ran.stdout.ends_with(&tail()), "{}", ran.stdout);
        assert_eq!(ran.stdout.matches('\n').count(), 1, "one trailing newline");
        // ensure_ascii: the description is escaped.
        assert!(ran.stdout.contains("caf\\u00e9 \\u20ac"), "{}", ran.stdout);
        assert!(ran.stdout.contains(&format!("\"workflow_id\": \"{id}\"")));
    }
    assert_eq!(saved.stdout, get.stdout);
    let order = [
        "\"name\"",
        "\"routing_mode\"",
        "\"orchestrator\"",
        "\"nodes\"",
        "\"revision\"",
        "\"workflow_id\"",
        "\"updated_at\"",
    ];
    let at: Vec<usize> = order
        .iter()
        .map(|key| get.stdout.find(key).unwrap())
        .collect();
    assert!(at.windows(2).all(|pair| pair[0] < pair[1]), "{at:?}");
    let deleted = ctl(&scratch, &["workflow-delete", "flow", "--json"]);
    assert_eq!(
        deleted.stdout,
        format!(
            "{{\"v\": 1, \"result\": {{\"deleted\": \"flow\"}}{}",
            tail()
        )
    );
}

#[test]
fn pretty_form_is_indent_two_with_one_trailing_newline() {
    let scratch = Scratch::new("pretty-form");
    let path = scratch.write("d.json", &definition("flow", Some("caf\u{e9}")));
    let saved = ctl(&scratch, &["workflow-save", "flow", "--definition", &path]);
    let get = ctl(&scratch, &["workflow-get", "flow"]);
    let list = ctl(&scratch, &["workflow-list"]);
    assert_eq!(saved.stdout, get.stdout);
    assert!(
        get.stdout
            .starts_with("{\n  \"name\": \"flow\",\n  \"routing_mode\": \"explicit\",\n"),
        "{}",
        get.stdout
    );
    assert!(get.stdout.ends_with("\n}\n") && !get.stdout.ends_with("\n\n"));
    assert!(
        get.stdout.contains("\"description\": \"caf\\u00e9\""),
        "{}",
        get.stdout
    );
    assert!(
        !get.stdout.contains("\"product\""),
        "the pretty form has no envelope"
    );
    assert!(
        list.stdout
            .starts_with("{\n  \"workflows\": [\n    {\n      \"name\": \"flow\","),
        "{}",
        list.stdout
    );
    assert!(list.stdout.ends_with("\n  ]\n}\n"));
    let deleted = ctl(&scratch, &["workflow-delete", "flow"]);
    assert_eq!(deleted.stdout, "{\n  \"deleted\": \"flow\"\n}\n");
}

#[test]
fn deleting_a_referenced_workflow_reports_referrers_and_is_not_refused() {
    let scratch = Scratch::new("referenced");
    let child = workflow_id(&save(&scratch, "child", &definition("child", None), &[]));
    let parent = save(
        &scratch,
        "parent",
        &parent_definition("parent", &child),
        &[],
    );
    assert_eq!(parent.code, 0, "{parent:?}");
    let json = ctl(&scratch, &["workflow-delete", "child", "--json"]);
    assert_eq!(json.code, 0, "{json:?}");
    let keys: Vec<usize> = ["\"deleted\"", "\"referenced_by\"", "\"notice\""]
        .iter()
        .map(|key| json.stdout.find(key).unwrap())
        .collect();
    assert!(
        keys.windows(2).all(|pair| pair[0] < pair[1]),
        "{}",
        json.stdout
    );
    assert!(
        json.stdout.contains("\"referenced_by\": [\"parent\"]"),
        "{}",
        json.stdout
    );
    assert!(json.stdout.ends_with(&tail()));
    assert_eq!(names(&scratch), ["parent"]);
}
