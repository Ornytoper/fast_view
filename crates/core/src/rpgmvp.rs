//! RPG Maker MV/MZ: расшифровка зашифрованных ассетов.
//!
//! Формат: 16-байтный заголовок `RPGMV…` (версии MV и MZ отличаются
//! служебными байтами), затем первые 16 байт исходного файла, заксоренные
//! 16-байтным ключом (`encryptionKey` из `System.json`, 32 hex-символа);
//! остальное содержимое лежит как есть.
//!
//! Расширения: MV — `rpgmvp` (PNG), `rpgmvo` (OGG), `rpgmvm` (M4A);
//! MZ — `png_`, `ogg_`, `m4a_`. Формат расшифрованного содержимого
//! определяется по сигнатуре, а не по расширению.
//!
//! Ключ берётся из `System.json` игры, затем из конфигурации приложения,
//! затем — встроенный дефолт RPG Maker (такой ключ у игр со стандартной
//! настройкой шифрования).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use crate::classify::extension;

const MAGIC: &[u8] = b"RPGMV";
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
/// Встроенный ключ RPG Maker MV — стандартная настройка шифрования.
pub const DEFAULT_KEY_HEX: &str = "d41d8cd98f00b204e9800998ecf8427e";
/// Ограничение на размер зашифрованного ассета: превью не должно читать
/// гигантские файлы в память. Совпадает с лимитом инлайн-изображений.
const MAX_DECODE_BYTES: u64 = 64 * 1024 * 1024;

/// Тип расшифрованного содержимого по сигнатуре.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RpgmContent {
    Png,
    Ogg,
    M4a,
}

impl RpgmContent {
    /// Расширение для кэшированной расшифрованной копии.
    pub fn extension(self) -> &'static str {
        match self {
            RpgmContent::Png => "png",
            RpgmContent::Ogg => "ogg",
            RpgmContent::M4a => "m4a",
        }
    }
}

pub fn is_encrypted_image(path: &Path) -> bool {
    matches!(extension(path).as_deref(), Some("rpgmvp") | Some("png_"))
}

pub fn is_encrypted_audio(path: &Path) -> bool {
    matches!(
        extension(path).as_deref(),
        Some("rpgmvo" | "rpgmvm" | "ogg_" | "m4a_")
    )
}

pub fn is_encrypted(path: &Path) -> bool {
    is_encrypted_image(path) || is_encrypted_audio(path)
}

/// Встроенный ключ RPG Maker по умолчанию.
pub fn default_key() -> [u8; 16] {
    parse_key(DEFAULT_KEY_HEX).expect("дефолтный ключ валиден")
}

/// Возвращает расшифрованное содержимое и его формат.
///
/// `search_roots` — разрешённые корни-предки файла (от глубоких к
/// корневым): поиск `System.json` поднимается через них все, чтобы
/// открытая подпапка игры не отрезала путь к ключу. `None` — поиск
/// без ограничения (тесты).
pub fn decode_content(
    path: &Path,
    search_roots: Option<&[PathBuf]>,
) -> Result<(Vec<u8>, RpgmContent), String> {
    let len = fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
    if len > MAX_DECODE_BYTES {
        return Err("RPG Maker: файл слишком большой".into());
    }
    let data = fs::read(path).map_err(|e| e.to_string())?;
    // Цепочка ключей: System.json игры → конфигурация приложения →
    // встроенный дефолт RPG Maker.
    let key = key_for(path, search_roots).or_else(crate::keys::rpgmvp);
    decode_bytes(&data, key)
}

/// Расшифровывает уже прочитанные байты с указанным ключом.
/// Нешифрованные файлы (некоторые сборки) распознаются по сигнатуре.
pub fn decode_bytes(data: &[u8], key: Option<[u8; 16]>) -> Result<(Vec<u8>, RpgmContent), String> {
    if data.starts_with(PNG_SIGNATURE) {
        // Некоторые сборки кладут PNG без шифрования.
        return Ok((data.to_vec(), RpgmContent::Png));
    }
    if data.starts_with(b"OggS") {
        return Ok((data.to_vec(), RpgmContent::Ogg));
    }
    if data.len() < 32 {
        return Err("RPG Maker: файл слишком мал".into());
    }
    if !data.starts_with(MAGIC) {
        return Err("RPG Maker: неверный заголовок".into());
    }

    let mut content = data[16..].to_vec();
    let key = key.unwrap_or_else(default_key);
    for (byte, key_byte) in content.iter_mut().zip(key.iter()).take(16) {
        *byte ^= key_byte;
    }
    let kind = match () {
        _ if content.starts_with(PNG_SIGNATURE) => RpgmContent::Png,
        _ if content.starts_with(b"OggS") => RpgmContent::Ogg,
        _ if content.len() > 12 && &content[4..8] == b"ftyp" => RpgmContent::M4a,
        _ => return Err("RPG Maker: неверный ключ шифрования".into()),
    };
    Ok((content, kind))
}

