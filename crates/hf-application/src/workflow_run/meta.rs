use crate::workflow::{identity::workflow_identity, ports::DefinitionCodec};
use hf_domain::workflow::{
    json::{Json, JsonObject},
    tree::text,
};

pub struct RunMeta {
    pub workflow_id: Option<String>,
    pub repo_path: String,
    pub name_folded: String,
    pub is_root: bool,
}

pub fn run_meta(codec: &dyn DefinitionCodec, run: &JsonObject) -> RunMeta {
    let workflow_id = run
        .get("definition")
        .and_then(Json::as_object)
        .filter(|def| {
            text(run, "kind") != "builder"
                && (!text(def, "workflow_id").is_empty() || !text(def, "name").is_empty())
        })
        .map(|def| workflow_identity(codec, def));
    RunMeta {
        workflow_id,
        repo_path: text(run, "repo_path").to_string(),
        name_folded: fold_title(text(run, "name")),
        is_root: !run
            .get("parent_link")
            .and_then(Json::as_object)
            .is_some_and(|link| !link.is_empty()),
    }
}

pub fn fold_title(text: &str) -> String {
    text.chars()
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
        .collect()
}
