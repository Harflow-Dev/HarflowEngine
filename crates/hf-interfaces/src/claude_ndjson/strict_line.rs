//! Strict line decoding before record normalization.
use super::{
    Decoder, Outcome, background, diagnostics, inert_metadata, inventory, json, normalize, stop,
};
use hf_domain::backend::BackendError;
impl Decoder {
    pub(super) fn decode_line(&self) -> Result<Outcome, BackendError> {
        json::parse(&self.pending, self.limits).and_then(|v| {
            if self.production
                && self.background_session.is_none()
                && let Some((diagnostic, session)) = diagnostics::root_quota_error(&v, self.limits)?
            {
                return Ok(Outcome::QuotaError {
                    diagnostic,
                    session,
                });
            }
            if self.production
                && self.background_session.is_none()
                && (inert_metadata::task_summary(&v, self.limits)?
                    || inert_metadata::thinking_tokens(&v, self.limits)?
                    || inert_metadata::signed_thinking(&v, self.limits)?
                    || super::permission_frame::tool_id(&v, self.limits)?.is_some())
            {
                let session = v["session_id"].as_str().ok_or(BackendError::Shape)?;
                if session.len().saturating_add(self.attempt.as_str().len())
                    > self.limits.max_event_bytes
                {
                    return Err(BackendError::Budget);
                }
                return Ok(Outcome::Event(vec![hf_domain::backend::BackendRecord {
                    cli_session: session.into(),
                    attempt: self.attempt.clone(),
                    parent: None,
                    kind: hf_domain::backend::RecordKind::Metadata,
                }]));
            }
            if self.background_session.is_some()
                && let Some(request) = stop::response(&v, self.limits)?
            {
                let body = self.pending.strip_suffix(b"\r").unwrap_or(&self.pending);
                if body.contains(&b'\r') {
                    return Err(BackendError::Shape);
                }
                return Ok(Outcome::StopResponse(request));
            }
            if let Some(session) = &self.background_session
                && stop::thinking(&v, session, self.limits)?
            {
                return Ok(Outcome::BackgroundInventory);
            }
            if let Some(session) = &self.background_session
                && inventory::classify(&v, session, self.limits)?
            {
                let body = self.pending.strip_suffix(b"\r").unwrap_or(&self.pending);
                if body.contains(&b'\r') {
                    return Err(BackendError::Shape);
                }
                return Ok(Outcome::BackgroundInventory);
            }
            if let Some(session) = &self.background_session
                && let Some(frame) =
                    background::classify_background_value(&v, session, self.limits)?
            {
                let body = self.pending.strip_suffix(b"\r").unwrap_or(&self.pending);
                if body.contains(&b'\r') {
                    return Err(BackendError::Shape);
                }
                return Ok(Outcome::Background(frame));
            }
            normalize::records(
                &v,
                &self.attempt,
                self.limits,
                if self.production {
                    normalize::Mode::Production
                } else {
                    normalize::Mode::Fixture
                },
            )
            .map(Outcome::Event)
        })
    }
}
