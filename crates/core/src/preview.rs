use std::{
    fs::{self, File},
    io::{self, Read},
    path::Path,
};

use encoding_rs::Encoding;
use serde::Serialize;

pub const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextPreview {
    pub text: String,
    pub encoding: String,
    pub truncated: bool,
    pub size: u64,
}

pub fn read_head(path: &Path, n: usize) -> io::Result<Vec<u8>> {
    let mut buf = vec![0u8; n];
    let mut file = File::open(path)?;
    let read = file.read(&mut buf)?;
    buf.truncate(read);
    Ok(buf)
}

pub fn read_text_preview(path: &Path, max_bytes: usize) -> io::Result<TextPreview> {
    let size = fs::metadata(path)?.len();
    let mut file = File::open(path)?;

    let mut bytes = Vec::with_capacity(max_bytes.min(size as usize) + 1);
    file.by_ref()
        .take(max_bytes as u64 + 1)
        .read_to_end(&mut bytes)?;

    let truncated = bytes.len() > max_bytes || size > max_bytes as u64;
    bytes.truncate(max_bytes);

    let mut detector = chardetng::EncodingDetector::new();
    detector.feed(&bytes, !truncated);
    let encoding: &'static Encoding = detector.guess(None, !truncated);
    let (text, _, _) = encoding.decode(&bytes);

    Ok(TextPreview {
        text: text.into_owned(),
        encoding: encoding.name().to_string(),
        truncated,
        size,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncates_large_files() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("big.txt");
        std::fs::write(&path, "a".repeat(100)).unwrap();

        let preview = read_text_preview(&path, 10).unwrap();
        assert!(preview.truncated);
        assert_eq!(preview.text.chars().count(), 10);
    }

    #[test]
    fn decodes_cp1251() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("cp1251.txt");
        let (bytes, _, _) = encoding_rs::WINDOWS_1251.encode("Привет");
        std::fs::write(&path, &bytes).unwrap();

        let preview = read_text_preview(&path, 1024).unwrap();
        assert_eq!(preview.text, "Привет");
    }
}
