use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::Path,
};

use crate::archive_extract::{ExtractProgress, Reporter, copy_reported};
use flate2::read::ZlibDecoder;
use serde_pickle::{HashableValue, Value};

const MAX_NAME_CHARS: usize = 512;

/// Заголовок RPA — короткая строка; длиннее этого файла не бывает.
const MAX_HEADER_LINE: u64 = 4096;

/// Потолок индекса RPA — и сжатых, и распакованных байт.
const MAX_INDEX_BYTES: u64 = 64 * 1024 * 1024;

/// Потолок числа записей индекса — как MAX_ENTRIES в pck.rs:
/// pickle-словарь не должен порождать миллионы записей в памяти.
const MAX_ENTRIES: usize = 1_000_000;

#[derive(Debug, Clone)]
pub struct RpaPart {
    pub offset: u64,
    pub length: u64,
    pub prefix: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct RpaEntry {
    pub size: u64,
    pub parts: Vec<RpaPart>,
}

#[derive(Debug, Clone)]
pub struct RpaArchive {
    pub version: String,
    pub entries: BTreeMap<String, RpaEntry>,
}

impl RpaArchive {
    pub fn open(path: &Path) -> Result<Self, String> {
        let mut reader = BufReader::new(File::open(path).map_err(|e| e.to_string())?);

        // Лимит строки заголовка: файл без перевода строки не должен
        // читать в память весь диск.
        let mut header = String::new();
        reader
            .by_ref()
            .take(MAX_HEADER_LINE)
            .read_line(&mut header)
            .map_err(|e| e.to_string())?;
        if !header.ends_with('\n') && header.len() as u64 >= MAX_HEADER_LINE {
            return Err("заголовок RPA слишком длинный".into());
        }
        let header = header.trim_end_matches(['\r', '\n']);
        let parts: Vec<&str> = header.split_whitespace().collect();

        let (version, offset, key) = match parts.as_slice() {
            ["RPA-2.0", offset] => ("RPA-2.0".to_string(), parse_hex(offset)?, None),
            ["RPA-3.0" | "RPA-3.2" | "RPA-4.0", offset, key] => (
                parts[0].to_string(),
                parse_hex(offset)?,
                Some(parse_hex(key)?),
            ),
            _ => return Err("не Ren'Py RPA архив (неизвестный заголовок)".into()),
        };

        // Смещение индекса взято из заголовка файла, поэтому недоверенное:
        // за пределами файла оно должно отсекаться, а не вести к чтению
        // всего остатка.
        let file_len = reader
            .get_ref()
            .metadata()
            .map_err(|e| e.to_string())?
            .len();
        if offset >= file_len {
            return Err("смещение индекса RPA вне размера файла".into());
        }

        reader
            .seek(SeekFrom::Start(offset))
            .map_err(|e| e.to_string())?;
        // Сжатый индекс тоже ограничен: читать в память весь остаток
        // файла нельзя.
        let mut compressed = Vec::new();
        reader
            .by_ref()
            .take(MAX_INDEX_BYTES)
            .read_to_end(&mut compressed)
            .map_err(|e| e.to_string())?;

        let mut decompressed = Vec::new();
        ZlibDecoder::new(compressed.as_slice())
            .take(MAX_INDEX_BYTES)
            .read_to_end(&mut decompressed)
            .map_err(|e| format!("не удалось распаковать индекс RPA: {e}"))?;

        let value: Value = serde_pickle::from_slice(&decompressed, serde_pickle::DeOptions::new())
            .map_err(|e| format!("не удалось разобрать индекс RPA: {e}"))?;

        let Value::Dict(index) = value else {
            return Err("индекс RPA имеет неожиданный формат".into());
        };
        if index.len() > MAX_ENTRIES {
            return Err("RPA: слишком много записей в индексе".into());
        }

        let mut entries = BTreeMap::new();
        for (name, data) in index {
            let name = match name {
                HashableValue::String(name) => name,
                HashableValue::Bytes(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                _ => continue,
            };
            if name.chars().count() > MAX_NAME_CHARS {
                continue;
            }

            let parts = match data {
                Value::List(parts) | Value::Tuple(parts) => parts,
                _ => continue,
            };

            let mut entry = RpaEntry {
                size: 0,
                parts: Vec::new(),
            };
            for part in parts {
                let Some((offset, length, prefix)) = parse_part(&part) else {
                    continue;
                };
                let offset = key.map_or(offset, |key| offset ^ key);
                let length = key.map_or(length, |key| length ^ key);
                // Явное насыщение: в release-профиле переполнение
                // молча обёрнулось бы в мусор.
                entry.size = entry.size.saturating_add(length);
                entry.parts.push(RpaPart {
                    offset,
                    length,
                    prefix,
                });
            }

            if !entry.parts.is_empty() {
                entries.insert(name, entry);
            }
        }

        Ok(Self { version, entries })
    }

    /// Распаковывает архив в `dest`. Возвращает число записанных файлов.
    pub fn extract(&self, archive: &Path, dest: &Path) -> Result<usize, String> {
        self.extract_with_progress(archive, dest, |_| {})
    }

    /// То же, но с прогрессом: байты и число уже записанных файлов.
    pub fn extract_with_progress(
        &self,
        archive: &Path,
        dest: &Path,
        mut progress: impl FnMut(ExtractProgress),
    ) -> Result<usize, String> {
        self.extract_with_progress_limited(archive, dest, u64::MAX, &mut progress)
    }

    /// То же с явным лимитом суммарного размера (для тестов).
    pub fn extract_with_progress_limited(
        &self,
        archive: &Path,
        dest: &Path,
        limit: u64,
        mut progress: impl FnMut(ExtractProgress),
    ) -> Result<usize, String> {
        fs::create_dir_all(dest).map_err(|e| e.to_string())?;
        let mut file = File::open(archive).map_err(|e| e.to_string())?;
        let total_bytes = self.entries.values().map(|entry| entry.size).sum();
        if total_bytes > limit {
            return Err(crate::archive_extract::LIMIT_EXCEEDED.into());
        }
        let mut reporter = Reporter::new(total_bytes, self.entries.len(), limit, &mut progress);
        let mut written = 0;

        for (name, entry) in &self.entries {
            let relative = crate::paths::safe_relative(name)?;
            let target = dest.join(relative);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }

            let mut output = crate::archive_extract::open_output_file(dest, &target)
                .map_err(|e| e.to_string())?;
            for part in &entry.parts {
                output.write_all(&part.prefix).map_err(|e| e.to_string())?;
                reporter.add(part.prefix.len() as u64);
                if reporter.exceeded() {
                    return Err(crate::archive_extract::LIMIT_EXCEEDED.into());
                }

                file.seek(SeekFrom::Start(part.offset))
                    .map_err(|e| e.to_string())?;
                let remaining = part.length.saturating_sub(part.prefix.len() as u64);
                let mut limited = (&mut file).take(remaining);
                copy_reported(&mut limited, &mut output, &mut reporter)
                    .map_err(|e| e.to_string())?;
                if limited.limit() > 0 {
                    return Err(format!("архив обрывается на файле {name}"));
                }
                if reporter.exceeded() {
                    return Err(crate::archive_extract::LIMIT_EXCEEDED.into());
                }
            }

            reporter.file_done();
            written += 1;
        }

        reporter.finish();
        Ok(written)
    }
}

fn parse_hex(value: &str) -> Result<u64, String> {
    u64::from_str_radix(value.trim(), 16).map_err(|e| format!("неверное hex-значение: {e}"))
}

fn as_u64(value: &Value) -> Option<u64> {
    match value {
        Value::I64(value) => u64::try_from(*value).ok(),
        Value::Int(value) => u64::try_from(value).ok(),
        _ => None,
    }
}

fn as_prefix(value: &Value) -> Option<Vec<u8>> {
    match value {
        Value::Bytes(bytes) => Some(bytes.clone()),
        Value::String(text) => Some(text.clone().into_bytes()),
        Value::None => Some(Vec::new()),
        _ => None,
    }
}

fn parse_part(value: &Value) -> Option<(u64, u64, Vec<u8>)> {
    let items = match value {
        Value::Tuple(items) | Value::List(items) => items,
        _ => return None,
    };
    if items.len() < 2 {
        return None;
    }

    let offset = as_u64(&items[0])?;
    let length = as_u64(&items[1])?;
    let prefix = items.get(2).and_then(as_prefix).unwrap_or_default();
    Some((offset, length, prefix))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_pickle::{SerOptions, value_to_vec};
    use std::collections::BTreeMap;

    fn build_rpa(path: &Path, key: Option<u64>, content: &[u8], name: &str) -> u64 {
        let prefix = b"PFX";
        let stored = content;
        let payload_len = stored.len() as u64;

        let mut offset = 0u64;
        let header_for = |offset: u64| -> String {
            match key {
                Some(key) => format!("RPA-3.0 {offset:x} {key:x}\n"),
                None => format!("RPA-2.0 {offset:x}\n"),
            }
        };
        for _ in 0..6 {
            let candidate = header_for(offset).len() as u64 + payload_len;
            if candidate == offset {
                break;
            }
            offset = candidate;
        }

        let payload_offset = header_for(offset).len() as u64;
        let stored_len = prefix.len() as u64 + payload_len;
        let entry_offset = match key {
            Some(key) => payload_offset ^ key,
            None => payload_offset,
        };
        let entry_length = match key {
            Some(key) => stored_len ^ key,
            None => stored_len,
        };

        let mut index = BTreeMap::new();
        index.insert(
            HashableValue::Bytes(name.as_bytes().to_vec()),
            Value::List(vec![Value::Tuple(vec![
                Value::I64(entry_offset as i64),
                Value::I64(entry_length as i64),
                Value::Bytes(prefix.to_vec()),
            ])]),
        );
        let pickle = value_to_vec(&Value::Dict(index), SerOptions::new().proto_v2()).unwrap();

        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&pickle).unwrap();
        let compressed = encoder.finish().unwrap();

        let mut file = File::create(path).unwrap();
        file.write_all(header_for(offset).as_bytes()).unwrap();
        file.write_all(stored).unwrap();
        file.write_all(&compressed).unwrap();

        offset
    }

