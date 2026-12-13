#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! The Codex enforcement disclosure per freedom and network cell, including the two refused
//! cells and the configured-roots observation (codex.py 3ce4b9d:1050-1085).
#[path = "codex_launch_support/mod.rs"]
mod support;

use hf_application::backend_launch::BackendLaunchPlanner;
use hf_backends::codex::CodexLaunch;
use hf_domain::{
    backend_capabilities::{Enforcement, LocalCommit, NetworkAccess},
    launch_options::{CapabilityRefusal, Freedom},
};
use support::*;

const RO: &str = "codex sandbox: read-only";
const WW: &str = "codex sandbox: workspace-write + -c ";
const FULL: &str = "codex sandbox: danger-full-access";
const SUFFIX: &str = "; requested pins, effective inherited authority unestablished";
const ENABLE: &str = "sandbox_workspace_write.network_access=true";
const DISABLE: &str = "sandbox_workspace_write.network_access=false";

fn enforce(freedom: Freedom, network: Option<bool>) -> Result<Enforcement, CapabilityRefusal> {
    CodexLaunch::default().enforcement(CWD, &options(freedom, network))
}

#[test]
fn every_valid_cell_reports_requested_pins_only() {
    use NetworkAccess::{Enabled, NotControlled, Unrestricted};
    // (freedom, network, mechanism prefix, network_access, publish, caveat count)
    let (ro, ww, full) = (RO, WW, FULL);
    let cells = [
        (Freedom::ReadOnly, None, ro, NotControlled, false, 5),
        (Freedom::ReadOnly, Some(false), ro, NotControlled, false, 5),
        (Freedom::WriteInRepo, None, ww, NotControlled, false, 5),
        (Freedom::WriteInRepo, Some(true), ww, Enabled, false, 7),
        (
            Freedom::WriteInRepo,
            Some(false),
            ww,
            NotControlled,
            false,
            5,
        ),
        (Freedom::Publish, None, ww, Enabled, true, 6),
        (Freedom::Publish, Some(true), ww, Enabled, true, 6),
        (Freedom::Publish, Some(false), ww, NotControlled, true, 5),
        (Freedom::Unrestricted, None, full, Unrestricted, true, 5),
        (
            Freedom::Unrestricted,
            Some(true),
            full,
            Unrestricted,
            true,
            5,
        ),
    ];
    for (freedom, network, prefix, access, publish, caveats) in cells {
        let e = enforce(freedom, network).unwrap();
        let cell = format!("{freedom:?} {network:?}");
        assert!(
            e.mechanism.starts_with(prefix) && e.mechanism.ends_with(SUFFIX),
            "{cell}"
        );
        assert_eq!(e.network_access, access, "{cell}");
        assert_eq!(e.publish_attempts_allowed, publish, "{cell}");
        assert_eq!(e.caveats.len(), caveats, "{cell}");
        assert_eq!(e.freedom, freedom);
        assert!(
            !e.os_enforced
                && !e.writes_confined
                && !e.commit_push_blocked
                && !e.direct_commit_commands_denied
        );
        assert_eq!(e.local_commit, LocalCommit::NotEnforced);
    }
}

#[test]
fn the_mechanism_names_the_pair_that_is_written() {
    let pair = |f, n| enforce(f, n).unwrap().mechanism;
    assert_eq!(
        pair(Freedom::WriteInRepo, None),
        format!("codex sandbox: workspace-write + -c {DISABLE}{SUFFIX}")
    );
    assert_eq!(
        pair(Freedom::Publish, None),
        format!("codex sandbox: workspace-write + -c {ENABLE}{SUFFIX}")
    );
    assert_eq!(
        pair(Freedom::Publish, Some(false)),
        format!("codex sandbox: workspace-write + -c {DISABLE}{SUFFIX}")
    );
    assert_eq!(
        pair(Freedom::ReadOnly, None),
        format!("codex sandbox: read-only{SUFFIX}")
    );
    assert_eq!(
        pair(Freedom::Unrestricted, None),
        format!("codex sandbox: danger-full-access{SUFFIX}")
    );
}

#[test]
fn caveats_are_in_python_order() {
    let caveats = |f, n| enforce(f, n).unwrap().caveats;
    let write = caveats(Freedom::WriteInRepo, Some(true));
    assert!(write[0].starts_with("Harflow requests workspace-write"));
    assert!(write[1].starts_with("Ordinary codex exec inherits"));
    assert!(write[2].starts_with("Ordinary workspace-write exec can persist"));
    assert!(write[3].starts_with("Configured writable_roots are partial observations"));
    assert!(write[4].starts_with("Inherited MCP servers"));
    assert!(write[5].starts_with("The requested network enable pin"));
    assert!(write[6].starts_with("network=True uses publish's default argv"));
    let publish = caveats(Freedom::Publish, None);
    assert_eq!(publish.len(), 6);
    assert!(publish[5].starts_with("The requested network enable pin"));
    assert_eq!(
        caveats(Freedom::Unrestricted, None)[0],
        "danger-full-access requests no sandbox restrictions."
    );
    // The read-only note belongs to the projection, not to the record.
    let read = caveats(Freedom::ReadOnly, None);
    assert!(read[0].starts_with("Harflow requests a read-only sandbox"));
    assert!(read.iter().all(|c| !c.starts_with("Read-only describes")));
}

#[test]
fn the_two_unhonourable_cells_are_refused_before_anything_else() {
    let cannot_enable = enforce(Freedom::ReadOnly, Some(true)).unwrap_err();
    assert!(matches!(
        cannot_enable,
        CapabilityRefusal::NetworkEnable {
            backend: "codex",
            ..
        }
    ));
    let cannot_block = enforce(Freedom::Unrestricted, Some(false)).unwrap_err();
    assert_eq!(
        cannot_block.message(),
        "the codex backend cannot block network at freedom 'unrestricted'; network=False is accepted only at ['read_only', 'write_in_repo', 'publish']"
    );
}

#[test]
fn configured_roots_are_appended_deduplicated_and_only_at_workspace_write() {
    let roots = vec![
        "/data/a".to_owned(),
        "/tmp".into(),
        "/data/a".into(),
        "/b c".into(),
    ];
    let planner = CodexLaunch::new(roots);
    let writable = |f| {
        planner
            .enforcement(CWD, &options(f, None))
            .unwrap()
            .writable_roots
    };
    let expected = [
        "the working directory",
        "/tmp",
        "$TMPDIR",
        "/data/a",
        "/b c",
    ];
    assert_eq!(writable(Freedom::WriteInRepo), expected);
    assert_eq!(writable(Freedom::Publish), expected);
    assert!(writable(Freedom::ReadOnly).is_empty());
    assert_eq!(
        writable(Freedom::Unrestricted),
        ["anywhere the user can write"]
    );
    // An empty observation is not a claim of no additional authority: the uncertainty caveat stays.
    let none = CodexLaunch::default()
        .enforcement(CWD, &options(Freedom::WriteInRepo, None))
        .unwrap();
    assert_eq!(
        none.writable_roots,
        ["the working directory", "/tmp", "$TMPDIR"]
    );
    assert!(
        none.caveats.iter().any(
            |c| c.contains("absent, unreadable or malformed settings do not establish absence")
        )
    );
}

#[test]
fn enforcement_ignores_the_cwd() {
    let planner = CodexLaunch::default();
    let launch = options(Freedom::Publish, None);
    assert_eq!(
        planner.enforcement("/a", &launch),
        planner.enforcement("/b", &launch)
    );
}
