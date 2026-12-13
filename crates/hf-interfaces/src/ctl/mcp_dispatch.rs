//! Runs `mcp-allowlist`: a read answers from the harness configuration; an edit passes the
//! mutation gate and is refused.
use super::{
    cli::McpAllowlistArgs,
    dispatch::{CtlServices, Outcome},
    read_dispatch,
    read_errors::ErrorDoc,
    render,
};
use hf_application::mcp_allowlist::{edit::refuse_edit, read::read};
use hf_domain::{ctl::identity::CTL_FORMAT, mcp_allowlist::Allowlist};
use serde_json::json;

fn document(answer: &Allowlist) -> serde_json::Value {
    json!({"result": {
        "backend": answer.backend,
        "supported": answer.supported,
        "config_path": answer.config_path,
        "entries": answer.entries,
        "detail": answer.detail,
    }})
}

pub(super) fn run(services: &dyn CtlServices, args: &McpAllowlistArgs) -> Outcome {
    let Some(port) = services.allowlist_port() else {
        let doc = ErrorDoc::new(
            "allowlist_error",
            "Global MCP approval rules are unavailable on this platform.",
        );
        return read_dispatch::failure(args.json, &doc);
    };
    if args.edit.is_some() {
        let refusal = refuse_edit(port);
        let doc = ErrorDoc::new(refusal.code(), refusal.message());
        return read_dispatch::failure(args.json, &doc);
    }
    match read(port, args.backend) {
        Ok(answer) if args.json => Outcome {
            stdout: render::line(&render::stamp(CTL_FORMAT, document(&answer))),
            ..Outcome::default()
        },
        Ok(answer) => Outcome {
            stdout: format!("{}\n", answer.detail),
            ..Outcome::default()
        },
        Err(error) => read_dispatch::failure(args.json, &ErrorDoc::new("allowlist_error", error.0)),
    }
}
