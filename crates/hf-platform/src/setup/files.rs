//! Reading a config file the way Python's `read_text` and `read_bytes` classify failures.
use super::errors::os_error_text;
use hf_application::setup::port::FileRead;
use hf_domain::setup::pystr::utf8_error_text;
use std::{fs, io::ErrorKind};

/// A missing file is `Missing`; every other failure keeps Python's `OSError` text; bytes that are
/// not UTF-8 keep Python's decode error text.
pub fn read_file(path: &str) -> FileRead {
    match fs::read(path) {
        Ok(bytes) => match utf8_error_text(&bytes) {
            Some(message) => FileRead::NotUtf8(message),
            None => FileRead::Text(String::from_utf8_lossy(&bytes).into_owned()),
        },
        Err(error) if error.kind() == ErrorKind::NotFound => FileRead::Missing,
        Err(error) => FileRead::Failed(os_error_text(&error, path)),
    }
}

/// `Path.exists()` of Python 3.11: a missing path, a missing or non-directory parent, a bad
/// descriptor and a symlink loop are "no"; any other failure to look at the path is an error.
pub fn path_exists(path: &str) -> Result<bool, String> {
    use nix::errno::Errno;
    match fs::metadata(path) {
        Ok(_) => Ok(true),
        Err(error) => match error.raw_os_error().map(Errno::from_raw) {
            Some(Errno::ENOENT | Errno::ENOTDIR | Errno::EBADF | Errno::ELOOP) => Ok(false),
            _ => Err(os_error_text(&error, path)),
        },
    }
}

/// `path.read_text() if path.exists() else ""`. A file that vanishes between the two steps is a
/// read error, as `read_text` raising after `exists()` answered yes.
pub fn read_if_exists(path: &str) -> FileRead {
    read_if_exists_with(path, read_file)
}

fn read_if_exists_with(path: &str, read: impl Fn(&str) -> FileRead) -> FileRead {
    match path_exists(path) {
        Err(message) => FileRead::Failed(message),
        Ok(false) => FileRead::Missing,
        Ok(true) => match read(path) {
            FileRead::Missing => {
                let gone = std::io::Error::from_raw_os_error(nix::errno::Errno::ENOENT as i32);
                FileRead::Failed(os_error_text(&gone, path))
            }
            other => other,
        },
    }
}

pub fn is_symlink(path: &str) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("hf-setup-files-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn classifies_missing_text_binary_and_directory() {
        let dir = scratch("classify");
        let text = dir.join("a.json");
        fs::write(&text, "{}").unwrap();
        let binary = dir.join("b.bin");
        fs::write(&binary, [0x61, 0xff]).unwrap();
        let (text, binary) = (text.to_str().unwrap(), binary.to_str().unwrap());
        assert_eq!(read_file(text), FileRead::Text("{}".into()));
        assert!(
            matches!(read_file(binary), FileRead::NotUtf8(message) if message.contains("position 1"))
        );
        assert_eq!(
            read_file(dir.join("none").to_str().unwrap()),
            FileRead::Missing
        );
        assert!(
            matches!(read_file(dir.to_str().unwrap()), FileRead::Failed(message) if message.starts_with("[Errno 21] Is a directory: "))
        );
        let beneath_file = format!("{text}/x");
        assert!(
            matches!(read_file(&beneath_file), FileRead::Failed(message) if message.starts_with("[Errno 20] "))
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_that_vanishes_after_exists_is_a_read_error() {
        let dir = scratch("vanish");
        let file = dir.join("f");
        fs::write(&file, "x").unwrap();
        let path = file.to_str().unwrap();
        let result = read_if_exists_with(path, |_| FileRead::Missing);
        assert!(matches!(result, FileRead::Failed(m) if m.starts_with("[Errno 2] ")));
        assert_eq!(read_if_exists(path), FileRead::Text("x".into()));
        fs::remove_file(&file).unwrap();
        assert_eq!(read_if_exists(path), FileRead::Missing);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn exists_is_false_only_for_python_ignored_errors() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("exists");
        let file = dir.join("f");
        fs::write(&file, "x").unwrap();
        let (file, under) = (file.to_str().unwrap(), format!("{}/f/x", dir.display()));
        assert_eq!(path_exists(file), Ok(true));
        assert_eq!(path_exists(&under), Ok(false));
        assert_eq!(path_exists(dir.join("none").to_str().unwrap()), Ok(false));
        let locked = dir.join("locked");
        fs::create_dir(&locked).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let inside = format!("{}/x", locked.display());
        let result = path_exists(&inside);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        if let Err(message) = result {
            assert!(
                message.starts_with("[Errno 13] Permission denied: "),
                "{message}"
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn detects_symlinks_including_dangling_ones() {
        let dir = scratch("link");
        let link = dir.join("l");
        std::os::unix::fs::symlink(dir.join("nowhere"), &link).unwrap();
        assert!(is_symlink(link.to_str().unwrap()));
        assert!(!is_symlink(dir.to_str().unwrap()));
        fs::remove_dir_all(dir).unwrap();
    }
}
