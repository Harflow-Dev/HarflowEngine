//! Editing the `mcpServers` object of a JSON config the way Python's desktop and Cursor clients
//! do: other keys keep their values and positions, our entry replaces in place or is appended.
use crate::workflow::json::{Json, JsonObject};

const SERVERS: &str = "mcpServers";

/// `servers_of`: the `mcpServers` object, empty when absent or null; anything else is refused.
pub fn servers_of(config: &JsonObject) -> Result<JsonObject, String> {
    match config.get(SERVERS) {
        None | Some(Json::Null) => Ok(JsonObject::new()),
        Some(Json::Object(servers)) => Ok(servers.clone()),
        Some(_) => {
            Err("existing 'mcpServers' is not a JSON object. Refusing to touch it.".to_owned())
        }
    }
}

/// The entry install writes: the server command and the `PATH` it launches with.
pub fn server_entry(command: &str, path_env: &str) -> Json {
    let env = JsonObject::from_entries(Vec::from([("PATH".to_owned(), Json::text(path_env))]));
    Json::Object(JsonObject::from_entries(Vec::from([
        ("command".to_owned(), Json::text(command)),
        ("env".to_owned(), Json::Object(env)),
    ])))
}

/// `merge_entry`: the whole entry is replaced, so extra keys such as `args` are dropped.
pub fn merge_entry(config: &JsonObject, key: &str, entry: Json) -> Result<JsonObject, String> {
    let mut servers = servers_of(config)?;
    servers.insert(key, entry);
    let mut merged = config.clone();
    merged.insert(SERVERS, Json::Object(servers));
    Ok(merged)
}

/// `config` without `key`, or `None` when there is no such entry to remove.
pub fn without_entry(config: &JsonObject, key: &str) -> Result<Option<JsonObject>, String> {
    let mut servers = servers_of(config)?;
    if servers.remove(key).is_none() {
        return Ok(None);
    }
    let mut updated = config.clone();
    updated.insert(SERVERS, Json::Object(servers));
    Ok(Some(updated))
}

/// `<path>.bak-<stamp>`, then `.1` to `.99` after it; `attempt` 0 is the unsuffixed name.
pub fn backup_candidate(path: &str, stamp: &str, attempt: usize) -> String {
    let suffix = if attempt == 0 {
        String::new()
    } else {
        [".", &attempt.to_string()].concat()
    };
    [path, ".bak-", stamp, &suffix].concat()
}

/// How many names are tried, including the unsuffixed one.
pub const BACKUP_ATTEMPTS: usize = 100;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    fn object(entries: &[(&str, Json)]) -> JsonObject {
        JsonObject::from_entries(
            entries
                .iter()
                .map(|(key, value)| ((*key).to_owned(), value.clone()))
                .collect(),
        )
    }

    fn keys(map: &JsonObject) -> Vec<&str> {
        map.keys().collect()
    }

    #[test]
    fn an_existing_entry_keeps_its_position_and_new_servers_are_appended_last() {
        let servers = object(&[("other", Json::text("x")), ("harflow", Json::text("old"))]);
        let config = object(&[
            ("z", Json::int(1)),
            ("mcpServers", Json::Object(servers)),
            ("name", Json::text("café")),
        ]);
        let merged = merge_entry(&config, "harflow", server_entry("/s", "/p")).unwrap();
        assert_eq!(keys(&merged), ["z", "mcpServers", "name"]);
        let Some(Json::Object(servers)) = merged.get("mcpServers") else {
            panic!("servers")
        };
        assert_eq!(keys(servers), ["other", "harflow"]);
        assert_eq!(servers.get("harflow"), Some(&server_entry("/s", "/p")));
    }

    #[test]
    fn a_missing_or_null_servers_object_is_created_in_place_or_last() {
        let bare = object(&[("a", Json::int(1))]);
        assert_eq!(
            keys(&merge_entry(&bare, "harflow", Json::Null).unwrap()),
            ["a", "mcpServers"]
        );
        let null = object(&[("mcpServers", Json::Null), ("a", Json::int(1))]);
        assert_eq!(
            keys(&merge_entry(&null, "harflow", Json::Null).unwrap()),
            ["mcpServers", "a"]
        );
    }

    #[test]
    fn a_servers_value_that_is_not_an_object_is_refused() {
        let config = object(&[("mcpServers", Json::Array(Vec::new()))]);
        let want = "existing 'mcpServers' is not a JSON object. Refusing to touch it.";
        assert_eq!(
            merge_entry(&config, "harflow", Json::Null),
            Err(want.into())
        );
        assert_eq!(without_entry(&config, "harflow"), Err(want.into()));
    }

    #[test]
    fn removal_drops_only_our_key_and_reports_absence() {
        let servers = object(&[("harflow", Json::Null), ("other", Json::Null)]);
        let config = object(&[("mcpServers", Json::Object(servers)), ("a", Json::Null)]);
        let updated = without_entry(&config, "harflow").unwrap().unwrap();
        let Some(Json::Object(servers)) = updated.get("mcpServers") else {
            panic!("servers")
        };
        assert_eq!(keys(servers), ["other"]);
        assert_eq!(keys(&updated), ["mcpServers", "a"]);
        assert_eq!(without_entry(&updated, "harflow"), Ok(None));
        assert_eq!(without_entry(&JsonObject::new(), "harflow"), Ok(None));
    }

    #[test]
    fn backup_names_count_from_the_bare_stamp() {
        assert_eq!(
            backup_candidate("/a/c.json", "20261213-174418", 0),
            "/a/c.json.bak-20261213-174418"
        );
        assert_eq!(backup_candidate("/a/c.json", "s", 99), "/a/c.json.bak-s.99");
    }
}