/// Возвращает обычный PNG из `.rpgmvp`/`png_` для протокола и миниатюр.
pub fn decode(path: &Path, search_roots: Option<&[PathBuf]>) -> Result<Vec<u8>, String> {
    let (content, kind) = decode_content(path, search_roots)?;
    if kind != RpgmContent::Png {
        return Err("RPG Maker: содержимое не изображение".into());
    }
    Ok(content)
}

/// Расшифровывает аудио (`rpgmvo`/`rpgmvm`/`ogg_`/`m4a_`), возвращая
/// содержимое, формат и MIME для плеера.
/// Формат содержимого по первым 32 байтам файла — без полного чтения.
/// Кэш-хит должен проверяться до расшифровки, а имя кэш-файла уже
/// требует расширения.
pub fn sniff_extension(
    path: &Path,
    search_roots: Option<&[PathBuf]>,
) -> Result<RpgmContent, String> {
    let mut data = fs::read(path).map_err(|e| e.to_string())?;
    data.truncate(32);
    if data.starts_with(PNG_SIGNATURE) {
        return Ok(RpgmContent::Png);
    }
    if data.starts_with(b"OggS") {
        return Ok(RpgmContent::Ogg);
    }
    if data.len() < 32 || !data.starts_with(MAGIC) {
        return Err("RPG Maker: неверный заголовок".into());
    }

    // Первые 16 байт содержимого заксорены ключом — расшифровываем их,
    // остальное для сниффа сигнатуры не нужно.
    let key = key_for(path, search_roots)
        .or_else(crate::keys::rpgmvp)
        .unwrap_or_else(default_key);
    let mut first = data[16..32].to_vec();
    for (byte, key_byte) in first.iter_mut().zip(key.iter()) {
        *byte ^= key_byte;
    }
    if first.starts_with(&[0x89, b'P', b'N', b'G']) {
        return Ok(RpgmContent::Png);
    }
    if first.starts_with(b"OggS") {
        return Ok(RpgmContent::Ogg);
    }
    if first.len() >= 8 && &first[4..8] == b"ftyp" {
        return Ok(RpgmContent::M4a);
    }
    Err("RPG Maker: неверный ключ шифрования".into())
}

pub fn decode_audio(
    path: &Path,
    search_roots: Option<&[PathBuf]>,
) -> Result<(Vec<u8>, RpgmContent, &'static str), String> {
    let (content, kind) = decode_content(path, search_roots)?;
    let mime = match kind {
        RpgmContent::Png => return Err("RPG Maker: содержимое не аудио".into()),
        RpgmContent::Ogg => "audio/ogg",
        RpgmContent::M4a => "audio/mp4",
    };
    Ok((content, kind, mime))
}

