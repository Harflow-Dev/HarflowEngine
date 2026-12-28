//! Production task codecs, separate from the HFOP fixture invitation.
mod environment;
mod event_bounds;
mod events;
mod initial_message;
pub use events::{NormalizedEvent, backend_events, codex_events};
pub use initial_message::initial_user_message;
mod protocol;
mod protocol_finish;
mod protocol_refusal;
pub use environment::{decode_environment, encode_environment};
pub use protocol::{
    decode_started, decode_writer_ack, decode_writer_command, encode_started, encode_writer_ack,
    encode_writer_command,
};
pub use protocol_refusal::{decode_not_started, encode_not_started};
mod launch_validator;
mod metadata;
pub use launch_validator::{CanonicalLaunchValidator, LaunchValidator};
pub use metadata::{
    InitialLaunchMetadata, decode_metadata, encode_metadata, intent_payload, preflight_projections,
};
/// Exactly the canonical Python encode_live_message JSONL representation.
pub fn encode_live_message(
    prompt: &str,
) -> Result<Vec<u8>, hf_application::task_runtime::InvalidIntent> {
    if prompt.len() > 4 * 1024 * 1024 {
        return Err(hf_application::task_runtime::InvalidIntent);
    }
    let text =
        serde_json::to_string(prompt).map_err(|_| hf_application::task_runtime::InvalidIntent)?;
    Ok(format!("{{\"type\": \"user\", \"message\": {{\"role\": \"user\", \"content\": [{{\"type\": \"text\", \"text\": {text}}}]}}}}\n").into_bytes())
}

mod chunks;
pub use chunks::{BlobChunk, BlobTransfer, CHUNK_BYTES, FRAME_BYTES, decode_chunk, encode_chunk};

mod summary;
mod terminal;
pub use summary::{
    CanonicalTerminalSummaryProjection, successful_result_summary, terminal_projection_with_summary,
};
pub use terminal::{
    CanonicalTerminalProjection, task_finished, task_finished_observed, terminal_projection,
    terminal_projection_with_intent,
};

mod projection;
pub use projection::{spawn_projection, spawn_projection_for};
mod metadata_launch;
pub use metadata_launch::LaunchMetadata;
mod projection_launch;
pub use projection_launch::{
    LaunchProjection, UNCONTROLLED_NETWORK_NOTICE, enforcement_projection,
};

mod idle_wire;
mod invitation;
pub use idle_wire::{decode_idle_reply, encode_idle_reply};
mod fixture_idle;
pub use fixture_idle::{
    FixtureIdleLaunchValidator, decode_fixture_idle_invitation, encode_fixture_idle_invitation,
    fixture_idle_configuration,
};
pub use invitation::{decode_invitation, encode_invitation};

mod control;
pub use control::{cancel_response, decode_control, encode_control};

mod writer;
pub use writer::{
    WRITER_PAYLOAD_BYTES, decode_writer_bootstrap, decode_writer_ready, encode_writer_bootstrap,
    encode_writer_ready,
};

mod selective_stop;
pub use selective_stop::encode_stop_task;

mod launch_config;
pub use launch_config::{DeclaredLaunch, declared_configuration, decode_declared_configuration};
mod declaration;
pub use declaration::{
    DecodedInvitation, INCIDENTAL_IDLE_MILLIS, configuration_digest, declaration_configuration,
    declaration_configuration_digest, decode_production_invitation,
    decode_production_invitation_with, encode_declared_invitation, encode_declared_launch,
};

mod writer_prepared;
pub use writer_prepared::{
    decode_writer_bootstrap_prepared, decode_writer_bootstrap_prepared_with,
    encode_writer_bootstrap_prepared, encode_writer_bootstrap_prepared_with,
};

mod quota;
pub use quota::{
    CanonicalQuotaTerminalProjection, CapturedQuotaDiagnostic, QuotaSettlementFacts,
    STDERR_LINE_LIMIT, quota_terminal_status, terminal_projection_with_quota,
};

mod denial_projection;
mod denial_validator;
mod result_denials;
pub use denial_projection::{task_finished_with_denials, terminal_projection_with_denials};
pub use denial_validator::CanonicalTerminalDenialProjection;
pub use result_denials::{ResultDenialReport, accepted_init_version};
mod turn_cap;
pub use turn_cap::{
    CanonicalTurnCapTerminalProjection, CapturedTurnCap, TurnCapSettlementFacts, root_turn_cap,
    terminal_projection_with_turn_cap, turn_cap_terminal_status,
};

mod session_projection;
pub use session_projection::CanonicalSessionProjection;
