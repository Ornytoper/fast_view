use std::path::Path;

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FileKind {
    Directory,
    Text,
    Image,
    Pdf,
    Audio,
    Video,
    Archive,
    Office,
    Binary,
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Classification {
    pub kind: FileKind,
    pub mime: String,
    pub binary: bool,
}

const OFFICE_EXTS: &[&str] = &[
    "doc", "docx", "odt", "rtf", "xls", "xlsx", "ods", "ppt", "pptx", "odp",
];
const ARCHIVE_EXTS: &[&str] = &["zip", "tar", "gz", "tgz", "bz2", "xz", "7z", "rar", "zst"];
const IMAGE_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "svg", "avif", "tif", "tiff", "ico",
];
const AUDIO_EXTS: &[&str] = &["mp3", "ogg", "oga", "wav", "flac", "m4a", "opus", "aac"];
const VIDEO_EXTS: &[&str] = &["mp4", "webm", "mkv", "mov", "avi", "m4v"];

pub fn extension(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
}

fn looks_like_utf16(head: &[u8]) -> bool {
    if head.len() < 4 {
        return false;
    }
    let pairs = head.len() / 2;
    let even_zeros = head.iter().step_by(2).filter(|b| **b == 0).count();
    let odd_zeros = head.iter().skip(1).step_by(2).filter(|b| **b == 0).count();
    even_zeros * 10 > pairs * 6 || odd_zeros * 10 > pairs * 6
}

pub fn is_probably_text(head: &[u8]) -> bool {
    if head.is_empty() {
        return true;
    }
    if head.starts_with(&[0xEF, 0xBB, 0xBF])
        || head.starts_with(&[0xFF, 0xFE])
        || head.starts_with(&[0xFE, 0xFF])
    {
        return true;
    }
    if looks_like_utf16(head) {
        return true;
    }
    if head.contains(&0) {
        return false;
    }
    let mut controls = 0usize;
    for &b in head {
        if b < 0x09 || (0x0e..0x20).contains(&b) || b == 0x7f {
            controls += 1;
        }
    }
    (controls as f64 / head.len() as f64) < 0.05
}

pub fn mime_for_path(path: &Path) -> String {
    mime_guess::from_path(path)
        .first_or_octet_stream()
        .essence_str()
        .to_string()
}

pub fn detect_mime(path: &Path, head: &[u8]) -> String {
    if let Some(kind) = infer::get(head) {
        return kind.mime_type().to_string();
    }
    mime_for_path(path)
}

pub fn classify(path: &Path, head: &[u8], is_dir: bool) -> Classification {
    let mime = detect_mime(path, head);
    let ext = extension(path).unwrap_or_default();
    let binary = !is_probably_text(head);

    let kind = if is_dir {
        FileKind::Directory
    } else if OFFICE_EXTS.contains(&ext.as_str()) {
        FileKind::Office
    } else if ARCHIVE_EXTS.contains(&ext.as_str()) {
        FileKind::Archive
    } else if IMAGE_EXTS.contains(&ext.as_str()) || mime.starts_with("image/") {
        FileKind::Image
    } else if mime == "application/pdf" || ext == "pdf" {
        FileKind::Pdf
    } else if AUDIO_EXTS.contains(&ext.as_str()) || mime.starts_with("audio/") {
        FileKind::Audio
    } else if VIDEO_EXTS.contains(&ext.as_str()) || mime.starts_with("video/") {
        FileKind::Video
    } else if mime.starts_with("text/") || is_probably_text(head) {
        FileKind::Text
    } else if binary || mime == "application/octet-stream" {
        FileKind::Binary
    } else {
        FileKind::Unknown
    };

    Classification { kind, mime, binary }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn empty_file_is_text() {
        assert!(is_probably_text(&[]));
    }

    #[test]
    fn elf_is_binary() {
        let head = b"\x7fELF\x02\x01\x01\x00";
        assert!(!is_probably_text(head));
        let c = classify(Path::new("/bin/true"), head, false);
        assert_eq!(c.kind, FileKind::Binary);
        assert!(c.binary);
    }

    #[test]
    fn utf16_bom_is_text() {
        assert!(is_probably_text(&[0xFF, 0xFE, b'h', 0, b'i', 0]));
    }

    #[test]
    fn markdown_is_text() {
        let c = classify(Path::new("readme.md"), b"# hello\n", false);
        assert_eq!(c.kind, FileKind::Text);
    }

    #[test]
    fn png_is_image() {
        let head = b"\x89PNG\r\n\x1a\n";
        let c = classify(Path::new("pixel.png"), head, false);
        assert_eq!(c.kind, FileKind::Image);
    }
}
