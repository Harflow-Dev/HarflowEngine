//! Strict line decoding before record normalization.
use super::{Decoder, Outcome, background, diagnostics, inventory, json, normalize, stop};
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