fn key_for(path: &Path, search_roots: Option<&[PathBuf]>) -> Option<[u8; 16]> {
    // Сначала — строгий поиск в пределах разрешённых корней. Если игру
    // целиком не открывали (запуск сразу из подпапки ассетов), ключа там
    // нет: служебный фолбэк ищет `System.json` (точное имя) до корня
    // диска. Это метаданные расшифровки — наружу не отдаются, whitelist
    // по-прежнему ограничивает отдачу контента вебвью (ADR-0002).
    let system =
        find_system_json(path, search_roots).or_else(|| find_system_json_everywhere(path))?;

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
/// Подъём продолжается, пока предок лежит внутри хотя бы одного из
/// разрешённых корней (`search_roots`); `None` — без ограничения
/// (тесты). Так открытая подпапка игры (`www/img/pictures`) не
/// отрезает путь к ключу в корне игры.
fn find_system_json(path: &Path, search_roots: Option<&[PathBuf]>) -> Option<PathBuf> {
    for ancestor in path.ancestors().skip(1) {
        // Граница: поднимаемся только внутри разрешённых корней.
        if let Some(roots) = search_roots
            && !roots.is_empty()
            && !roots.iter().any(|root| ancestor.starts_with(root))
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

/// Служебный фолбэк: `System.json` у предков до корня ФС (точное имя).
/// Расшифровка невозможна без ключа игры, а запуск из подпапки —
/// нормальный сценарий; содержимое файла наружу не отдаётся.
fn find_system_json_everywhere(path: &Path) -> Option<PathBuf> {
    for ancestor in path.ancestors().skip(1) {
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
    use std::sync::Mutex;

    /// Тесты меняют глобальный ключ (`crate::keys::set_rpgmvp`) —
    /// гонки параллельных тестов недопустимы (см. HCPK_TEST_LOCK).
    static RPGMVP_TEST_LOCK: Mutex<()> = Mutex::new(());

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
        let mut data = MAGIC.to_vec();
        data.resize(16, 0);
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

        assert_eq!(
            decode(&path, Some(&[tmp.path().to_path_buf()])).unwrap(),
            png
        );
    }

    #[test]
    fn uses_configured_key_without_system_json() {
        let _key = RPGMVP_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // Ключ берётся из конфигурации приложения, а не из репозитория.
        let key: [u8; 16] = [0x7d; 16];
        crate::keys::set_rpgmvp(Some(key));

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("image.rpgmvp");
        let png = sample_png();
        fs::write(&path, encode(&png, &key)).unwrap();

        assert_eq!(
            decode(&path, Some(&[tmp.path().to_path_buf()])).unwrap(),
            png
        );
    }

    #[test]
    fn decodes_with_default_key() {
        let _key = RPGMVP_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // Игры со стандартной настройкой шифрования расшифровываются
        // встроенным ключом — без System.json и конфигурации.
        crate::keys::set_rpgmvp(None);

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("image.rpgmvp");
        let png = sample_png();
        fs::write(&path, encode(&png, &default_key())).unwrap();

        assert_eq!(
            decode(&path, Some(&[tmp.path().to_path_buf()])).unwrap(),
            png
        );
    }

    #[test]
    fn decodes_mz_png_image() {
        let _key = RPGMVP_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // MZ: то же шифрование, расширение `png_`.
        crate::keys::set_rpgmvp(None);

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("image.png_");
        let png = sample_png();
        fs::write(&path, encode(&png, &default_key())).unwrap();

        assert!(is_encrypted_image(&path));
        assert_eq!(
            decode(&path, Some(&[tmp.path().to_path_buf()])).unwrap(),
            png
        );
    }

    fn sample_ogg() -> Vec<u8> {
        let mut ogg = b"OggS".to_vec();
        ogg.extend((0..32).map(|index| index as u8));
        ogg
    }

    fn sample_m4a() -> Vec<u8> {
        let mut m4a = vec![0u8, 0, 0, 24];
        m4a.extend_from_slice(b"ftypM4A isom");
        m4a.extend((0..32).map(|index| index as u8));
        m4a
    }

    #[test]
    fn decodes_rpgmvo_ogg_audio() {
        let _key = RPGMVP_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        crate::keys::set_rpgmvp(None);

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("theme.rpgmvo");
        let ogg = sample_ogg();
        fs::write(&path, encode(&ogg, &default_key())).unwrap();

        assert!(is_encrypted_audio(&path));
        let (content, kind, mime) = decode_audio(&path, Some(&[tmp.path().to_path_buf()])).unwrap();
        assert_eq!(kind, RpgmContent::Ogg);
        assert_eq!(mime, "audio/ogg");
        assert_eq!(content, ogg);
    }

    #[test]
    fn decodes_m4a_audio() {
        let _key = RPGMVP_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        crate::keys::set_rpgmvp(None);

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("theme.m4a_");
        let m4a = sample_m4a();
        fs::write(&path, encode(&m4a, &default_key())).unwrap();

        assert!(is_encrypted_audio(&path));
        let (content, kind, mime) = decode_audio(&path, Some(&[tmp.path().to_path_buf()])).unwrap();
        assert_eq!(kind, RpgmContent::M4a);
        assert_eq!(mime, "audio/mp4");
        assert_eq!(content, m4a);
    }

    #[test]
    fn rejects_missing_key() {
        let _key = RPGMVP_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        crate::keys::set_rpgmvp(None);

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("image.rpgmvp");
        let png = sample_png();
        fs::write(&path, encode(&png, &[0u8; 16])).unwrap();

        let error = decode(&path, Some(&[tmp.path().to_path_buf()])).unwrap_err();
        assert!(error.contains("ключ"), "{error}");
    }

    #[test]
    fn rejects_wrong_key() {
        let tmp = tempfile::tempdir().unwrap();
        let path = write_game(tmp.path(), "00112233445566778899aabbccddeeff");
        let png = sample_png();
        fs::write(&path, encode(&png, &[0u8; 16])).unwrap();

        assert!(decode(&path, Some(&[tmp.path().to_path_buf()])).is_err());
    }
}
