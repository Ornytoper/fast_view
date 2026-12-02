//! RPG Maker MV: расшифровка изображений `.rpgmvp`.
//!
//! Формат: 16-байтный заголовок `RPGMV`, версия и резерв, затем PNG.
//! Первые 16 байт PNG заксорены 16-байтным ключом из `System.json`
//! (`encryptionKey`, 32 hex-символа); остальное изображение лежит как есть.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use crate::classify::extension;

const HEADER: [u8; 16] = [
    0x52, 0x50, 0x47, 0x4d, 0x56, 0x00, 0x00, 0x00, 0x00, 0x03, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00,
];
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
/// Ограничение на размер `.rpgmvp`: превью не должно читать гигантские
/// файлы в память. Совпадает с лимитом инлайн-изображений в протоколе.
const MAX_DECODE_BYTES: u64 = 64 * 1024 * 1024;

pub fn is_encrypted_image(path: &Path) -> bool {
    extension(path).as_deref() == Some("rpgmvp")
}

/// Возвращает обычный PNG из `.rpgmvp`.
///
/// `search_root` — корень игры, внутри которого разрешено искать
/// `System.json`; обычно это ближайший разрешённый предок файла.
pub fn decode(path: &Path, search_root: Option<&Path>) -> Result<Vec<u8>, String> {
    let len = fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
    if len > MAX_DECODE_BYTES {
        return Err("RPG Maker MV: файл слишком большой".into());
    }
    let data = fs::read(path).map_err(|e| e.to_string())?;
    if data.starts_with(PNG_SIGNATURE) {
        // Некоторые сборки кладут PNG без шифрования.
        return Ok(data);
    }
    if data.len() < 32 {
        return Err("RPG Maker MV: файл слишком мал".into());
    }
    if data[..16] != HEADER {
        return Err("RPG Maker MV: неверный заголовок".into());
    }

    // Ключ: System.json конкретной игры, иначе — конфигурация приложения.
    // Если его нет совсем, превью невозможно: сообщаем об этом.
    let key = key_for(path, search_root)
        .or_else(crate::keys::rpgmvp)
        .ok_or_else(|| "RPG Maker MV: ключ шифрования не задан".to_string())?;
    let mut png = data[16..].to_vec();
    for (byte, key_byte) in png.iter_mut().zip(key.iter()).take(16) {
        *byte ^= key_byte;
    }
    if !png.starts_with(PNG_SIGNATURE) {
        return Err("RPG Maker MV: неверный ключ шифрования".into());
    }
    Ok(png)
}

fn key_for(path: &Path, search_root: Option<&Path>) -> Option<[u8; 16]> {
    let system = find_system_json(path, search_root)?;

    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Option<[u8; 16]>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(value) = cache.lock().unwrap().get(&system) {
        return *value;
    }

    let value = fs::read_to_string(&system)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|json| {
            json.get("encryptionKey")
                .and_then(serde_json::Value::as_str)
                .and_then(parse_key)
        });
    cache.lock().unwrap().insert(system, value);
    value
}

/// Ищет `System.json` в `data/` или `www/data/` у предков файла.
///
/// Поиск ограничен поддеревом `search_root`: выше разрешённого корня
/// файлы не читаются.
fn find_system_json(path: &Path, search_root: Option<&Path>) -> Option<PathBuf> {
    for ancestor in path.ancestors().skip(1) {
        if let Some(root) = search_root
            && !ancestor.starts_with(root)
        {
            break;
        }
        for candidate in [
            ancestor.join("data").join("System.json"),
            ancestor.join("www").join("data").join("System.json"),
        ] {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn parse_key(value: &str) -> Option<[u8; 16]> {
    let value = value.trim();
    if value.len() != 32 {
        return None;
    }
    let mut key = [0u8; 16];
    for (index, chunk) in value.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        let text = std::str::from_utf8(chunk).ok()?;
        key[index] = u8::from_str_radix(text, 16).ok()?;
    }
    Some(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn sample_png() -> Vec<u8> {
        let mut png = PNG_SIGNATURE.to_vec();
        png.extend((0..64).map(|index| index as u8));
        png
    }

    fn write_game(root: &Path, key_hex: &str) -> PathBuf {
        fs::create_dir_all(root.join("www/data")).unwrap();
        fs::create_dir_all(root.join("www/img/system")).unwrap();
        fs::write(
            root.join("www/data/System.json"),
            format!(r#"{{"encryptionKey":"{key_hex}"}}"#),
        )
        .unwrap();
        root.join("www/img/system/test.rpgmvp")
    }

    fn encode(png: &[u8], key: &[u8; 16]) -> Vec<u8> {
        let mut data = HEADER.to_vec();
        let mut first = png[..16].to_vec();
        for (byte, key_byte) in first.iter_mut().zip(key.iter()) {
            *byte ^= key_byte;
        }
        data.extend(first);
        data.extend(&png[16..]);
        data
    }

    #[test]
    fn decodes_rpgmvp_with_system_key() {
        let tmp = tempfile::tempdir().unwrap();
        let key_hex = "00112233445566778899aabbccddeeff";
        let path = write_game(tmp.path(), key_hex);
        let key = parse_key(key_hex).unwrap();
        let png = sample_png();
        fs::write(&path, encode(&png, &key)).unwrap();

        assert_eq!(decode(&path, Some(tmp.path())).unwrap(), png);
    }

    #[test]
    fn uses_configured_key_without_system_json() {
        // Ключ берётся из конфигурации приложения, а не из репозитория.
        let key: [u8; 16] = [0x7d; 16];
        crate::keys::set_rpgmvp(Some(key));

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("image.rpgmvp");
        let png = sample_png();
        fs::write(&path, encode(&png, &key)).unwrap();

        assert_eq!(decode(&path, Some(tmp.path())).unwrap(), png);
    }

    #[test]
    fn rejects_missing_key() {
        crate::keys::set_rpgmvp(None);

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("image.rpgmvp");
        let png = sample_png();
        fs::write(&path, encode(&png, &[0u8; 16])).unwrap();

        let error = decode(&path, Some(tmp.path())).unwrap_err();
        assert!(error.contains("ключ"), "{error}");
    }

    #[test]
    fn rejects_wrong_key() {
        let tmp = tempfile::tempdir().unwrap();
        let path = write_game(tmp.path(), "00112233445566778899aabbccddeeff");
        let png = sample_png();
        fs::write(&path, encode(&png, &[0u8; 16])).unwrap();

        assert!(decode(&path, Some(tmp.path())).is_err());
    }
}
