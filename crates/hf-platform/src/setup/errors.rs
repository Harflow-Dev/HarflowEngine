//! Python's text of an `OSError`, so error rows read the same as before.
use hf_domain::ctl::text::py_repr;

/// `str(OSError)` with `filename` already rendered as Python shows it.
pub fn os_error_with(error: &std::io::Error, filename: &str) -> String {
    let Some(number) = error.raw_os_error() else {
        return error.to_string();
    };
    let full = error.to_string();
    let suffix = format!(" (os error {number})");
    let description = full.strip_suffix(&suffix).unwrap_or(&full);
    format!("[Errno {number}] {description}: {filename}")
}

/// `str(OSError)` for a `str` path: `[Errno N] description: 'path'`.
pub fn os_error_text(error: &std::io::Error, path: &str) -> String {
    os_error_with(error, &py_repr(path))
}

/// `str(OSError)` for a `pathlib.Path`, which Python shows as `PosixPath('...')`.
pub fn os_error_text_for_path(error: &std::io::Error, path: &str) -> String {
    os_error_with(error, &format!("PosixPath({})", py_repr(path)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_like_python() {
        let error = std::io::Error::from_raw_os_error(2);
        assert_eq!(
            os_error_text(&error, "/a b"),
            "[Errno 2] No such file or directory: '/a b'"
        );
        assert_eq!(
            os_error_text_for_path(&error, "/a"),
            "[Errno 2] No such file or directory: PosixPath('/a')"
        );
        let custom = std::io::Error::other("boom");
        assert_eq!(os_error_text(&custom, "/x"), "boom");
    }
}
