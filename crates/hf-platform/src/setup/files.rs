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
    fn detects_symlinks_including_dangling_ones() {
        let dir = scratch("link");
        let link = dir.join("l");
        std::os::unix::fs::symlink(dir.join("nowhere"), &link).unwrap();
        assert!(is_symlink(link.to_str().unwrap()));
        assert!(!is_symlink(dir.to_str().unwrap()));
        fs::remove_dir_all(dir).unwrap();
    }
}
