//! Codex user configuration. Evidence: HarflowMCP 3ce4b9d backends/codex.py:1029-1048.
use toml::de::DeTable;

/// The `writable_roots` that `config.toml` text names; a value in the selected profile wins, even an unusable one.
/// A partial observation, never authority: unusable text or values give no roots.
pub fn configured_writable_roots(text: &str) -> Vec<String> {
    let Ok(config) = DeTable::parse(text) else {
        return Vec::new();
    };
    let config = config.get_ref();
    let settings = "sandbox_workspace_write";
    let roots = "writable_roots";
    let profile_roots = config.get("profile").and_then(|profile| {
        let name = profile.get_ref().as_str()?;
        config
            .get("profiles")?
            .get_ref()
            .get(name)?
            .get_ref()
            .get(settings)?
            .get_ref()
            .get(roots)
    });
    let selected = profile_roots
        .or_else(|| config.get(settings)?.get_ref().get(roots))
        .and_then(|value| value.get_ref().as_array());
    selected
        .and_then(|items| {
            items
                .into_iter()
                .map(|item| item.get_ref().as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()
        })
        .unwrap_or_default()
}
