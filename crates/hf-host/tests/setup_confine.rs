#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

//! The test-only write confinement of `harflow-setup` (`HARFLOW_SETUP_TEST_CONFINE_ROOT`): writes
//! beneath the root succeed, including missing nested directories; writes that resolve outside it,
//! through a config symlink or a linked directory, are refused and the outside tree is untouched.
mod setup_install_support;
mod setup_status_support;
use setup_install_support::{desktop_default, env, rig, run, tree::snapshot};
use setup_status_support::Root;
use std::{fs, os::unix::fs::symlink, path::Path};

#[test]
fn confined_writes_succeed_including_missing_nested_directories() {
    let root = rig("confine-ok");
    let nested = format!("{}/home/a/b/c/claude.json", root.text());
    let ran = run(
        &root,
        &[
            "--client",
            "claude-desktop,cursor",
            "--desktop-config",
            &nested,
        ],
        &[],
    );
    assert_eq!(ran.exit, 0, "{}{}", ran.stdout, ran.stderr);
    assert!(Path::new(&nested).is_file());
    assert!(root.0.join("home/.cursor/mcp.json").is_file());
}

#[test]
fn a_config_symlink_out_of_the_root_is_refused_and_the_outside_tree_is_untouched() {
    let root = rig("confine-link");
    let outside = Root::new("confine-outside");
    fs::write(outside.0.join("home/real.json"), "{\"keep\": 1}").unwrap();
    let before = snapshot(&outside);
    symlink(
        outside.0.join("home/real.json"),
        root.0.join("home/link.json"),
    )
    .unwrap();
    symlink(
        outside.0.join("home/later.json"),
        root.0.join("home/dangling.json"),
    )
    .unwrap();
    symlink(&outside.0, root.0.join("home/linkdir")).unwrap();
    for config in ["link.json", "dangling.json", "linkdir/sub/deep.json"] {
        let path = format!("{}/home/{config}", root.text());
        let ran = run(
            &root,
            &["--client", "claude-desktop", "--desktop-config", &path],
            &[],
        );
        assert_eq!(ran.exit, 1, "{config}: {}", ran.stdout);
        assert!(
            ran.stdout
                .contains("HARFLOW_SETUP_TEST_CONFINE_ROOT refuses to write"),
            "{config}: {}",
            ran.stdout
        );
        assert_eq!(snapshot(&outside), before, "{config}");
        assert!(!outside.0.join("home/later.json").exists());
        let uninstall = run(
            &root,
            &[
                "--uninstall",
                "--client",
                "claude-desktop",
                "--desktop-config",
                &path,
            ],
            &[],
        );
        assert_eq!(snapshot(&outside), before, "{config} uninstall");
        assert_eq!(uninstall.exit, 0, "{}", uninstall.stdout);
    }
}

#[test]
fn a_backup_beside_a_target_outside_the_root_is_refused_before_the_copy() {
    let root = rig("confine-backup");
    let outside = Root::new("confine-backup-outside");
    fs::write(outside.0.join("home/real.json"), "{}").unwrap();
    symlink(
        outside.0.join("home/real.json"),
        root.0.join("home/link.json"),
    )
    .unwrap();
    let before = snapshot(&outside);
    let path = format!("{}/home/link.json", root.text());
    let ran = run(
        &root,
        &["--client", "claude-desktop", "--desktop-config", &path],
        &[],
    );
    assert_eq!(ran.exit, 1);
    assert_eq!(snapshot(&outside), before);
    assert_eq!(
        fs::read_to_string(outside.0.join("home/real.json")).unwrap(),
        "{}"
    );
}

#[test]
fn an_unusable_confinement_root_refuses_every_write() {
    let root = rig("confine-bad");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_harflow-setup"))
        .args(["--client", "claude-desktop"])
        .env_clear()
        .envs(env(&root, &[]))
        .env("HARFLOW_SETUP_TEST_CONFINE_ROOT", root.0.join("missing"))
        .current_dir(root.0.join("cwd"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(!desktop_default(&root).exists());
}

#[test]
fn a_symlinked_config_is_written_through_its_canonical_target() {
    let root = rig("realpath");
    fs::create_dir_all(root.0.join("home/real")).unwrap();
    symlink(root.0.join("home/real"), root.0.join("home/alias")).unwrap();
    fs::write(root.0.join("home/real/c.json"), "{}").unwrap();
    symlink("alias/c.json", root.0.join("home/link.json")).unwrap();
    let link = format!("{}/home/link.json", root.text());
    let ran = run(
        &root,
        &["--client", "claude-desktop", "--desktop-config", &link],
        &[],
    );
    assert_eq!(ran.exit, 0, "{}", ran.stdout);
    let canonical = fs::canonicalize(root.0.join("home/real/c.json")).unwrap();
    assert!(
        ran.stdout
            .contains(&format!("wrote {}", canonical.display())),
        "{}",
        ran.stdout
    );
    assert!(
        fs::symlink_metadata(root.0.join("home/link.json"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    if cfg!(target_os = "linux") {
        assert!(!ran.stdout.contains("/private/"), "{}", ran.stdout);
    }
}
