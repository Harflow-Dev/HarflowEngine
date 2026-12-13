//! The state-root override check that runs before any setup action.

pub const ENV: &str = "HARFLOW_STATE_ROOT";
pub const INVALID: &str = "Invalid state root: HARFLOW_STATE_ROOT must be a nonempty absolute path without NUL characters";

/// `value` is the override when the variable is present, even when empty. Nothing is created or read.
pub fn check_override(value: &str) -> Result<(), &'static str> {
    if value.is_empty() || value.contains('\0') || !value.starts_with('/') {
        return Err(INVALID);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn accepts_only_nonempty_absolute_paths() {
        assert!(check_override("/tmp/x").is_ok());
        assert_eq!(check_override(""), Err(INVALID));
        assert_eq!(check_override("rel"), Err(INVALID));
        assert_eq!(check_override("a\0b"), Err(INVALID));
    }
}
