use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
    time::{Duration, Instant},
};

use serde::Serialize;

use crate::{
    classify::extension,
    formats::{ArchiveData, ArchiveEntry, MAX_ARCHIVE_ENTRIES},
    paths::safe_relative,
};

/// Состояние распаковки для индикатора прогресса в интерфейсе.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct ExtractProgress {
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub done_files: usize,
    pub total_files: usize,
}

/// Архив зашифрован, а пароль не передан.
pub const PASSWORD_REQUIRED: &str = "archive-password-required";
/// Пароль передан, но не подошёл.
pub const PASSWORD_WRONG: &str = "archive-password-wrong";

/// Извлечение архивов, поддерживаемых нативно: RPA, ZIP, 7z.
pub fn extract(path: &Path, dest: &Path) -> Result<usize, String> {
    extract_with_password(path, dest, None, |_| {})
}

/// То же, что `extract_with_password`, но без пароля; оставлено для
/// существующих вызовов (тесты, простые сценарии).
pub fn extract_with_progress(
    path: &Path,
    dest: &Path,
    progress: impl FnMut(ExtractProgress),
) -> Result<usize, String> {
    extract_with_password(path, dest, None, progress)
}

/// Распаковка с необязательным паролем и колбэком прогресса.
pub fn extract_with_password(
    path: &Path,
    dest: &Path,
    password: Option<&str>,
    mut progress: impl FnMut(ExtractProgress),
) -> Result<usize, String> {
    match extension(path).as_deref() {
        Some("rpa") => {
            let archive = crate::rpa::RpaArchive::open(path)?;
            archive.extract_with_progress(path, dest, &mut progress)
        }
        Some("zip") => extract_zip(path, dest, password, &mut progress),
        Some("7z") => extract_7z(path, dest, password, &mut progress),
        other => Err(format!("распаковка {other:?} не поддерживается")),
    }
}

/// Считает прогресс и ограничивает частоту колбэков.
pub(crate) struct Reporter<'a, F: FnMut(ExtractProgress)> {
    total_bytes: u64,
    total_files: usize,
    done_bytes: u64,
    done_files: usize,
    last: Instant,
    callback: &'a mut F,
}

impl<'a, F: FnMut(ExtractProgress)> Reporter<'a, F> {
    pub(crate) fn new(total_bytes: u64, total_files: usize, callback: &'a mut F) -> Self {
        let mut reporter = Self {
            total_bytes,
            total_files,
            done_bytes: 0,
            done_files: 0,
            last: Instant::now() - Duration::from_secs(1),
            callback,
        };
        reporter.emit();
        reporter
    }

    fn emit(&mut self) {
        (self.callback)(ExtractProgress {
            done_bytes: self.done_bytes,
            total_bytes: self.total_bytes,
            done_files: self.done_files,
            total_files: self.total_files,
        });
    }

    pub(crate) fn add(&mut self, bytes: u64) {
        self.done_bytes += bytes;
        if self.last.elapsed() >= Duration::from_millis(100) {
            self.last = Instant::now();
            self.emit();
        }
    }

    pub(crate) fn file_done(&mut self) {
        self.done_files += 1;
        if self.done_files >= self.total_files || self.last.elapsed() >= Duration::from_millis(100)
        {
            self.last = Instant::now();
            self.emit();
        }
    }

    pub(crate) fn finish(&mut self) {
        self.last = Instant::now();
        self.emit();
    }
}

/// Копирует поток и сообщает о каждом прочитанном куске.
pub(crate) fn copy_reported<R, W, F>(
    reader: &mut R,
    writer: &mut W,
    reporter: &mut Reporter<F>,
) -> io::Result<()>
where
    R: Read + ?Sized,
    W: Write,
    F: FnMut(ExtractProgress),
{
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            return Ok(());
        }
        writer.write_all(&buffer[..read])?;
        reporter.add(read as u64);
    }
}

