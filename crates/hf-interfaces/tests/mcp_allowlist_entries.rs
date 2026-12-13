#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! How decoded harness configurations read as `server/tool` entries, including the wrongly
//! shaped ones: each must be Python's type error (or the engine's text in its position), never a
//! silent empty list.
use hf_domain::mcp_allowlist::{backend::Backend, entries::entries};
use hf_interfaces::setup::{decode, jsonc};

fn json_entries(backend: Backend, text: &str) -> Result<Vec<String>, String> {
    entries(backend, &jsonc::loads(text)?)
}

fn toml_entries(backend: Backend, text: &str) -> Result<Vec<String>, String> {
    entries(backend, &decode::toml(text)?)
}

fn list(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

#[test]
fn claude_rules_and_the_bare_server_alias() {
    let rules = r#"{"permissions": {"allow": ["mcp__zeta__tool", "mcp__zeta", "mcp__a__*", "mcp__a__b.c",
        "Bash(ls)", "mcp__bad name__x", "mcp__zeta__tool", "mcp__x__y__z", "mcp__", "mcp__a__"]}}"#;
    assert_eq!(
        json_entries(Backend::Claude, rules).unwrap(),
        list(&["a/*", "a/b.c", "x__y/z", "zeta/*", "zeta/tool"])
    );
    let underscores =
        r#"{"permissions": {"allow": ["mcp__a_b", "mcp__a___b", "mcp__a__b__c__d"]}}"#;
    assert_eq!(
        json_entries(Backend::Claude, underscores).unwrap(),
        list(&["a_/b", "a__b__c/d", "a_b/*"])
    );
}

#[test]
fn antigravity_rules() {
    let rules = r#"{"permissions": {"allow": ["mcp(z/t)", "mcp(a/*)", "mcp(a/b.c)", "mcp__a__b",
        "mcp(bad name/x)", "mcp(a/b/c)", "mcp()", "mcp(a/)"]}}"#;
    assert_eq!(
        json_entries(Backend::Antigravity, rules).unwrap(),
        list(&["a/*", "a/b.c", "z/t"])
    );
}

#[test]
fn codex_collects_approvals_and_does_not_validate_names() {
    let text = "[mcp_servers.zeta]\ncommand = \"z\"\ndefault_tools_approval_mode = \"approve\"\n\
        [mcp_servers.zeta.tools.alpha]\napproval_mode = \"approve\"\n\
        [mcp_servers.alpha.tools.\"b.c\"]\napproval_mode = \"approve\"\n\
        [mcp_servers.alpha.tools.d]\napproval_mode = \"prompt\"\n\
        [mcp_servers.\"a b\"]\ndefault_tools_approval_mode = \"approve\"\n";
    assert_eq!(
        toml_entries(Backend::Codex, text).unwrap(),
        list(&["a b/*", "alpha/b.c", "zeta/*", "zeta/alpha"])
    );
}

#[test]
fn vibe_and_opencode_match_the_longest_server_prefix_and_stop_there() {
    let vibe = "[[mcp_servers]]\nname = \"harflow\"\n[[mcp_servers]]\nname = \"harflow_mcp\"\n[[mcp_servers]]\ntransport = \"x\"\n\
        [tools.harflow_mcp_apply]\npermission = \"always\"\n[tools.harflow_x]\npermission = \"always\"\n\
        [tools.harflow_bad]\npermission = \"ask\"\n[tools.other_tool]\npermission = \"always\"\n";
    let want = list(&["harflow/x", "harflow_mcp/apply"]);
    assert_eq!(toml_entries(Backend::Vibe, vibe).unwrap(), want);
    let opencode = r#"{"mcp": {"harflow": {}, "harflow_mcp": {}}, "permission": {"harflow_mcp_apply": "allow",
        "harflow_x": "allow", "harflow_y": "ask", "other_t": "allow", "harflow_a b": "allow", "edit": "allow"}}"#;
    assert_eq!(json_entries(Backend::Opencode, opencode).unwrap(), want);
    let stops = r#"{"mcp": {"a": {}, "a_b": {}}, "permission": {"a_b_c d": "allow"}}"#;
    assert_eq!(
        json_entries(Backend::Opencode, stops).unwrap(),
        Vec::<String>::new()
    );
}

type Row = (Backend, &'static str, &'static str);

const JSON_SHAPES: &[Row] = &[
    (
        Backend::Claude,
        "[1]",
        "'list' object has no attribute 'get'",
    ),
    (
        Backend::Claude,
        "null",
        "'NoneType' object has no attribute 'get'",
    ),
    (
        Backend::Claude,
        r#"{"permissions": []}"#,
        "'list' object has no attribute 'get'",
    ),
    (
        Backend::Claude,
        r#"{"permissions": null}"#,
        "'NoneType' object has no attribute 'get'",
    ),
    (
        Backend::Claude,
        r#"{"permissions": {"allow": null}}"#,
        "'NoneType' object is not iterable",
    ),
    (
        Backend::Claude,
        r#"{"permissions": {"allow": 1}}"#,
        "'int' object is not iterable",
    ),
    (
        Backend::Claude,
        r#"{"permissions": {"allow": [1]}}"#,
        "'int' object is not subscriptable",
    ),
    (
        Backend::Claude,
        r#"{"permissions": {"allow": [null]}}"#,
        "'NoneType' object is not subscriptable",
    ),
    (
        Backend::Claude,
        r#"{"permissions": {"allow": [{}]}}"#,
        "unhashable type: 'slice'",
    ),
    (
        Backend::Claude,
        r#"{"permissions": {"allow": [[]]}}"#,
        "expected string or bytes-like object, got 'list'",
    ),
    (
        Backend::Antigravity,
        r#"{"permissions": {"allow": [1]}}"#,
        "expected string or bytes-like object, got 'int'",
    ),
    (
        Backend::Opencode,
        r#"{"permission": "ask"}"#,
        "'str' object has no attribute 'items'",
    ),
    (
        Backend::Opencode,
        r#"{"permission": null}"#,
        "'NoneType' object has no attribute 'items'",
    ),
    (
        Backend::Opencode,
        r#"{"permission": {"s_t": "allow"}, "mcp": null}"#,
        "'NoneType' object is not iterable",
    ),
    (
        Backend::Opencode,
        r#"{"permission": {"s_t": "allow"}, "mcp": [1]}"#,
        "object of type 'int' has no len()",
    ),
];

