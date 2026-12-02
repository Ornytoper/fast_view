//! Godot PCK и совместимый с ним HCPK (кастомный формат игры).
//!
//! Обычный Godot PCK (`GDPC`) читается без перекодирования: каталог и
//! файлы лежат как есть. HCPK использует собственный заголовок, а каталог
//! и каждый файл зашифрованы AES-256-CBC. Для HCPK есть ключ по умолчанию;
//! если он не подошёл, можно передать 64-символьный hex-ключ как пароль.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

use aes::Aes256;
use aes::cipher::generic_array::GenericArray;
use aes::cipher::{BlockDecrypt, KeyInit};
use md5::Digest;
use md5::Md5;

use crate::archive_extract::{
    ExtractProgress, LIMIT_EXCEEDED, PASSWORD_REQUIRED, PASSWORD_WRONG, Reporter, copy_reported,
    open_output_file,
};
use crate::formats::{ArchiveData, ArchiveEntry, MAX_ARCHIVE_ENTRIES};
use crate::paths::safe_relative;

/// Заголовок HCPK: magic, версия, версия движка, два служебных поля,
/// смещение и размер каталога, 16-байтный IV.
const HCPK_HEADER_LEN: u64 = 60;
const MAX_DIR_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ENTRIES: u32 = 1_000_000;

#[derive(Debug, Clone)]
struct PckFile {
    name: String,
    offset: u64,
    size: u64,
    md5: [u8; 16],
    removal: bool,
    encrypted: bool,
}

enum Kind {
    Hcpk { key: [u8; 32] },
    Godot,
}

struct PckArchive {
    format: String,
    files: Vec<PckFile>,
    kind: Kind,
}

/// Список файлов для панели превью.
pub fn list(path: &Path) -> Result<ArchiveData, String> {
    let archive = open(path, None)?;
    let total = archive.files.len();
    let entries = archive
        .files
        .iter()
        .filter(|file| !file.removal)
        .take(MAX_ARCHIVE_ENTRIES)
        .map(|file| ArchiveEntry {
            name: file.name.clone(),
            size: file.size,
            is_dir: false,
        })
        .collect::<Vec<_>>();

    Ok(ArchiveData {
        format: archive.format,
        truncated: total > entries.len(),
        total,
        entries,
    })
}

/// Распаковка PCK/HCPK. `password` — необязательный 64-символьный
/// hex-ключ для HCPK (для обычного PCK игнорируется).
pub fn extract_with_password(
    path: &Path,
    dest: &Path,
    password: Option<&str>,
    limit: u64,
    mut progress: impl FnMut(ExtractProgress),
) -> Result<usize, String> {
    let archive = open(path, password)?;
    extract_archive(&archive, path, dest, limit, &mut progress)
}

fn extract_archive(
    archive: &PckArchive,
    path: &Path,
    dest: &Path,
    limit: u64,
    progress: &mut impl FnMut(ExtractProgress),
) -> Result<usize, String> {
    fs::create_dir_all(dest).map_err(|e| e.to_string())?;

    let total_bytes = archive
        .files
        .iter()
        .filter(|file| !file.removal)
        .map(|file| file.size)
        .sum::<u64>();
    if total_bytes > limit {
        return Err(LIMIT_EXCEEDED.into());
    }

    let total_files = archive.files.iter().filter(|file| !file.removal).count();
    if total_files > MAX_ENTRIES as usize {
        return Err("PCK: слишком много файлов".into());
    }
    let mut reporter = Reporter::new(total_bytes, total_files, limit, progress);
    let mut source = File::open(path).map_err(|e| e.to_string())?;
    let mut written = 0usize;

    for file in &archive.files {
        if file.removal {
            continue;
        }
        let Ok(relative) = safe_relative(&file.name) else {
            continue;
        };
        if file.size > limit {
            return Err(LIMIT_EXCEEDED.into());
        }
        let target = dest.join(relative);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut output = open_output_file(dest, &target).map_err(|e| e.to_string())?;

        match &archive.kind {
            Kind::Hcpk { key } => {
                copy_hcpk_file(&mut source, file, key, &mut output, &mut reporter)?;
            }
            Kind::Godot => {
                if file.encrypted {
                    return Err(format!(
                        "файл {} зашифрован; HCPK/PCK с отдельным ключом не поддерживается",
                        file.name
                    ));
                }
                source
                    .seek(SeekFrom::Start(file.offset))
                    .map_err(|e| e.to_string())?;
                let mut limited = (&mut source).take(file.size);
                copy_reported(&mut limited, &mut output, &mut reporter)
                    .map_err(|e| e.to_string())?;
            }
        }

        reporter.file_done();
        written += 1;
    }

    reporter.finish();
    Ok(written)
}

