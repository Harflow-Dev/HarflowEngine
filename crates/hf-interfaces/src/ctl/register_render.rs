//! The documents of `register-artifact`, written as Python's `json.dumps` writes them:
//! insertion order, `ensure_ascii`, default separators in the envelope line and `indent=2`
//! for the plain result.
use super::py_float;
use hf_domain::ctl::{
    history::ArtifactItem,
    identity::{CTL_FORMAT, PRODUCT, PRODUCT_VERSION, WIRE_VERSION},
};
use serde_json::Value;

fn string(text: &str) -> String {
    py_float::line(&Value::String(text.to_owned()))
        .trim_end_matches('\n')
        .to_owned()
}

/// A field whose value is already JSON text.
type Field = (&'static str, Node);

enum Node {
    Text(String),
    Object(Vec<Field>),
}

fn object_text(fields: &[Field], indent: Option<usize>, level: usize) -> String {
    let (open, between, close, colon) = match indent {
        Some(width) => {
            let inner = " ".repeat(width * (level + 1));
            (
                format!("{{\n{inner}"),
                format!(",\n{inner}"),
                format!("\n{}}}", " ".repeat(width * level)),
                ": ",
            )
        }
        None => ("{".to_owned(), ", ".to_owned(), "}".to_owned(), ": "),
    };
    let body: Vec<String> = fields
        .iter()
        .map(|(key, node)| {
            let value = match node {
                Node::Text(text) => text.clone(),
                Node::Object(inner) => object_text(inner, indent, level + 1),
            };
            format!("{}{colon}{value}", string(key))
        })
        .collect();
    format!("{open}{}{close}", body.join(&between))
}

fn item(task: &str, item: &ArtifactItem) -> Vec<Field> {
    let number = |value: String| Node::Text(value);
    vec![
        ("artifact_id", Node::Text(string(&item.artifact_id))),
        ("task_id", Node::Text(string(task))),
        ("path", Node::Text(string(&item.path))),
        ("kind", Node::Text(string(&item.kind))),
        ("note", Node::Text(string(&item.note))),
        ("registered_at", Node::Text(string(&item.registered_at))),
        (
            "provenance",
            Node::Object(vec![
                ("method", Node::Text(string(&item.method))),
                ("task_id", Node::Text(string(task))),
            ]),
        ),
        (
            "registered_observation",
            Node::Object(vec![
                ("device", number(item.registered.device.to_string())),
                ("inode", number(item.registered.inode.to_string())),
                ("size", number(item.registered.size.to_string())),
                ("mtime_ns", number(item.registered.mtime_ns.to_string())),
            ]),
        ),
    ]
}

/// The envelope fields after the payload, as `wire_contracts.envelope` appends them.
fn stamped(mut fields: Vec<Field>) -> Vec<Field> {
    fields.push(("product", Node::Text(string(PRODUCT))));
    fields.push(("format", Node::Text(string(CTL_FORMAT))));
    fields.push(("product_version", Node::Text(string(PRODUCT_VERSION))));
    fields
}

fn versioned(key: &'static str, node: Node) -> Vec<Field> {
    vec![("v", Node::Text(WIRE_VERSION.to_string())), (key, node)]
}

/// `json.dumps(item, indent=2)`.
pub(super) fn plain(task: &str, registered: &ArtifactItem) -> String {
    format!("{}\n", object_text(&item(task, registered), Some(2), 0))
}

/// The one-line `--json` document of a registered item.
pub(super) fn success_line(task: &str, registered: &ArtifactItem) -> String {
    let fields = stamped(versioned("result", Node::Object(item(task, registered))));
    format!("{}\n", object_text(&fields, None, 0))
}

/// The one-line `--json` document of a refusal.
pub(super) fn error_line(code: &str, message: &str) -> String {
    let error = Node::Object(vec![
        ("code", Node::Text(string(code))),
        ("message", Node::Text(string(message))),
    ]);
    let fields = stamped(versioned("error", error));
    format!("{}\n", object_text(&fields, None, 0))
}