    #[test]
    fn lists_and_extracts_rpa3() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("game.rpa");
        let content = b"label start:\n    return\n";
        build_rpa(&archive, Some(0x1234_5678), content, "game/script.rpy");

        let rpa = RpaArchive::open(&archive).unwrap();
        assert_eq!(rpa.version, "RPA-3.0");
        let entry = rpa.entries.get("game/script.rpy").unwrap();
        assert_eq!(entry.size, content.len() as u64 + 3);

        let dest = tmp.path().join("out");
        let mut updates = Vec::new();
        let files = rpa
            .extract_with_progress(&archive, &dest, |progress| updates.push(progress))
            .unwrap();
        assert_eq!(files, 1);
        let last = updates.last().unwrap();
        assert_eq!(last.done_files, 1);
        assert_eq!(last.total_files, 1);
        assert_eq!(last.done_bytes, last.total_bytes);

        let extracted = fs::read(dest.join("game/script.rpy")).unwrap();
        assert_eq!(extracted, b"PFXlabel start:\n    return\n");
    }

    #[test]
    fn lists_and_extracts_rpa2_without_key() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("old.rpa");
        build_rpa(&archive, None, b"hello", "data.txt");

        let rpa = RpaArchive::open(&archive).unwrap();
        assert_eq!(rpa.version, "RPA-2.0");

        let dest = tmp.path().join("out");
        rpa.extract(&archive, &dest).unwrap();
        assert_eq!(fs::read(dest.join("data.txt")).unwrap(), b"PFXhello");
    }

    #[test]
    fn rpa_extract_stops_when_limit_is_exceeded() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("game.rpa");
        build_rpa(&archive, Some(1), b"hello world", "data.txt");

        let dest = tmp.path().join("out");
        let error =
            crate::archive_extract::extract_limited(&archive, &dest, None, 5, |_| {}).unwrap_err();
        assert_eq!(error, crate::archive_extract::LIMIT_EXCEEDED);
        assert!(
            !dest.exists(),
            "частично распакованные файлы удаляются вместе с папкой"
        );
    }

    #[test]
    fn rejects_path_traversal() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("evil.rpa");
        build_rpa(&archive, Some(1), b"x", "../evil.txt");

        let rpa = RpaArchive::open(&archive).unwrap();
        let result = rpa.extract(&archive, &tmp.path().join("out"));
        assert!(result.is_err());
        assert!(!tmp.path().join("evil.txt").exists());
    }

    #[test]
    fn rejects_non_rpa_headers() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("fake.rpa");
        fs::write(&path, b"not an rpa file\n").unwrap();
        assert!(RpaArchive::open(&path).is_err());
    }

    #[test]
    fn rejects_header_without_newline() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("no-newline.rpa");
        // Строка без \n длиннее лимита: read_line не должен тянуть её всю.
        fs::write(&path, vec![0x78u8; 8192]).unwrap();
        assert!(RpaArchive::open(&path).is_err());
    }

    #[test]
    fn rejects_offset_beyond_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("evil.rpa");
        // Смещение индекса за пределами файла: заголовок недоверенный,
        // open должен отказать, а не читать остаток файла.
        fs::write(&path, b"RPA-2.0 ffffffffffffffff\npayload").unwrap();
        assert!(RpaArchive::open(&path).is_err());
    }
}