fn copy_hcpk_file(
    source: &mut File,
    file: &PckFile,
    key: &[u8; 32],
    output: &mut File,
    reporter: &mut Reporter<'_, impl FnMut(ExtractProgress)>,
) -> Result<(), String> {
    source
        .seek(SeekFrom::Start(file.offset))
        .map_err(|e| e.to_string())?;
    let mut iv = [0u8; 16];
    source.read_exact(&mut iv).map_err(|e| e.to_string())?;

    let mut decryptor = CbcDecryptor::new(key, &iv);
    let mut cipher_left =
        align16(file.size).ok_or_else(|| "HCPK: слишком большой файл".to_string())?;
    let mut plain_left = file.size;
    let mut buffer = vec![0u8; 256 * 1024];
    let mut hasher = Md5::new();

    while plain_left > 0 && cipher_left > 0 {
        let read = (buffer.len() as u64).min(cipher_left) as usize;
        source
            .read_exact(&mut buffer[..read])
            .map_err(|e| e.to_string())?;

        if !read.is_multiple_of(16) {
            return Err("HCPK: файл не выровнен по блокам".into());
        }
        decryptor.decrypt(&mut buffer[..read]);
        let take = (read as u64).min(plain_left) as usize;
        hasher.update(&buffer[..take]);
        output
            .write_all(&buffer[..take])
            .map_err(|e| e.to_string())?;
        reporter.add(take as u64);
        plain_left -= take as u64;
        cipher_left -= read as u64;

        if reporter.exceeded() {
            return Err(LIMIT_EXCEEDED.into());
        }
    }

    if plain_left > 0 {
        return Err("HCPK: файл обрывается".into());
    }

    // Контрольная сумма из каталога: проверяем, если она не нулевая.
    let digest: [u8; 16] = hasher.finalize().into();
    if file.md5 != [0u8; 16] && digest != file.md5 {
        return Err(format!(
            "HCPK: контрольная сумма не совпала ({})",
            file.name
        ));
    }
    Ok(())
}

fn open(path: &Path, password: Option<&str>) -> Result<PckArchive, String> {
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    if len < 4 {
        return Err("слишком маленький файл PCK".into());
    }
    let mut magic = [0u8; 4];
    file.read_exact(&mut magic).map_err(|e| e.to_string())?;

    match &magic {
        b"HCPK" => open_hcpk(&mut file, len, password),
        b"GDPC" => open_godot(&mut file, len),
        _ => Err("это не Godot PCK (нет заголовка GDPC/HCPK)".into()),
    }
}

fn open_hcpk(file: &mut File, len: u64, password: Option<&str>) -> Result<PckArchive, String> {
    let version = read_u32(file)?;
    if version != 1 {
        return Err(format!("HCPK: неподдерживаемая версия {version}"));
    }
    let major = read_u32(file)?;
    let minor = read_u32(file)?;
    let patch = read_u32(file)?;
    // Два служебных поля: флаги и резерв.
    let _flags = read_u32(file)?;
    let _reserved = read_u32(file)?;
    let dir_offset = read_u64(file)?;
    let dir_size = read_u64(file)?;
    let mut iv = [0u8; 16];
    file.read_exact(&mut iv).map_err(|e| e.to_string())?;

    let aligned = align16(dir_size).ok_or_else(|| "HCPK: каталог вне файла".to_string())?;
    if dir_size == 0
        || dir_size > MAX_DIR_BYTES
        || dir_offset < HCPK_HEADER_LEN
        || dir_offset.checked_add(aligned).is_none_or(|end| end > len)
    {
        return Err("HCPK: каталог вне файла".into());
    }

    let custom_key = password.map(parse_hex_key).transpose()?;
    // Ключ берётся из пароля пользователя, иначе — из конфигурации
    // (keys.json/env). Если его нет вовсе — запрашиваем пароль.
    let key = match custom_key {
        Some(key) => key,
        None => crate::keys::hcpk().ok_or_else(|| PASSWORD_REQUIRED.to_string())?,
    };
    let mut encrypted = vec![0u8; aligned as usize];
    file.seek(SeekFrom::Start(dir_offset))
        .map_err(|e| e.to_string())?;
    file.read_exact(&mut encrypted).map_err(|e| e.to_string())?;
    decrypt_cbc(&key, &iv, &mut encrypted)?;

    let files = match parse_hcpk_directory(&encrypted[..dir_size as usize], dir_offset) {
        Ok(files) if !files.is_empty() => files,
        _ => {
            return Err(if custom_key.is_some() {
                PASSWORD_WRONG.into()
            } else {
                PASSWORD_REQUIRED.into()
            });
        }
    };

    Ok(PckArchive {
        format: format!("HCPK {major}.{minor}.{patch}"),
        files,
        kind: Kind::Hcpk { key },
    })
}

