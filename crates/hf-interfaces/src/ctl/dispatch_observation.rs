//! Bounded relationship diagnostics; no field here grants adoption or execution authority.
use hf_application::ctl::task_reads::TaskView;
use hf_domain::{ctl::task_projection::verdict_label, process::ProcessIdentity};
use serde_json::{Map, Value, json};

const UNKNOWN: &str = "Dispatch-origin or responding-process identity is unavailable; observer continuity cannot be determined.";

fn identity(value: Option<&ProcessIdentity>) -> Value {
    value.map_or(Value::Null, |identity| json!({"pid": identity.pid(), "start_time": super::read_docs::start_time(identity)}))
}

fn scrub(document: &mut Map<String, Value>) {
    document.remove("adopted_after_restart");
    if let Some(supervision) = document
        .get_mut("supervision")
        .and_then(Value::as_object_mut)
    {
        supervision.remove("dispatch_origin_state");
        supervision.remove("adopted_after_restart");
    }
}

pub(super) fn apply(
    document: &mut Map<String, Value>,
    view: &TaskView,
    parent: &Option<Option<ProcessIdentity>>,
) {
    let Some(observed) = &view.observation else {
        return;
    };
    scrub(document);
    let observer = parent.as_ref().unwrap_or(&observed.responder).as_ref();
    let owner = view.record.owner.as_ref().and_then(|p| p.start.as_ref());
    let mode = match observer {
        Some(observer) if owner == Some(observer) => "owner",
        Some(observer) if observed.origin.as_ref() == Some(observer) => "attached",
        Some(_) if observed.origin.is_some() => "recovered",
        _ => "unknown",
    };
    let note = match mode {
        "owner" => "This responding process owns execution and output capture.",
        "attached" => {
            "This is the dispatching server's normal attachment to a separate execution owner."
        }
        "recovered" => {
            "This responding process reads a task dispatched by another server; this does not imply owner loss or replacement."
        }
        _ => UNKNOWN,
    };
    document.insert("dispatch_origin".into(), identity(observed.origin.as_ref()));
    document.insert(
        "responding_server".into(),
        identity(observed.responder.as_ref()),
    );
    document.insert("observation_mode".into(), json!(mode));
    document.insert("observation_note".into(), json!(note));
    document.insert(
        "recovered".into(),
        json!(!["owner", "attached"].contains(&mode)),
    );
    if let Some(state) = observed.origin_state {
        let supervision = document.entry("supervision").or_insert_with(|| json!({}));
        if let Some(supervision) = supervision.as_object_mut() {
            supervision.insert(
                "dispatch_origin_state".into(),
                json!(verdict_label(
                    if observer.is_some() && observer == observed.origin.as_ref() {
                        hf_domain::ctl::caller::IdentityVerdict::Alive
                    } else {
                        state
                    }
                )),
            );
        }
    }
    // Parent availability remains the existing explicit representation.
    if matches!(parent, Some(None)) {
        document.insert(
            "observation_note".into(),
            json!(super::read_docs::OBSERVER_NOTE),
        );
    }
}

fn size(document: &Map<String, Value>) -> usize {
    super::bound::python_size(&Value::Object(document.clone()))
}

fn install(
    document: &mut Map<String, Value>,
    candidate: Map<String, Value>,
    original: usize,
    spare: &mut usize,
) -> bool {
    let bytes = size(&candidate);
    let extra = bytes.saturating_sub(original);
    if bytes > super::bound::HEADER_BYTES || extra > *spare {
        return false;
    }
    *spare -= extra;
    *document = candidate;
    true
}

/// Enrich only after membership selection. Optional diagnostics never turn an admitted
/// header into direct lookup or change the page's history/count completeness.
pub(super) fn header(document: &mut Map<String, Value>, view: &TaskView, spare: &mut usize) {
    if view.observation.is_none() {
        return;
    }
    let original = size(document);
    scrub(document);
    let mut candidate = document.clone();
    apply(&mut candidate, view, &None);
    if install(document, candidate, original, spare) {
        return;
    }
    for key in ["dispatch_origin", "responding_server", "observation_note"] {
        document.remove(key);
    }
    let mut neutral = document.clone();
    neutral.insert("observation_mode".into(), json!("unknown"));
    neutral.insert("recovered".into(), json!(true));
    // A tight legacy header may omit the optional pair. Its original shape and any
    // already-present neutral keys remain unchanged when the pair cannot fit.
    install(document, neutral, original, spare);
}
