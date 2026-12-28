//! The stored form of a definition: the Python definition document, written with
//! `ensure_ascii=False` spacing, and its read-back under the stored-read bounds.
use hf_application::workflow::ports::StoredDefinition;
use hf_domain::ctl::identity::PRODUCT_VERSION;
use hf_domain::workflow::{
    document::qualify_stored,
    json::{Json, JsonObject},
    refusal::{DocumentCode, DocumentReason, DocumentRefusal},
};
use hf_interfaces::workflow::{
    json_render::{Style, render_object},
    json_text::{ParseError, STORED, parse_with},
};

const PRODUCT: &str = "harflow";
const FORMAT: &str = "harflow.workflow.definition";

fn refusal(name: &str, reason: DocumentReason) -> DocumentRefusal {
    DocumentRefusal {
        name: name.to_string(),
        code: DocumentCode::Incompatible,
        reason,
    }
}

/// The document of a definition, as the bytes stored.
pub fn encode(definition: &JsonObject) -> Vec<u8> {
    let mut document = JsonObject::new();
    document.insert("product", Json::text(PRODUCT));
    document.insert("format", Json::text(FORMAT));
    document.insert("v", Json::int(1));
    document.insert("product_version", Json::text(PRODUCT_VERSION));
    document.insert("definition", Json::Object(definition.clone()));
    render_object(&document, Style::Storage).into_bytes()
}

/// `major.minor` of a stable version, build metadata ignored.
fn line(version: &str) -> Option<(u64, u64)> {
    let core = version.split('+').next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    parts.next()?.parse::<u64>().ok()?;
    parts.next().is_none().then_some((major, minor))
}

fn text_of<'a>(document: &'a JsonObject, key: &str) -> Option<&'a str> {
    document.get(key).and_then(Json::as_str)
}

pub(crate) fn parse_reason(error: ParseError) -> DocumentReason {
    match error {
        ParseError::TooLarge => DocumentReason::TooLarge {
            max_bytes: STORED.max_bytes,
        },
        ParseError::TooDeep => DocumentReason::TooDeep,
        ParseError::IntegerTooLong => DocumentReason::IntegerTooLong {
            digits: hf_domain::workflow::vocab::INT_DIGIT_LIMIT + 1,
        },
        ParseError::LoneSurrogate => {
            DocumentReason::Unreadable("Lone surrogate in the stored document".to_string())
        }
        ParseError::Syntax(at) => {
            DocumentReason::Unreadable(format!("Malformed stored document at byte {at}"))
        }
    }
}

/// The definition inside a stored document; the envelope is checked, the definition is not
/// yet qualified.
pub fn decode(name: &str, bytes: &[u8]) -> Result<StoredDefinition, DocumentRefusal> {
    let fail = |reason| refusal(name, reason);
    let text = std::str::from_utf8(bytes).map_err(|_| {
        fail(DocumentReason::Unreadable(
            "The stored document is not valid UTF-8".to_string(),
        ))
    })?;
    let Json::Object(mut document) = parse_with(text, STORED).map_err(|e| fail(parse_reason(e)))?
    else {
        return Err(fail(DocumentReason::ForeignFormat));
    };
    if text_of(&document, "product") != Some(PRODUCT)
        || text_of(&document, "format") != Some(FORMAT)
    {
        return Err(fail(DocumentReason::ForeignFormat));
    }
    let version_ok = document
        .get("v")
        .and_then(Json::as_int)
        .is_some_and(|number| number.text() == "1");
    if !version_ok {
        return Err(fail(DocumentReason::UnsupportedVersion));
    }
    if text_of(&document, "product_version").and_then(line) != line(PRODUCT_VERSION) {
        return Err(fail(DocumentReason::IncompatibleLine));
    }
    match document.remove("definition") {
        Some(Json::Object(definition)) => Ok(StoredDefinition {
            name: name.to_string(),
            definition,
        }),
        _ => Err(fail(DocumentReason::DefinitionNotObject)),
    }
}

/// Encodes the document of `definition` and proves it reads back under the stored-read
/// bounds and qualification, as `get` and `list` will read it. Returns the bytes to store.
pub fn read_back(name: &str, definition: &JsonObject) -> Result<Vec<u8>, DocumentRefusal> {
    let bytes = encode(definition);
    let stored = decode(name, &bytes)?;
    qualify_stored(&stored.definition, Some(name)).map_err(|reason| refusal(name, reason))?;
    Ok(bytes)
}

/// Whether the document `definition` would be stored as reads back, for validation.
pub fn check_read_back(name: &str, definition: &JsonObject) -> Result<(), DocumentReason> {
    read_back(name, definition)
        .map(|_| ())
        .map_err(|e| e.reason)
}