fn parse_hcpk_directory(dir: &[u8], dir_offset: u64) -> Result<Vec<PckFile>, String> {
    let count = u32_at(dir, 0)?;
    if count == 0 || count > MAX_ENTRIES {
        return Err("HCPK: неверный ключ каталога".into());
    }

    let mut files = Vec::with_capacity(count.min(MAX_ARCHIVE_ENTRIES as u32) as usize);
    let mut pos = 4usize;
    for _ in 0..count {
        let path_len = u32_at(dir, pos)? as usize;
        pos += 4;
        if path_len == 0 || path_len > dir.len().saturating_sub(pos) {
            return Err("HCPK: каталог обрывается".into());
        }
        let raw_path = &dir[pos..pos + path_len];
        pos += path_len;

        let name = normalize_name(raw_path)?;
        let offset = u64_at(dir, pos)?;
        let size = u64_at(dir, pos + 8)?;
        pos += 16;
        if pos + 16 + 4 > dir.len() {
            return Err("HCPK: каталог обрывается".into());
        }
        let md5: [u8; 16] = dir[pos..pos + 16].try_into().unwrap();
        pos += 16; // MD5
        let flags = u32_at(dir, pos)?;
        pos += 4;

        if offset < HCPK_HEADER_LEN {
            return Err("HCPK: файл перекрывает заголовок".into());
        }

        let blob_len = align16(size)
            .and_then(|aligned| 16u64.checked_add(aligned))
            .ok_or_else(|| "HCPK: слишком большой файл".to_string())?;
        if offset
            .checked_add(blob_len)
            .is_none_or(|end| end > dir_offset)
        {
            return Err("HCPK: файл вне области данных".into());
        }

        files.push(PckFile {
            name,
            offset,
            size,
            md5,
            removal: flags & 0x2 != 0,
            // Бит 0 «encrypted» игнорируем: HCPK шифрует все члены
            // независимо от флага (проверено на реальном пакете).
            encrypted: true,
        });
    }

    // Записи не должны перекрывать друг друга.
    let mut ranges: Vec<(u64, u64)> = files
        .iter()
        .filter(|file| !file.removal)
        .map(|file| {
            (
                file.offset,
                file.size + 16 + align16(file.size).unwrap_or(0),
            )
        })
        .collect();
    ranges.sort_unstable();
    for pair in ranges.windows(2) {
        if pair[1].0 < pair[0].1 {
            return Err("HCPK: записи каталога перекрываются".into());
        }
    }

    Ok(files)
}

