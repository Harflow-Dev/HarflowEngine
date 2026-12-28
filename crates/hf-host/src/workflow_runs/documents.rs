//! Stored workflow run envelopes and bounded read-back.
use crate::workflow_catalog::parse_reason;
use hf_domain::{
    ctl::identity::PRODUCT_VERSION,
    workflow::json::{Json, JsonObject},
    workflow_run::qualify::{MAX_DEPTH, qualify_run, qualify_value},
};
use hf_interfaces::{
    workflow::{
        json_render::{Style, render_object},
        json_text::{Limits, ParseError, STORED, parse_with},
        reason_message,
    },
    workflow_run::reason_text,
};

const PRODUCT: &str = "harflow";
const FORMAT: &str = "harflow.workflow.run";
const LIMITS: Limits = Limits {
    max_bytes: STORED.max_bytes,
    max_depth: MAX_DEPTH,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunCode {
    Incompatible,
    Unavailable,
}

impl RunCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Incompatible => "workflow_run_incompatible",
            Self::Unavailable => "workflow_run_unavailable",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunRefusal {
    pub run_id: String,
    pub code: RunCode,
    pub message: String,
}

fn refusal(run_id: &str, code: RunCode, message: impl Into<String>) -> RunRefusal {
    RunRefusal {
        run_id: run_id.to_string(),
        code,
        message: message.into(),
    }
}

fn too_large(run_id: &str) -> RunRefusal {
    refusal(
        run_id,
        RunCode::Unavailable,
        "JSON exceeds bounded read budget",
    )
}

fn incompatible(run_id: &str, message: impl Into<String>) -> RunRefusal {
    refusal(run_id, RunCode::Incompatible, message)
}

fn qualify(run: &JsonObject, run_id: &str) -> Result<(), RunRefusal> {
    qualify_run(run, run_id).map_err(|reason| incompatible(run_id, reason_text::render(&reason)))
}

fn component(text: &str) -> bool {
    !text.is_empty()
        && text.bytes().all(|b| b.is_ascii_digit())
        && (text.len() == 1 || !text.starts_with('0'))
}

fn line(version: Option<&str>) -> Result<(i32, i32), &'static str> {
    let version = version
        .filter(|v| v.chars().count() <= 256)
        .ok_or("Malformed product version")?;
    let malformed = "Malformed product version; prereleases are unsupported";
    let (numbers, metadata) = version
        .split_once('+')
        .map_or((version, None), |(n, m)| (n, Some(m)));
    if metadata.is_some_and(|m| {
        m.split('.').any(|part| {
            part.is_empty() || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    }) {
        return Err(malformed);
    }
    let mut parts = numbers.split('.');
    let (Some(major), Some(minor), Some(patch), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(malformed);
    };
    if ![major, minor, patch].into_iter().all(component) {
        return Err(malformed);
    }
    let parse = |part: &str| {
        part.parse::<i32>()
            .map_err(|_| "Product version component exceeds 2147483647")
    };
    let line = (parse(major)?, parse(minor)?);
    parse(patch)?;
    Ok(line)
}

pub fn decode(run_id: &str, bytes: &[u8]) -> Result<JsonObject, RunRefusal> {
    if bytes.len() > LIMITS.max_bytes {
        return Err(too_large(run_id));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| incompatible(run_id, "The stored document is not valid UTF-8"))?;
    let document = parse_with(text, LIMITS).map_err(|error| match error {
        ParseError::TooLarge => too_large(run_id),
        ParseError::TooDeep => incompatible(run_id, "Workflow run document exceeds JSON depth 80"),
        other => incompatible(run_id, reason_message(&parse_reason(other))),
    })?;
    let foreign = "Missing or foreign workflow run product/format";
    let Json::Object(mut document) = document else {
        return Err(incompatible(run_id, foreign));
    };
    let read = |key| document.get(key).and_then(Json::as_str);
    if read("product") != Some(PRODUCT) || read("format") != Some(FORMAT) {
        return Err(incompatible(run_id, foreign));
    }
    if !document
        .get("v")
        .and_then(Json::as_int)
        .is_some_and(|n| n.digits() == "1" && !n.is_negative())
    {
        return Err(incompatible(
            run_id,
            "Unsupported workflow run document version",
        ));
    }
    let source = line(read("product_version")).map_err(|reason| incompatible(run_id, reason))?;
    let target = line(Some(PRODUCT_VERSION)).map_err(|reason| incompatible(run_id, reason))?;
    if source > target || (source != target && source != (0, 0)) {
        return Err(incompatible(
            run_id,
            "Incompatible workflow run product major/minor line",
        ));
    }
    let payload = document.remove("run").unwrap_or(Json::Null);
    qualify_value(&payload, run_id)
        .map_err(|reason| incompatible(run_id, reason_text::render(&reason)))?;
    if let Json::Object(run) = payload {
        Ok(run)
    } else {
        Err(incompatible(run_id, "Workflow run core must be an object"))
    }
}

pub fn encode(run_id: &str, run: &JsonObject) -> Result<Vec<u8>, RunRefusal> {
    qualify(run, run_id)?;
    let mut document = JsonObject::new();
    document.insert("product", Json::text(PRODUCT));
    document.insert("format", Json::text(FORMAT));
    document.insert("v", Json::int(1));
    document.insert("product_version", Json::text(PRODUCT_VERSION));
    document.insert("run", Json::Object(run.clone()));
    let bytes = render_object(&document, Style::Storage).into_bytes();
    decode(run_id, &bytes)?;
    Ok(bytes)
}
