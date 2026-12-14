//! Mistral Vibe and opencode installs and dry-runs over scripted commands: the add, the
//! replacement of an existing entry (which makes no backup) and the previews. Uninstall is in
//! `tests_vibe_uninstall`, runner faults in `tests_vibe_faults`.
use super::{
    port::RunOutcome,
    tests::Fake,
    tests_cli_install::{argv_log, install_row, out},
    tests_install::{run_install, with_server},
};
use hf_domain::setup::{
    client::ClientId,
    outcome::{Status, install_exit_code},
};

const PATH_ENV: &str = "/s:/c:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";
pub(super) const ADD: &str = "vibe mcp add harflow --transport stdio --command /s/harflow-server --env PATH=/s:/c:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";
pub(super) const REMOVE: &str = "vibe mcp remove harflow";
pub(super) const CONFIG: &str = "/h/.vibe/config.toml";
pub(super) const BACKUP: &str = "/h/.vibe/config.toml.bak-20261213-000000";
pub(super) const NOTE: &str = "backed up /h/.vibe/config.toml to /h/.vibe/config.toml.bak-20261213-000000 first (vibe mcp remove strips comments)";
pub(super) const ADDED: &str = "Added MCP server `harflow`.\n";
pub(super) const ALREADY: &str = "MCP server `harflow` is already configured.\n";
pub(super) const REMOVED: &str = "Removed MCP server `harflow`.\n";
pub(super) const ABSENT: &str = "MCP server `harflow` is not configured in the user config.\n";
pub(super) const CONFLICT: &str =
    "usage: vibe mcp add\nvibe mcp: error: MCP server name `harflow` is already configured.\n";

pub(super) fn rig(replies: Vec<RunOutcome>) -> Fake {
    let fake = with_server().tool("vibe", "/c/vibe");
    fake.scripted.borrow_mut().extend(replies);
    fake
}

pub(super) fn with_config(fake: Fake) -> Fake {
    fake.file(CONFIG, "# comment\n")
}

#[test]
fn a_fresh_add_runs_once_from_home_and_needs_the_added_sentence() {
    let fake = rig(vec![out(0, ADDED)]);
    let row = install_row(&fake, ClientId::Vibe, false);
    assert_eq!(row.status, Status::Applied);
    assert_eq!(row.detail, "add command succeeded (~/.vibe/config.toml)");
    assert_eq!(row.steps, [ADD]);
    let runs = fake.runs.borrow();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].cwd.as_deref(), Some("/h"));
    assert!(runs[0].stdin_null);
    assert_eq!(runs[0].timeout_seconds, 60);
    assert!(fake.copies.borrow().is_empty() && fake.writes.borrow().is_empty());
}

#[test]
fn opencode_adds_with_the_shared_judge() {
    let fake = with_server().tool("opencode", "/c/opencode");
    fake.scripted.borrow_mut().push_back(out(0, ""));
    let row = install_row(&fake, ClientId::Opencode, false);
    assert_eq!(
        row.detail,
        "add command succeeded (~/.config/opencode/opencode.jsonc)"
    );
    assert_eq!(
        argv_log(&fake),
        [format!(
            "opencode mcp add harflow --env PATH={PATH_ENV} -- /s/harflow-server"
        )]
    );
    let fake = with_server().tool("opencode", "/c/opencode");
    fake.scripted.borrow_mut().push_back(out(2, "no\n"));
    let row = install_row(&fake, ClientId::Opencode, false);
    assert_eq!(
        (row.status, row.detail.as_str()),
        (Status::Failed, "add command failed (exit 2)")
    );
    assert_eq!(row.diagnostics, ["no"]);
}

#[test]
fn a_dry_run_previews_the_command_and_runs_nothing_even_for_an_absent_client() {
    for (client, line) in [
        (ClientId::Vibe, format!("would run: {ADD}")),
        (
            ClientId::Opencode,
            format!(
                "would run: opencode mcp add harflow --env PATH={PATH_ENV} -- /s/harflow-server"
            ),
        ),
    ] {
        let fake = with_config(rig(vec![out(0, ADDED)]).tool("opencode", "/c/opencode"));
        let row = install_row(&fake, client, true);
        assert_eq!((row.status, row.detail), (Status::Previewed, line));
        assert!(row.diagnostics.is_empty());
        assert!(fake.runs.borrow().is_empty());
        assert!(fake.writes.borrow().is_empty() && fake.copies.borrow().is_empty());
        let absent = with_server();
        let row = install_row(&absent, client, true);
        assert_eq!(row.status, Status::Previewed);
        assert_eq!(row.diagnostics.len(), 1);
        assert!(row.diagnostics[0].starts_with("note: `"));
        assert!(absent.runs.borrow().is_empty());
    }
}