fn extract_zip(
    path: &Path,
    dest: &Path,
    password: Option<&str>,
    progress: &mut impl FnMut(ExtractProgress),
) -> Result<usize, String> {
    fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;

    let mut total_bytes = 0;
    let mut total_files = 0;
    let mut encrypted = false;
    for index in 0..archive.len() {
        // by_index_raw не расшифровывает запись, поэтому работает и без
        // пароля — по нему и определяем, что архив зашифрован.
        if let Ok(entry) = archive.by_index_raw(index) {
            encrypted |= entry.encrypted();
            if !entry.is_dir() {
                total_bytes += entry.size();
                total_files += 1;
            }
        }
    }
    // Не начинаем распаковку, пока не знаем пароль: иначе в папке
    // останутся недописанные файлы.
    if encrypted && password.is_none() {
        return Err(PASSWORD_REQUIRED.into());
    }

    let mut reporter = Reporter::new(total_bytes, total_files, progress);
    let mut written = 0;

    for index in 0..archive.len() {
        let mut entry = match password {
            Some(password) => match archive.by_index_decrypt(index, password.as_bytes()) {
                Ok(entry) => entry,
                Err(zip::result::ZipError::InvalidPassword) => {
                    return Err(PASSWORD_WRONG.into());
                }
                Err(_) => continue,
            },
            None => match archive.by_index(index) {
                Ok(entry) => entry,
                Err(_) => continue,
            },
        };
        let Ok(name) = entry.name() else {
            continue;
        };
        let Ok(relative) = safe_relative(&name) else {
            continue;
        };
        let target = dest.join(relative);

        if entry.is_dir() {
            fs::create_dir_all(&target).map_err(|e| e.to_string())?;
            continue;
        }

        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut output = File::create(&target).map_err(|e| e.to_string())?;
        if let Err(error) = copy_reported(&mut entry, &mut output, &mut reporter) {
            // ZipCrypto не проверяет пароль сразу: неверный проявляется
            // испорченными данными и ошибкой CRC при чтении.
            if entry.encrypted() && password.is_some() {
                return Err(PASSWORD_WRONG.into());
            }
            return Err(error.to_string());
        }
        reporter.file_done();
        written += 1;
    }

    reporter.finish();
    Ok(written)
}

fn extract_7z(
    path: &Path,
    dest: &Path,
    password: Option<&str>,
    progress: &mut impl FnMut(ExtractProgress),
) -> Result<usize, String> {
    fs::create_dir_all(dest).map_err(|e| e.to_string())?;

    let pwd = sevenz_rust::Password::from(password.unwrap_or(""));
    let mut reader =
        sevenz_rust::SevenZReader::open(path, pwd).map_err(|error| sevenz_error(&error))?;

    let meta = reader.archive();
    let total_files = meta
        .files
        .iter()
        .filter(|entry| !entry.is_directory())
        .count();
    let total_bytes = meta
        .files
        .iter()
        .filter(|entry| !entry.is_directory())
        .map(|entry| entry.size())
        .sum();

    let mut reporter = Reporter::new(total_bytes, total_files, progress);
    let mut written = 0;

    reader
        .for_each_entries(|entry, data| {
            let Ok(relative) = safe_relative(entry.name()) else {
                return Ok(true);
            };
            let target = dest.join(relative);

            if entry.is_directory() {
                fs::create_dir_all(&target)?;
                return Ok(true);
            }

            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut output = File::create(&target)?;
            copy_reported(data, &mut output, &mut reporter)?;
            reporter.file_done();
            written += 1;
            Ok(true)
        })
        .map_err(|error| sevenz_error(&error))?;

    reporter.finish();
    Ok(written)
}

fn sevenz_error(error: &sevenz_rust::Error) -> String {
    match error {
        sevenz_rust::Error::PasswordRequired => PASSWORD_REQUIRED.into(),
        sevenz_rust::Error::MaybeBadPassword(_) => PASSWORD_WRONG.into(),
        other => other.to_string(),
    }
}