const TOML_SHAPES: &[Row] = &[
    (
        Backend::Codex,
        "mcp_servers = 1\n",
        "'Integer' object has no attribute 'items'",
    ),
    (
        Backend::Codex,
        "mcp_servers = {a = 1}\n",
        "'Integer' object has no attribute 'get'",
    ),
    (
        Backend::Codex,
        "[mcp_servers.a]\ntools = 3\n",
        "'Integer' object has no attribute 'items'",
    ),
    (
        Backend::Codex,
        "[mcp_servers.a.tools]\nt = \"s\"\n",
        "'String' object has no attribute 'get'",
    ),
    (
        Backend::Codex,
        "[mcp_servers.a.tools]\nt = [1]\n",
        "'Array' object has no attribute 'get'",
    ),
    (
        Backend::Vibe,
        "[mcp_servers]\nx = 1\n[tools.a_b]\npermission = \"always\"\n",
        "'str' object has no attribute 'get'",
    ),
    (
        Backend::Vibe,
        "tools = 1\n",
        "'Integer' object has no attribute 'items'",
    ),
    (
        Backend::Vibe,
        "[tools]\na_b = 1\n",
        "'Integer' object has no attribute 'get'",
    ),
    (
        Backend::Vibe,
        "mcp_servers = 1\n[tools.a_b]\npermission = \"always\"\n",
        "'Integer' object is not iterable",
    ),
    (
        Backend::Vibe,
        "[[mcp_servers]]\nname = 5\n[tools.a_b]\npermission = \"always\"\n",
        "object of type 'Integer' has no len()",
    ),
];

#[test]
fn json_wrong_shapes_are_python_type_errors() {
    for (backend, text, message) in JSON_SHAPES {
        assert_eq!(
            json_entries(*backend, text),
            Err((*message).to_owned()),
            "{text}"
        );
    }
}

#[test]
fn toml_wrong_shapes_are_tomlkit_type_errors() {
    for (backend, text, message) in TOML_SHAPES {
        assert_eq!(
            toml_entries(*backend, text),
            Err((*message).to_owned()),
            "{text}"
        );
    }
}

#[test]
fn missing_sections_and_empty_values_are_no_entries() {
    for backend in [Backend::Claude, Backend::Antigravity, Backend::Opencode] {
        assert_eq!(json_entries(backend, "{}").unwrap(), Vec::<String>::new());
    }
    for backend in [Backend::Codex, Backend::Vibe] {
        assert_eq!(toml_entries(backend, "").unwrap(), Vec::<String>::new());
    }
    assert_eq!(
        json_entries(Backend::Claude, r#"{"permissions": {"allow": []}}"#).unwrap(),
        Vec::<String>::new()
    );
}

#[test]
fn server_names_are_checked_only_as_python_reaches_them() {
    let none = Vec::<String>::new();
    // An empty container name is falsy and skipped by vibe.
    let vibe = "[[mcp_servers]]\nname = []\n[tools.a_t]\npermission = \"always\"\n";
    assert_eq!(toml_entries(Backend::Vibe, vibe).unwrap(), none);
    // A non-empty one fails only when the search reaches it.
    let reached = "[[mcp_servers]]\nname = [1]\n[tools.a_t]\npermission = \"always\"\n";
    assert_eq!(
        toml_entries(Backend::Vibe, reached),
        Err("startswith first arg must be str or a tuple of str, not list".to_owned())
    );
    let shorter = "[[mcp_servers]]\nname = [1]\n[[mcp_servers]]\nname = \"abc\"\n[tools.abc_t]\npermission = \"always\"\n";
    assert_eq!(
        toml_entries(Backend::Vibe, shorter).unwrap(),
        list(&["abc/t"])
    );
    // OpenCode stops at the first match, so a later container is never reached.
    let early = r#"{"mcp": ["a", []], "permission": {"a_t": "allow"}}"#;
    assert_eq!(
        json_entries(Backend::Opencode, early).unwrap(),
        list(&["a/t"])
    );
    let late = r#"{"mcp": ["a", []], "permission": {"b_t": "allow"}}"#;
    assert_eq!(
        json_entries(Backend::Opencode, late),
        Err("can only concatenate list (not \"str\") to list".to_owned())
    );
    let object = r#"{"mcp": [{}], "permission": {"b_t": "allow"}}"#;
    assert_eq!(
        json_entries(Backend::Opencode, object),
        Err("unsupported operand type(s) for +: 'dict' and 'str'".to_owned())
    );
    // Without an allowed tool the names are never looked at.
    let unused = r#"{"mcp": [1], "permission": {"b_t": "ask"}}"#;
    assert_eq!(json_entries(Backend::Opencode, unused).unwrap(), none);
}