#[test]
fn an_identical_entry_is_replaced_without_a_backup() {
    let fake = with_config(rig(vec![out(0, ALREADY), out(0, REMOVED), out(0, ADDED)]));
    let row = install_row(&fake, ClientId::Vibe, false);
    assert_eq!(row.status, Status::Applied);
    assert_eq!(
        row.detail,
        "the previous entry was removed; add command succeeded (~/.vibe/config.toml)"
    );
    assert_eq!(argv_log(&fake), [ADD, REMOVE, ADD]);
    assert_eq!(row.steps, [ADD, REMOVE, ADD]);
    assert!(fake.copies.borrow().is_empty(), "install never backs up");
    assert!(row.diagnostics.is_empty());
}

#[test]
fn a_differing_entry_is_replaced_and_a_vanished_one_is_said_to_be_absent() {
    let fake = rig(vec![out(2, CONFLICT), out(0, ABSENT), out(0, ADDED)]);
    let row = install_row(&fake, ClientId::Vibe, false);
    assert_eq!(
        row.detail,
        "no entry was found to remove; add command succeeded (~/.vibe/config.toml)"
    );
    let fake = rig(vec![out(1, CONFLICT), out(0, REMOVED), out(0, ADDED)]);
    assert_eq!(
        install_row(&fake, ClientId::Vibe, false).status,
        Status::Applied
    );
}

#[test]
fn each_replacement_step_stops_the_flow_where_python_does() {
    let cases: [(Vec<RunOutcome>, Status, usize); 6] = [
        (vec![out(0, ALREADY), out(3, "locked\n")], Status::Failed, 2),
        (vec![out(0, ALREADY), out(0, "huh\n")], Status::Unknown, 2),
        (
            vec![out(0, ALREADY), out(0, REMOVED), out(2, "no\n")],
            Status::Failed,
            3,
        ),
        (
            vec![out(0, ALREADY), out(0, REMOVED), out(0, ALREADY)],
            Status::Unknown,
            3,
        ),
        (
            vec![out(0, ALREADY), out(0, REMOVED), out(0, "")],
            Status::Unknown,
            3,
        ),
        (vec![out(0, "huh\n")], Status::Unknown, 1),
    ];
    for (replies, status, runs) in cases {
        let fake = rig(replies);
        let row = install_row(&fake, ClientId::Vibe, false);
        assert_eq!(
            (row.status, fake.runs.borrow().len()),
            (status, runs),
            "{row:?}"
        );
    }
    let fake = rig(vec![out(0, ALREADY), out(0, REMOVED), out(2, "no\n")]);
    let row = install_row(&fake, ClientId::Vibe, false);
    assert_eq!(
        row.diagnostics,
        [format!("restore it with: {ADD}"), "no".to_owned()]
    );
}

#[test]
fn name_conflict_text_is_a_collision_only_after_a_failed_add() {
    let fake = rig(vec![out(0, CONFLICT)]);
    let row = install_row(&fake, ClientId::Vibe, false);
    assert_eq!(row.status, Status::Unknown);
    assert_eq!(fake.runs.borrow().len(), 1);
}

#[test]
fn a_dry_run_of_every_cli_client_never_runs_a_command() {
    let fake = with_server();
    let fake = ["claude", "codex", "opencode", "vibe", "agy"]
        .into_iter()
        .fold(fake, |fake, name| fake.tool(name, &format!("/c/{name}")));
    let all = [
        ClientId::ClaudeCode,
        ClientId::Codex,
        ClientId::Opencode,
        ClientId::Vibe,
        ClientId::Antigravity,
    ];
    let report = run_install(&fake, &all, true);
    assert!(
        report
            .results
            .iter()
            .all(|row| row.status == Status::Previewed)
    );
    assert!(fake.runs.borrow().is_empty());
    assert!(fake.writes.borrow().is_empty() && fake.copies.borrow().is_empty());
    assert_eq!(install_exit_code(&report.results), 0);
}
