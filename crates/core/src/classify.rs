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
    Table,
    Office,
    Html,
    Font,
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
    "doc", "docx", "docm", "dotx", "dotm", "odt", "ott", "rtf", "ppt", "pptx", "odp",
];
const TABLE_EXTS: &[&str] = &["csv", "tsv", "xlsx", "xls", "ods"];
const HTML_EXTS: &[&str] = &["html", "htm"];
const FONT_EXTS: &[&str] = &["ttf", "otf", "woff", "woff2"];
const ARCHIVE_EXTS: &[&str] = &[
    "zip", "tar", "gz", "tgz", "bz2", "xz", "7z", "rar", "zst", "rpa", "pck",
];
const IMAGE_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "svg", "avif", "tif", "tiff", "ico", "rpgmvp",
    "png_",
];
const AUDIO_EXTS: &[&str] = &[
    "mp3", "ogg", "oga", "ogx", "wav", "flac", "m4a", "m4b", "opus", "aac", "weba", "aif", "aiff",
    "aifc", "wma", "ape", "mka", "wv", "dsf", "dff", "ac3", "dts", "mpc", "rpgmvo", "rpgmvm",
    "ogg_", "m4a_",
];
const VIDEO_EXTS: &[&str] = &["mp4", "webm", "mkv", "mov", "avi", "m4v"];

/// MIME-типы, которые, несмотря на `application/*`, являются текстом.
const TEXT_MIMES: &[&str] = &[
    "application/json",
    "application/xml",
    "application/javascript",
    "application/x-javascript",
    "application/ecmascript",
    "application/x-sh",
    "application/x-shellscript",
    "application/x-yaml",
    "application/yaml",
    "application/toml",
    "application/x-toml",
    "application/sql",
    "application/graphql",
    "application/x-httpd-php",
    "application/x-perl",
    "application/x-python",
    "application/x-ruby",
    "application/x-latex",
    "application/x-tex",
];

pub fn extension(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
}

fn is_text_mime(mime: &str) -> bool {
    mime.starts_with("text/")
        || mime.ends_with("+json")
        || mime.ends_with("+xml")
        || TEXT_MIMES.contains(&mime)
}

/// Конкретный «бинарный» MIME, которому можно верить больше, чем эвристике
/// (например, ISO начинается с нулей и похож на UTF-16).
fn is_concrete_binary_mime(mime: &str) -> bool {
    !mime.is_empty() && mime != "application/octet-stream" && !is_text_mime(mime)
}

fn is_printable_text_byte(byte: u8) -> bool {
    matches!(byte, 0x09 | 0x0a | 0x0d) || (0x20..0x7f).contains(&byte)
}

fn looks_like_utf16(head: &[u8]) -> bool {
    if head.len() < 4 {
        return false;
    }
    let pairs = head.len() / 2;

    // Один проход без аллокаций: считаем нули и printable-байты отдельно
    // по чётным и нечётным позициям (UTF-16LE/UTF-16BE с нулями в одной
    // из половин).
    let mut even_zeros = 0usize;
    let mut odd_zeros = 0usize;
    let mut even_printable = 0usize;
    let mut odd_printable = 0usize;

    for (index, &byte) in head.iter().enumerate() {
        if index % 2 == 0 {
            if byte == 0 {
                even_zeros += 1;
            } else if is_printable_text_byte(byte) {
                even_printable += 1;
            }
        } else if byte == 0 {
            odd_zeros += 1;
        } else if is_printable_text_byte(byte) {
            odd_printable += 1;
        }
    }

    // Одна половина — нули, другая — осмысленный ASCII.
    // Проверка на printable отсекает бинарники из нулей (ISO, образы дисков).
    (odd_zeros * 10 >= pairs * 6 && even_printable * 10 >= pairs * 3)
        || (even_zeros * 10 >= pairs * 6 && odd_printable * 10 >= pairs * 3)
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
    match extension(path).as_deref() {
        // RPG Maker MV/MZ: содержимое известно после расшифровки.
        Some("rpgmvp" | "png_") => return "image/png".into(),
        Some("rpgmvo" | "ogg_") => return "audio/ogg".into(),
        Some("rpgmvm" | "m4a_") => return "audio/mp4".into(),
        // .bgb не форсируем здесь: без проверки содержимого (префикса
        // base64-PNG) неизвестно, картинка это или обычный текст —
        // MIME решает `detect_mime` по заголовку файла.
        _ => {}
    }
    mime_guess::from_path(path)
        .first_or_octet_stream()
        .essence_str()
        .to_string()
}

pub fn detect_mime(path: &Path, head: &[u8]) -> String {
    match extension(path).as_deref() {
        Some("rpgmvp" | "png_") => return "image/png".into(),
        Some("rpgmvo" | "ogg_") => return "audio/ogg".into(),
        Some("rpgmvm" | "m4a_") => return "audio/mp4".into(),
        // .bgb — картинка только если начинается с base64-PNG; иначе
        // это обычный текст (сейвы эмулятора BGB) и решают эвристики.
        Some("bgb") if head.starts_with(crate::bgb::PNG_B64_PREFIX) => return "image/png".into(),
        _ => {}
    }
    // Бандлы Unity начинаются с `UnityFS`, но `infer` их не знает и охотно
    // принимает за что-то другое — проверяем до эвристик.
    if crate::unity::signature(head).is_some() {
        return UNITY_MIME.into();
    }
    if let Some(kind) = infer::get(head) {
        return kind.mime_type().to_string();
    }
    mime_for_path(path)
}