fn open_godot(file: &mut File, len: u64) -> Result<PckArchive, String> {
    let version = read_u32(file)?;
    if version > 4 {
        return Err(format!("PCK: неподдерживаемая версия {version}"));
    }
    let major = read_u32(file)?;
    let minor = read_u32(file)?;
    let patch = read_u32(file)?;

    let mut flags = 0u32;
    let mut file_base = 0u64;
    if version >= 2 {
        flags = read_u32(file)?;
        file_base = read_u64(file)?;
    }
    if flags & 1 != 0 {
        return Err("PCK: зашифрованный каталог Godot пока не поддерживается".into());
    }

    if version >= 3 {
        let dir_offset = read_u64(file)?;
        if dir_offset >= len {
            return Err("PCK: каталог вне файла".into());
        }
        file.seek(SeekFrom::Start(dir_offset))
            .map_err(|e| e.to_string())?;
    } else {
        // 16 зарезервированных u32 перед каталогом.
        file.seek(SeekFrom::Current(64))
            .map_err(|e| e.to_string())?;
    }

    let count = read_u32(file)?;
    if count > MAX_ENTRIES {
        return Err("PCK: слишком много файлов".into());
    }
    let mut files = Vec::with_capacity(count.min(MAX_ARCHIVE_ENTRIES as u32) as usize);

    for _ in 0..count {
        let path_len = read_u32(file)? as usize;
        if path_len == 0 || path_len > 1024 * 1024 {
            return Err("PCK: некорректная длина имени".into());
        }
        let mut raw_path = vec![0u8; path_len];
        file.read_exact(&mut raw_path).map_err(|e| e.to_string())?;
        let name = normalize_name(&raw_path)?;

        let ofs = read_u64(file)?;
        let size = read_u64(file)?;
        file.seek(SeekFrom::Current(16))
            .map_err(|e| e.to_string())?; // MD5
        let entry_flags = if version >= 2 { read_u32(file)? } else { 0 };
        let offset = if version >= 2 {
            file_base.saturating_add(ofs)
        } else {
            ofs
        };
        if offset.checked_add(size).is_none_or(|end| end > len) {
            return Err("PCK: файл вне файла".into());
        }

        files.push(PckFile {
            name,
            offset,
            size,
            md5: [0u8; 16],
            removal: entry_flags & 0x2 != 0,
            encrypted: entry_flags & 0x1 != 0,
        });
    }

    Ok(PckArchive {
        format: format!("PCK v{version} ({major}.{minor}.{patch})"),
        files,
        kind: Kind::Godot,
    })
}

fn normalize_name(raw: &[u8]) -> Result<String, String> {
    let end = raw.iter().position(|&byte| byte == 0).unwrap_or(raw.len());
    let name = std::str::from_utf8(&raw[..end])
        .map_err(|_| "PCK: имя файла не в UTF-8 (неверный ключ?)".to_string())?;
    let name = name.strip_prefix("res://").unwrap_or(name);
    let name = name.trim_start_matches('/');
    if name.is_empty() {
        return Err("PCK: пустое имя файла".into());
    }
    Ok(name.to_string())
}

struct CbcDecryptor {
    cipher: Aes256,
    previous: [u8; 16],
}

impl CbcDecryptor {
    fn new(key: &[u8; 32], iv: &[u8; 16]) -> Self {
        Self {
            cipher: Aes256::new(GenericArray::from_slice(key)),
            previous: *iv,
        }
    }

    fn decrypt(&mut self, data: &mut [u8]) {
        debug_assert!(data.len().is_multiple_of(16));
        for chunk in data.chunks_exact_mut(16) {
            let ciphertext: [u8; 16] = chunk.try_into().unwrap();
            let mut block = GenericArray::clone_from_slice(&ciphertext);
            self.cipher.decrypt_block(&mut block);
            for index in 0..16 {
                chunk[index] = block[index] ^ self.previous[index];
            }
            self.previous = ciphertext;
        }
    }
}

fn decrypt_cbc(key: &[u8; 32], iv: &[u8; 16], data: &mut [u8]) -> Result<(), String> {
    if !data.len().is_multiple_of(16) {
        return Err("HCPK: каталог не выровнен по блокам".into());
    }
    CbcDecryptor::new(key, iv).decrypt(data);
    Ok(())
}

fn parse_hex_key(value: &str) -> Result<[u8; 32], String> {
    let value = value.trim();
    if value.len() != 64 {
        return Err(PASSWORD_WRONG.into());
    }
    let mut key = [0u8; 32];
    for (index, chunk) in value.as_bytes().chunks_exact(2).enumerate() {
        let text = std::str::from_utf8(chunk).map_err(|_| PASSWORD_WRONG.to_string())?;
        key[index] = u8::from_str_radix(text, 16).map_err(|_| PASSWORD_WRONG.to_string())?;
    }
    Ok(key)
}

fn align16(value: u64) -> Option<u64> {
    value.checked_add(15).map(|value| value & !15)
}

