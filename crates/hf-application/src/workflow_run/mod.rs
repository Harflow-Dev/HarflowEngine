//! Planning over pinned workflow definitions.
mod collect;
mod owner_candidate;
pub mod owner_contracts;
pub mod ports;
pub mod preview;
mod tree_json;

use hf_domain::workflow::json::{Json, JsonObject};

fn object<const N: usize>(fields: [(&str, Json); N]) -> JsonObject {
    JsonObject::from_entries(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}

fn network_json(network: Option<bool>) -> Json {
    network.map_or(Json::Null, Json::Bool)
}
