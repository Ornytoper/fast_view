//! Brothel City и подобные игры: PNG, сохранённый в base64-тексте.
//!
//! Файл — обычный текст: base64 без паддинга, внутри переносы CRLF
//! (иные пробелы тоже возможны). Опознаём по расширению `bgb` и
//! base64-префиксу фиксированной PNG-сигнатуры в начале файла; без
//! префикса файл ведёт себя как раньше (текст или бинарь).
//!
//! Расширение «ничейное»: под тем же суффиксом живут превью эмулятора
//! BGB — те тоже base64-PNG, декодер подходит и им.

use std::path::Path;

use base64::Engine;

use crate::classify::extension;

/// Base64-префикс PNG-сигнатуры (`\x89PNG\r\n\x1a\n`).
pub const PNG_B64_PREFIX: &[u8] = b"iVBORw0KGgo";
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
/// Ограничение на размер файла: превью не должно читать гигантские
/// файлы в память. Совпадает с лимитом инлайн-изображений.
pub const MAX_DECODE_BYTES: u64 = 64 * 1024 * 1024;

/// Расширение `bgb` и PNG-префикс в начале файла.
pub fn handles(path: &Path, head: &[u8]) -> bool {
    extension(path).as_deref() == Some("bgb") && head.starts_with(PNG_B64_PREFIX)
}

/// Возвращает обычный PNG из `.bgb` для протокола и миниатюр.
pub fn decode(path: &Path) -> Result<Vec<u8>, String> {
    let len = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
    if len > MAX_DECODE_BYTES {
        return Err("bgb: файл слишком большой".into());
    }
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    decode_bytes(&data)
}

/// Декодирует уже прочитанные байты: убирает пробельные символы,
/// допускает паддинг `=`, проверяет PNG-сигнатуру.
pub fn decode_bytes(data: &[u8]) -> Result<Vec<u8>, String> {
    let text: String = data
        .iter()
        .copied()
        .filter(|byte| !matches!(*byte, b' ' | b'\t' | b'\r' | b'\n'))
        .map(char::from)
        .collect();
    let text = text.trim_end_matches('=');
    let bytes = base64::engine::general_purpose::STANDARD_NO_PAD
        .decode(text)
        .map_err(|_| "bgb: неверный base64".to_string())?;
    if !bytes.starts_with(PNG_SIGNATURE) {
        return Err("bgb: содержимое не изображение PNG".into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use std::fs;

    fn png_bytes() -> Vec<u8> {
        let mut png = PNG_SIGNATURE.to_vec();
        png.extend((0..64).map(|index| index as u8));
        png
    }

    /// Base64 без паддинга — так записаны файлы Brothel City.
    fn encode_no_pad(data: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD
            .encode(data)
            .trim_end_matches('=')
            .to_string()
    }

    #[test]
    fn decode_accepts_unpadded() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("1.bgb");
        let text = encode_no_pad(&png_bytes());
        // Переносы CRLF посреди текста — как в реальных файлах.
        let (head, tail) = text.split_at(text.len() / 2);
        fs::write(&path, format!("{head}\r\n{tail}\r\n")).unwrap();

        let decoded = decode(&path).unwrap();
        assert_eq!(decoded, png_bytes());
    }

    #[test]
    fn decode_accepts_padding() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("padded.bgb");
        let padded = base64::engine::general_purpose::STANDARD.encode(png_bytes());
        fs::write(&path, padded).unwrap();

        assert_eq!(decode(&path).unwrap(), png_bytes());
    }

    #[test]
    fn decode_accepts_whitespace() {
        let text = encode_no_pad(&png_bytes());
        let scrambled: String = text
            .chars()
            .flat_map(|c| [c, if c == 'A' { '\n' } else { ' ' }])
            .collect();

        let decoded = decode_bytes(scrambled.as_bytes()).unwrap();
        assert_eq!(decoded, png_bytes());
    }

    #[test]
    fn decode_rejects_bad_base64() {
        let error = decode_bytes(b"iVBORw0KGgo!!!!").unwrap_err();
        assert!(error.contains("base64"), "{error}");
    }

    #[test]
    fn decode_rejects_not_png() {
        // Валидный base64, но не PNG-сигнатура.
        let text = base64::engine::general_purpose::STANDARD.encode(b"hello world");
        let error = decode_bytes(text.as_bytes()).unwrap_err();
        assert!(error.contains("не изображение"), "{error}");
    }

    #[test]
    fn decode_rejects_too_large() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("huge.bgb");
        // Разреженный файл без записи содержимого.
        let file = fs::File::create(&path).unwrap();
        file.set_len(MAX_DECODE_BYTES + 1).unwrap();
        drop(file);

        let error = decode(&path).unwrap_err();
        assert!(error.contains("слишком большой"), "{error}");
    }

    #[test]
    fn handles_checks_prefix() {
        let text = encode_no_pad(&png_bytes());
        let head = text.as_bytes();

        assert!(handles(Path::new("a/1.bgb"), head));
        assert!(!handles(Path::new("a/1.txt"), head));
        assert!(!handles(Path::new("a/1.bgb"), b"plain text"));
        assert!(!handles(Path::new("a/1.png"), head));
    }
}