/// MIME-метка ресурсов Unity: расширения у них разные, а содержимое — одно.
pub const UNITY_MIME: &str = "application/x-unity3d";

pub fn classify(path: &Path, head: &[u8], is_dir: bool) -> Classification {
    let mime = detect_mime(path, head);
    let ext = extension(path).unwrap_or_default();
    let text_like = is_probably_text(head);
    let binary = !text_like || is_concrete_binary_mime(&mime);

    let kind = if is_dir {
        FileKind::Directory
    } else if crate::unity::handles(path) {
        // Ресурсы Unity (.unity3d, .assets, data.unity3d) показываем списком
        // содержимого, как и прочие контейнеры.
        FileKind::Archive
    } else if TABLE_EXTS.contains(&ext.as_str()) {
        FileKind::Table
    } else if OFFICE_EXTS.contains(&ext.as_str()) {
        FileKind::Office
    } else if HTML_EXTS.contains(&ext.as_str()) {
        FileKind::Html
    } else if FONT_EXTS.contains(&ext.as_str()) {
        FileKind::Font
    } else if ARCHIVE_EXTS.contains(&ext.as_str()) {
        FileKind::Archive
    } else if crate::bgb::handles(path, head) {
        // .bgb (base64-PNG) — картинка; без префикса решение по расширению
        // не принимается.
        FileKind::Image
    } else if IMAGE_EXTS.contains(&ext.as_str()) || mime.starts_with("image/") {
        FileKind::Image
    } else if mime == "application/pdf" || ext == "pdf" {
        FileKind::Pdf
    } else if AUDIO_EXTS.contains(&ext.as_str()) || mime.starts_with("audio/") {
        FileKind::Audio
    } else if VIDEO_EXTS.contains(&ext.as_str()) || mime.starts_with("video/") {
        FileKind::Video
    } else if is_text_mime(&mime) {
        FileKind::Text
    } else if is_concrete_binary_mime(&mime) {
        FileKind::Binary
    } else if text_like {
        FileKind::Text
    } else {
        FileKind::Binary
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
    fn zeros_are_not_text() {
        assert!(!is_probably_text(&[0u8; 64]));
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

    #[test]
    fn rpgmvp_is_png_image() {
        let c = classify(Path::new("GameOver.rpgmvp"), b"RPGMV\x00\x00\x00", false);
        assert_eq!(c.kind, FileKind::Image);
        assert_eq!(c.mime, "image/png");
    }

    #[test]
    fn bgb_is_image() {
        let head = b"iVBORw0KGgoAAAANSUhEUgAAAPQAAAJY";
        let c = classify(Path::new("CH/1.bgb"), head, false);
        assert_eq!(c.kind, FileKind::Image);
        assert_eq!(c.mime, "image/png");
        assert!(c.binary);
    }

    #[test]
    fn bgb_without_png_prefix_is_text() {
        // Base64-текст без PNG-префикса: не картинка, не бинарь.
        let head = b"c3VwcG9ydCB0ZXh0dXJlcyBpcyBhIGxvdyBwcmlvcml0eSBmZWF0dXJl";
        let c = classify(Path::new("CH/1.bgb"), head, false);
        assert_ne!(c.kind, FileKind::Image);
        assert!(c.kind == FileKind::Text || c.kind == FileKind::Binary);
    }

    #[test]
    fn rpa_is_archive() {
        let c = classify(Path::new("game/scripts.rpa"), b"RPA-3.0 12 ab\n", false);
        assert_eq!(c.kind, FileKind::Archive);
    }

    #[test]
    fn pck_is_archive() {
        for name in ["game.pck", "HeMaidHerFall.bin.pck"] {
            let c = classify(Path::new(name), b"HCPK\x01\x00\x00\x00", false);
            assert_eq!(c.kind, FileKind::Archive);
        }
    }

    #[test]
    fn unity_bundle_is_archive() {
        let head = b"UnityFS\0\0\0\0\x08";
        let c = classify(Path::new("data.unity3d"), head, false);
        assert_eq!(c.kind, FileKind::Archive);
        assert_eq!(c.mime, UNITY_MIME);
        assert!(c.binary);
    }

    #[test]
    fn unity_assets_extension_is_archive() {
        // Голый serialized-файл без подписи опознаётся по расширению.
        let c = classify(Path::new("resources.assets"), b"\x00\x01\x00\x00", false);
        assert_eq!(c.kind, FileKind::Archive);
    }

    #[test]
    fn iso_is_binary() {
        let head = [0u8; 32];
        let c = classify(Path::new("/tmp/ubuntu.iso"), &head, false);
        assert_eq!(c.kind, FileKind::Binary);
        assert!(c.binary);
    }

    #[test]
    fn cp1251_high_bytes_are_text() {
        let head = b"\xcf\xf0\xe8\xe2\xe5\xf2, \xec\xe8\xf0!";
        assert!(is_probably_text(head));
        let c = classify(Path::new("hello-cp1251.txt"), head, false);
        assert_eq!(c.kind, FileKind::Text);
        assert!(!c.binary);
    }
}
