//! Workflow identifiers from the operating system's random source, in the form of a
//! version 4 UUID rendered as 32 lowercase hexadecimal characters.
use super::operation_id::OsOperationIds;
use hf_application::ctl::state_inspect::OperationIdPort;
use hf_application::workflow::ports::IdSource;

/// An identifier drawn before any state is touched; every `workflow_id` call returns it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DrawnWorkflowId(String);

impl DrawnWorkflowId {
    /// Draws 16 random bytes; `None` when the random source cannot be read.
    pub fn draw() -> Option<Self> {
        Self::from_random_hex(&OsOperationIds.fresh()?)
    }

    /// Sets the version and variant bits of 32 hexadecimal characters.
    pub fn from_random_hex(raw: &str) -> Option<Self> {
        if raw.len() != 32 || !raw.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return None;
        }
        let variant = char::from(raw.as_bytes()[16]).to_digit(16)?;
        let variant = char::from_digit((variant & 0x3) | 0x8, 16)?;
        let mut text = String::with_capacity(32);
        text.push_str(&raw[..12]);
        text.push('4');
        text.push_str(&raw[13..16]);
        text.push(variant);
        text.push_str(&raw[17..]);
        Some(Self(text))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl IdSource for DrawnWorkflowId {
    fn workflow_id(&self) -> String {
        self.0.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::DrawnWorkflowId;

    #[test]
    fn version_and_variant_bits_are_set() {
        let id = DrawnWorkflowId::from_random_hex("00000000000000000000000000000000").unwrap();
        assert_eq!(id.as_str(), "00000000000040008000000000000000");
        let id = DrawnWorkflowId::from_random_hex("ffffffffffffffffffffffffffffffff").unwrap();
        assert_eq!(id.as_str(), "ffffffffffff4fffbfffffffffffffff");
        assert!(DrawnWorkflowId::from_random_hex("xyz").is_none());
    }

    #[test]
    fn a_drawn_id_has_the_uuid4_shape() {
        let id = DrawnWorkflowId::draw().unwrap();
        let text = id.as_str();
        assert_eq!(text.len(), 32);
        assert_eq!(&text[12..13], "4");
        assert!(matches!(&text[16..17], "8" | "9" | "a" | "b"));
    }
}
