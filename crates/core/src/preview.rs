use std::{
    fs::{self, File},
    io::{self, Read},
    path::Path,
};

use encoding_rs::Encoding;
use serde::Serialize;

pub const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_HEX_BYTES: usize = 32 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextPreview {
    pub text: String,
    pub encoding: String,
    pub truncated: bool,
    pub size: u64,
    /// Пометка для интерфейса (например, «текст извлечён без форматирования»).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl TextPreview {
    pub fn new(text: String, encoding: String, truncated: bool, size: u64) -> Self {
        Self {
            text,
            encoding,
            truncated,
            size,
            note: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HexPreview {
    pub lines: String,
    pub truncated: bool,
    pub size: u64,
    pub bytes_read: u64,
}

pub fn read_head(path: &Path, n: usize) -> io::Result<Vec<u8>> {
    let mut buf = vec![0u8; n];
    let mut file = File::open(path)?;
    let read = file.read(&mut buf)?;
    buf.truncate(read);
    Ok(buf)
}

pub fn read_text_preview(path: &Path, max_bytes: usize) -> io::Result<TextPreview> {
    read_text_preview_with_head(path, max_bytes, &[])
}

/// То же, что `read_text_preview`, но первые байты файла уже прочитаны
/// (`head` от классификатора). Это избавляет от второго открытия файла:
/// продолжаем читать с того места, где закончилась голова.
pub fn read_text_preview_with_head(
    path: &Path,
    max_bytes: usize,
    head: &[u8],
) -> io::Result<TextPreview> {
    let size = fs::metadata(path)?.len();

    // Если голова уже покрывает весь нужный объём — файл открывать не нужно.
    if head.len() >= max_bytes.min(size as usize) {
        let truncated = size > max_bytes as u64;
        let bytes = &head[..max_bytes.min(head.len())];
        return Ok(decode_preview(bytes, truncated, size));
    }

    let mut file = File::open(path)?;
    let mut bytes = Vec::with_capacity(max_bytes.min(size as usize) + 1);
    bytes.extend_from_slice(head);
    file.by_ref()
        .take(max_bytes as u64 + 1 - head.len() as u64)
        .read_to_end(&mut bytes)?;

    let truncated = bytes.len() > max_bytes || size > max_bytes as u64;
    bytes.truncate(max_bytes);

    Ok(decode_preview(&bytes, truncated, size))
}

fn decode_preview(bytes: &[u8], truncated: bool, size: u64) -> TextPreview {
    let mut detector = chardetng::EncodingDetector::new();
    detector.feed(bytes, !truncated);
    let encoding: &'static Encoding = detector.guess(None, !truncated);
    let (text, _, _) = encoding.decode(bytes);

    TextPreview {
        text: text.into_owned(),
        encoding: encoding.name().to_string(),
        truncated,
        size,
        note: None,
    }
}

pub fn read_hex_preview(path: &Path, max_bytes: usize) -> io::Result<HexPreview> {
    let size = fs::metadata(path)?.len();
    let mut file = File::open(path)?;

    let mut bytes = Vec::with_capacity(max_bytes.min(size as usize));
    file.by_ref()
        .take(max_bytes as u64)
        .read_to_end(&mut bytes)?;

    Ok(HexPreview {
        lines: format_hex(&bytes),
        truncated: size > bytes.len() as u64,
        size,
        bytes_read: bytes.len() as u64,
    })
}

/// Классический hex-дамп: смещение, 16 байт в hex и ASCII-колонка.
pub fn format_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;

    let mut out = String::with_capacity(bytes.len() / 16 * 80 + 80);
    for (line, chunk) in bytes.chunks(16).enumerate() {
        let _ = write!(out, "{:08x}  ", line * 16);
        for index in 0..16 {
            match chunk.get(index) {
                Some(byte) => {
                    let _ = write!(out, "{byte:02x} ");
                }
                None => out.push_str("   "),
            }
            if index == 7 {
                out.push(' ');
            }
        }
        out.push_str(" |");
        for &byte in chunk {
            out.push(if (0x20..0x7f).contains(&byte) {
                byte as char
            } else {
                '.'
            });
        }
        out.push_str("|\n");
    }
    out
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

    #[test]
    fn formats_hex_dump() {
        let dump = format_hex(b"ELF\x7f\x00");
        assert_eq!(
            dump,
            "00000000  45 4c 46 7f 00                                    |ELF..|\n"
        );
    }

    #[test]
    fn hex_full_line_has_ascii_column() {
        let dump = format_hex(b"0123456789abcdef");
        assert!(dump.contains("30 31 32 33 34 35 36 37  38 39 61 62 63 64 65 66"));
        assert!(dump.ends_with("|0123456789abcdef|\n"));
    }

    #[test]
    fn hex_preview_truncates() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("blob.bin");
        std::fs::write(&path, vec![0u8; 100]).unwrap();

        let preview = read_hex_preview(&path, 32).unwrap();
        assert!(preview.truncated);
        assert_eq!(preview.bytes_read, 32);
        assert_eq!(preview.size, 100);
        assert_eq!(preview.lines.lines().count(), 2);
    }
}
