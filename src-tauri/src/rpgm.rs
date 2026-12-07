//! Кэш расшифрованных RPG Maker ассетов.
//!
//! Картинки (`.rpgmvp`/`png_`) отдаются протоколом напрямую из расшифровки,
//! аудио (`.rpgmvo`/`rpgmvm`/`ogg_`/`m4a_`) нужно расшифровать на диск:
//! медиасервер и плеер работают с файлами.

use std::fs;
use std::path::{Path, PathBuf};

use fastview_core::rpgmvp;

use crate::office::file_key;

/// Дисковый кэш расшифрованного аудио не должен расти бесконечно.
const MAX_CACHE_BYTES: u64 = 256 * 1024 * 1024;

/// Расшифровывает RPG Maker аудио в кэш; возвращает путь к обычному
/// `.ogg`/`.m4a`, который дальше идёт через обычный аудио-пайплайн
/// (нативно или через MP3-прокси для WKWebView).
pub fn ensure_audio(
    source: &Path,
    cache_dir: &Path,
    search_roots: Option<&[PathBuf]>,
) -> Result<Option<PathBuf>, String> {
    if !rpgmvp::is_encrypted_audio(source) {
        return Ok(None);
    }

    let (content, kind, _) = rpgmvp::decode_audio(source, search_roots)?;

    let dir = cache_dir.join("rpgm");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let target = dir.join(format!("{}.{}", file_key(source), kind.extension()));
    if target.exists() {
        return Ok(Some(target));
    }

    let partial = dir.join(format!("{}.part.{}", file_key(source), kind.extension()));
    fs::write(&partial, &content).map_err(|e| e.to_string())?;
    if fs::rename(&partial, &target).is_err() {
        fs::copy(&partial, &target).map_err(|e| e.to_string())?;
        let _ = fs::remove_file(&partial);
    }

    evict(&dir, MAX_CACHE_BYTES, &target);
    Ok(Some(target))
}

/// Удаляет самые старые расшифровки, пока кэш не уложится в лимит.
fn evict(dir: &Path, max_bytes: u64, keep: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, u64, std::time::SystemTime)> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let path = entry.path();
            if path.is_dir() || path.file_name()?.to_string_lossy().contains(".part.") {
                return None;
            }
            let meta = entry.metadata().ok()?;
            Some((
                path,
                meta.len(),
                meta.modified().unwrap_or(std::time::UNIX_EPOCH),
            ))
        })
        .collect();

    let mut total: u64 = files.iter().map(|(_, size, _)| *size).sum();
    if total <= max_bytes {
        return;
    }

    files.sort_by_key(|(_, _, modified)| *modified);
    for (path, size, _) in files {
        if total <= max_bytes {
            break;
        }
        if path.as_path() == keep {
            continue;
        }
        if fs::remove_file(&path).is_ok() {
            total -= size;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastview_core::rpgmvp::RpgmContent;

    fn encode(original: &[u8], key: &[u8; 16]) -> Vec<u8> {
        let mut data = Vec::from(b"RPGMV".as_slice());
        data.resize(16, 0);
        let mut first = original[..16].to_vec();
        for (byte, key_byte) in first.iter_mut().zip(key.iter()) {
            *byte ^= key_byte;
        }
        data.extend(first);
        data.extend(&original[16..]);
        data
    }

    #[test]
    fn decrypts_ogg_to_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join("game");
        fs::create_dir_all(&game).unwrap();
        let source = game.join("theme.rpgmvo");

        let ogg = {
            let mut ogg = b"OggS".to_vec();
            ogg.extend((0..64).map(|index| index as u8));
            ogg
        };
        fs::write(&source, encode(&ogg, &rpgmvp::default_key())).unwrap();

        let decrypted = ensure_audio(&source, tmp.path(), Some(std::slice::from_ref(&game)))
            .unwrap()
            .expect("расшифрованный файл");

        assert_eq!(decrypted.extension().unwrap(), "ogg");
        assert_eq!(fs::read(&decrypted).unwrap(), ogg);

        // Повтор — из кэша (тот же путь).
        let again = ensure_audio(&source, tmp.path(), Some(std::slice::from_ref(&game)))
            .unwrap()
            .unwrap();
        assert_eq!(decrypted, again);
    }

    #[test]
    fn ignores_plain_audio() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("song.mp3");
        fs::write(&source, b"mp3 bytes").unwrap();
        assert!(ensure_audio(&source, tmp.path(), None).unwrap().is_none());
    }

    #[test]
    fn decode_failure_is_error() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("broken.rpgmvo");
        fs::write(&source, b"RPGMV\x00garbage-not-decryptable").unwrap();
        assert!(ensure_audio(&source, tmp.path(), None).is_err());
    }

    #[test]
    fn content_kind_matches_extension() {
        assert_eq!(RpgmContent::Png.extension(), "png");
        assert_eq!(RpgmContent::Ogg.extension(), "ogg");
        assert_eq!(RpgmContent::M4a.extension(), "m4a");
    }
}