/// Список файлов 7z без распаковки — из заголовка архива.
pub fn list_7z(path: &Path) -> Result<ArchiveData, String> {
    let archive = sevenz_rust::Archive::open(path).map_err(|e| e.to_string())?;
    let total = archive.files.len();

    let entries = archive
        .files
        .iter()
        .take(MAX_ARCHIVE_ENTRIES)
        .map(|entry| ArchiveEntry {
            name: entry.name().to_string(),
            size: entry.size(),
            is_dir: entry.is_directory(),
        })
        .collect();

    Ok(ArchiveData {
        format: "7z".into(),
        entries,
        truncated: total > MAX_ARCHIVE_ENTRIES,
        total,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn build_encrypted_zip(path: &Path, password: &str, entries: &[(&str, &[u8])], aes: bool) {
        let file = File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        for (name, data) in entries {
            let options = if aes {
                zip::write::SimpleFileOptions::default()
                    .with_aes_encryption(zip::AesMode::Aes256, password)
            } else {
                use zip::unstable::write::FileOptionsExt;
                zip::write::SimpleFileOptions::default()
                    .with_deprecated_encryption(password.as_bytes())
                    .unwrap()
            };
            writer.start_file::<_, ()>(*name, options).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap();
    }

    fn build_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        for (name, data) in entries {
            writer
                .start_file::<_, ()>(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap();
    }

    #[test]
    fn extracts_zip_with_directories() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("a.zip");
        build_zip(
            &archive,
            &[("dir/note.txt", b"hello"), ("root.txt", b"root")],
        );

        let dest = tmp.path().join("out");
        let count = extract(&archive, &dest).unwrap();
        assert_eq!(count, 2);
        assert_eq!(fs::read(dest.join("dir/note.txt")).unwrap(), b"hello");
        assert_eq!(fs::read(dest.join("root.txt")).unwrap(), b"root");
    }

    #[test]
    fn skips_zip_traversal_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("evil.zip");
        build_zip(&archive, &[("../evil.txt", b"x"), ("ok.txt", b"ok")]);

        let dest = tmp.path().join("out");
        let count = extract(&archive, &dest).unwrap();
        assert_eq!(count, 1);
        assert!(!tmp.path().join("evil.txt").exists());
        assert!(dest.join("ok.txt").exists());
    }

    #[test]
    fn encrypted_zip_asks_for_password() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("secret.zip");
        build_encrypted_zip(
            &archive,
            "s3cret",
            &[("dir/note.txt", b"hello"), ("root.txt", b"root")],
            false,
        );

        let dest = tmp.path().join("out");
        assert_eq!(
            extract_with_password(&archive, &dest, None, |_| {}).unwrap_err(),
            PASSWORD_REQUIRED
        );
        let empty = fs::read_dir(&dest)
            .map(|mut dir| dir.next().is_none())
            .unwrap_or(true);
        assert!(empty, "без пароля ничего не распаковывается");

        assert_eq!(
            extract_with_password(&archive, &dest, Some("wrong"), |_| {}).unwrap_err(),
            PASSWORD_WRONG
        );

        let count = extract_with_password(&archive, &dest, Some("s3cret"), |_| {}).unwrap();
        assert_eq!(count, 2);
        assert_eq!(fs::read(dest.join("dir/note.txt")).unwrap(), b"hello");
    }

    #[test]
    fn encrypted_aes_zip_asks_for_password() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("aes.zip");
        build_encrypted_zip(&archive, "s3cret", &[("note.txt", b"hello")], true);

        let dest = tmp.path().join("out");
        assert_eq!(
            extract_with_password(&archive, &dest, None, |_| {}).unwrap_err(),
            PASSWORD_REQUIRED
        );
        assert_eq!(
            extract_with_password(&archive, &dest, Some("wrong"), |_| {}).unwrap_err(),
            PASSWORD_WRONG
        );
        assert_eq!(
            extract_with_password(&archive, &dest, Some("s3cret"), |_| {}).unwrap(),
            1
        );
        assert_eq!(fs::read(dest.join("note.txt")).unwrap(), b"hello");
    }

    #[test]
    fn encrypted_7z_uses_the_password() {
        use std::process::Command;

        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("note.txt");
        fs::write(&source, b"hello seven zip").unwrap();
        let archive = tmp.path().join("secret.7z");

        let created = Command::new("7z")
            .current_dir(tmp.path())
            .args(["a", "-ps3cret", "-y"])
            .arg(&archive)
            .arg(&source)
            .output();
        let Ok(output) = created else {
            return; // 7z не установлен — тест пропускаем
        };
        if !output.status.success() {
            return;
        }

        let dest = tmp.path().join("out");
        assert_eq!(
            extract_with_password(&archive, &dest, None, |_| {}).unwrap_err(),
            PASSWORD_REQUIRED
        );
        assert_eq!(
            extract_with_password(&archive, &dest, Some("wrong"), |_| {}).unwrap_err(),
            PASSWORD_WRONG
        );
        let count = extract_with_password(&archive, &dest, Some("s3cret"), |_| {}).unwrap();
        assert_eq!(count, 1);
        assert_eq!(fs::read(dest.join("note.txt")).unwrap(), b"hello seven zip");
    }

    #[test]
    fn reports_progress_for_zip() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("a.zip");
        let big = vec![7u8; 300 * 1024];
        build_zip(&archive, &[("dir/note.txt", b"hello"), ("big.bin", &big)]);

        let dest = tmp.path().join("out");
        let mut updates = Vec::new();
        let count =
            extract_with_progress(&archive, &dest, |progress| updates.push(progress)).unwrap();

        assert_eq!(count, 2);
        assert!(!updates.is_empty(), "прогресс должен сообщаться");
        let first = updates.first().unwrap();
        assert_eq!(first.done_bytes, 0);
        assert_eq!(first.total_files, 2);
        let last = updates.last().unwrap();
        assert_eq!(last.done_files, 2);
        assert_eq!(last.done_bytes, last.total_bytes);
        assert!(last.total_bytes >= big.len() as u64);
    }

    #[test]
    #[ignore = "нужен fixture sample.7z"]
    fn extracts_fixture_7z() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let archive = repo.join("fixtures/archives/sample.7z");
        if !archive.exists() {
            return;
        }

        let listing = list_7z(&archive).unwrap();
        assert!(!listing.entries.is_empty());

        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("out");
        let count = extract(&archive, &dest).unwrap();
        assert!(count >= 1);
    }
}
