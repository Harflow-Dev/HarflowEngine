//! Python's `shlex.quote` and `shlex.join`.

fn is_safe(c: char) -> bool {
    c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c)
}

pub fn quote(text: &str) -> String {
    if text.is_empty() {
        "''".to_owned()
    } else if text.chars().all(is_safe) {
        text.to_owned()
    } else {
        ["'", &text.replace('\'', "'\"'\"'"), "'"].concat()
    }
}

pub fn join<S: AsRef<str>>(argv: &[S]) -> String {
    argv.iter()
        .map(|part| quote(part.as_ref()))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn quotes_like_python() {
        assert_eq!(quote(""), "''");
        assert_eq!(quote("/a/b-c_d.e"), "/a/b-c_d.e");
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("it's"), "'it'\"'\"'s'");
        assert_eq!(quote("é"), "'é'");
        assert_eq!(join(&["/a b/server", "--x"]), "'/a b/server' --x");
    }
}