fn read_u32(reader: &mut impl Read) -> Result<u32, String> {
    let mut bytes = [0u8; 4];
    reader.read_exact(&mut bytes).map_err(|e| e.to_string())?;
    Ok(u32::from_le_bytes(bytes))
}

fn read_u64(reader: &mut impl Read) -> Result<u64, String> {
    let mut bytes = [0u8; 8];
    reader.read_exact(&mut bytes).map_err(|e| e.to_string())?;
    Ok(u64::from_le_bytes(bytes))
}

fn u32_at(data: &[u8], offset: usize) -> Result<u32, String> {
    let bytes = data
        .get(offset..offset + 4)
        .ok_or_else(|| "HCPK: каталог обрывается".to_string())?;
    Ok(u32::from_le_bytes(bytes.try_into().unwrap()))
}

fn u64_at(data: &[u8], offset: usize) -> Result<u64, String> {
    let bytes = data
        .get(offset..offset + 8)
        .ok_or_else(|| "HCPK: каталог обрывается".to_string())?;
    Ok(u64::from_le_bytes(bytes.try_into().unwrap()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes::cipher::{BlockEncrypt, KeyInit};
    use std::fs;
    use std::sync::Mutex;

    /// HCPK-тесты делят глобальный ключ (`keys::set_hcpk`), поэтому
    /// параллельный запуск даёт гонку: один тест выставляет ключ, другой
    /// его сбрасывает. Сериализуем только тесты, работающие с ключом.
    static HCPK_TEST_LOCK: Mutex<()> = Mutex::new(());

    /// Тестовый ключ: в репозитории ключевого материала нет, конфигурация
    /// задаётся через `keys::set_hcpk`.
    const TEST_KEY: [u8; 32] = [0x5a; 32];

    fn put32(data: &mut Vec<u8>, value: u32) {
        data.extend(value.to_le_bytes());
    }

    fn put64(data: &mut Vec<u8>, value: u64) {
        data.extend(value.to_le_bytes());
    }

    fn encrypt_cbc(key: &[u8; 32], iv: &[u8; 16], plain: &[u8]) -> Vec<u8> {
        let cipher = Aes256::new(GenericArray::from_slice(key));
        let padded = align16(plain.len() as u64).unwrap() as usize;
        let mut data = vec![0u8; padded];
        data[..plain.len()].copy_from_slice(plain);
        let mut previous = *iv;
        for chunk in data.chunks_exact_mut(16) {
            for index in 0..16 {
                chunk[index] ^= previous[index];
            }
            let mut block = GenericArray::clone_from_slice(chunk);
            cipher.encrypt_block(&mut block);
            chunk.copy_from_slice(&block);
            previous = chunk.try_into().unwrap();
        }
        data
    }

    fn build_hcpk(path: &Path, corrupt_md5: bool) {
        let entries = [
            ("projects/hello.txt", b"hello hcpk".as_slice()),
            ("../evil.txt", b"must not escape".as_slice()),
        ];
        let file_iv = [0x11u8; 16];
        let mut blobs = Vec::new();
        let mut offsets = Vec::new();

        for (_, content) in entries {
            let offset = HCPK_HEADER_LEN + blobs.len() as u64;
            offsets.push(offset);
            blobs.extend(file_iv);
            blobs.extend(encrypt_cbc(&TEST_KEY, &file_iv, content));
        }

        let dir_offset = HCPK_HEADER_LEN + blobs.len() as u64;
        let mut dir = Vec::new();
        put32(&mut dir, entries.len() as u32);
        for (index, (name, content)) in entries.iter().enumerate() {
            let path = name.as_bytes();
            let padding = (4 - path.len() % 4) % 4;
            let mut md5 = [0u8; 16];
            if index == 0 {
                let mut hasher = Md5::new();
                hasher.update(content);
                md5 = hasher.finalize().into();
                if corrupt_md5 {
                    md5[0] ^= 0xff;
                }
            }
            put32(&mut dir, (path.len() + padding) as u32);
            dir.extend(path);
            dir.extend(std::iter::repeat_n(0u8, padding));
            put64(&mut dir, offsets[index]);
            put64(&mut dir, content.len() as u64);
            dir.extend(md5);
            put32(&mut dir, 0); // флаги
        }

        let dir_iv = [0x22u8; 16];
        let encrypted_dir = encrypt_cbc(&TEST_KEY, &dir_iv, &dir);

        let mut out = Vec::new();
        out.extend(b"HCPK");
        put32(&mut out, 1); // hc_version
        put32(&mut out, 4);
        put32(&mut out, 4);
        put32(&mut out, 7);
        put32(&mut out, 2);
        put32(&mut out, 0);
        put64(&mut out, dir_offset);
        put64(&mut out, dir.len() as u64);
        out.extend(dir_iv);
        out.extend(blobs);
        out.extend(encrypted_dir);
        fs::write(path, out).unwrap();
    }

    fn build_godot_pck(path: &Path) {
        let name = b"res://hello.txt";
        let padding = (4 - name.len() % 4) % 4;
        let header_len = 84u64;
        let entry_len = (4 + name.len() + padding + 8 + 8 + 16) as u64;
        let data_offset = header_len + 4 + entry_len;
        let content = b"hello godot";

        let mut out = Vec::new();
        out.extend(b"GDPC");
        put32(&mut out, 1);
        put32(&mut out, 3);
        put32(&mut out, 5);
        put32(&mut out, 0);
        out.extend([0u8; 64]);
        put32(&mut out, 1); // count
        put32(&mut out, (name.len() + padding) as u32);
        out.extend(name);
        out.extend(std::iter::repeat_n(0u8, padding));
        put64(&mut out, data_offset);
        put64(&mut out, content.len() as u64);
        out.extend([0u8; 16]);
        out.extend(content);
        fs::write(path, out).unwrap();
    }

    #[test]
    fn lists_and_extracts_hcpk() {
        let _key = HCPK_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let pack = tmp.path().join("game.pck");
        build_hcpk(&pack, false);
        crate::keys::set_hcpk(Some(TEST_KEY));

        let listing = list(&pack).unwrap();
        assert!(listing.format.starts_with("HCPK 4.4.7"));
        assert_eq!(listing.total, 2);

        let dest = tmp.path().join("out");
        let count = extract_with_password(&pack, &dest, None, u64::MAX, |_| {}).unwrap();
        assert_eq!(count, 1, "небезопасный путь пропущен");
        assert_eq!(
            fs::read(dest.join("projects/hello.txt")).unwrap(),
            b"hello hcpk"
        );
        assert!(!tmp.path().join("evil.txt").exists());
    }

    #[test]
    fn hcpk_corrupt_md5_is_reported() {
        let _key = HCPK_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let pack = tmp.path().join("game.pck");
        build_hcpk(&pack, true);
        crate::keys::set_hcpk(Some(TEST_KEY));

        // Через общий `extract`: он удаляет частичные файлы при ошибке.
        let error = crate::archive_extract::extract(&pack, &tmp.path().join("out")).unwrap_err();
        assert!(
            error.contains("контрольная сумма"),
            "ожидалась ошибка MD5: {error}"
        );
        assert!(
            !tmp.path().join("out").exists(),
            "ошибка распаковки удаляет частичные файлы"
        );
    }

    #[test]
    fn hcpk_wrong_key_is_reported() {
        let _key = HCPK_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let pack = tmp.path().join("game.pck");
        build_hcpk(&pack, false);
        crate::keys::set_hcpk(None); // ключ не задан: ожидаем запрос пароля

        let error = extract_with_password(
            &pack,
            &tmp.path().join("out"),
            Some(&"00".repeat(32)),
            u64::MAX,
            |_| {},
        )
        .unwrap_err();
        assert_eq!(error, PASSWORD_WRONG);
    }

    #[test]
    fn lists_and_extracts_plain_godot_pck() {
        let tmp = tempfile::tempdir().unwrap();
        let pack = tmp.path().join("game.pck");
        build_godot_pck(&pack);

        let listing = list(&pack).unwrap();
        assert_eq!(listing.format, "PCK v1 (3.5.0)");
        assert_eq!(listing.entries[0].name, "hello.txt");

        let dest = tmp.path().join("out");
        let count = extract_with_password(&pack, &dest, None, u64::MAX, |_| {}).unwrap();
        assert_eq!(count, 1);
        assert_eq!(fs::read(dest.join("hello.txt")).unwrap(), b"hello godot");
    }
}
