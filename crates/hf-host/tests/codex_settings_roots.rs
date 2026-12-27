#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use hf_interfaces::codex_config::configured_writable_roots;
use hf_platform::codex_settings::read_codex_config;
use std::{
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn reads_configured_profile_roots_from_the_child_settings_file() {
    let suffix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let folder = fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!(
            "hf-codex-settings-roots-{}-{suffix}",
            std::process::id()
        ));
    fs::create_dir(&folder).unwrap();
    let scratch = Scratch(folder);
    fs::write(
        scratch.0.join("config.toml"),
        "profile = 'selected'\r[sandbox_workspace_write]\rwritable_roots = ['/global']\r\n[profiles.selected.sandbox_workspace_write]\r\nwritable_roots = ['/selected']\r",
    )
    .unwrap();
    let environment = [("CODEX_HOME".into(), scratch.0.as_os_str().to_owned())];
    let config = read_codex_config(&environment).unwrap();
    assert_eq!(configured_writable_roots(&config), ["/selected"]);
}
