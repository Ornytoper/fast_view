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

/// Извлечение архивов, поддерживаемых нативно: RPA, ZIP, 7z.
pub fn extract(path: &Path, dest: &Path) -> Result<usize, String> {
    extract_with_progress(path, dest, |_| {})
}

/// То же, но с колбэком прогресса (не чаще ~10 раз в секунду).
pub fn extract_with_progress(
    path: &Path,
    dest: &Path,
    mut progress: impl FnMut(ExtractProgress),
) -> Result<usize, String> {
    match extension(path).as_deref() {
        Some("rpa") => {
            let archive = crate::rpa::RpaArchive::open(path)?;
            archive.extract_with_progress(path, dest, &mut progress)
        }
        Some("zip") => extract_zip(path, dest, &mut progress),
        Some("7z") => extract_7z(path, dest, &mut progress),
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
    progress: &mut impl FnMut(ExtractProgress),
) -> Result<usize, String> {
    fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;

    let mut total_bytes = 0;
    let mut total_files = 0;
    for index in 0..archive.len() {
        if let Ok(entry) = archive.by_index(index)
            && !entry.is_dir()
        {
            total_bytes += entry.size();
            total_files += 1;
        }
    }

    let mut reporter = Reporter::new(total_bytes, total_files, progress);
    let mut written = 0;

    for index in 0..archive.len() {
        let Ok(mut entry) = archive.by_index(index) else {
            continue;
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
        copy_reported(&mut entry, &mut output, &mut reporter).map_err(|e| e.to_string())?;
        reporter.file_done();
        written += 1;
    }

    reporter.finish();
    Ok(written)
}

fn extract_7z(
    path: &Path,
    dest: &Path,
    progress: &mut impl FnMut(ExtractProgress),
) -> Result<usize, String> {
    fs::create_dir_all(dest).map_err(|e| e.to_string())?;

    let meta = sevenz_rust::Archive::open(path).map_err(|e| e.to_string())?;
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
    let mut reader = sevenz_rust::SevenZReader::open(path, sevenz_rust::Password::empty())
        .map_err(|e| e.to_string())?;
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
        .map_err(|e| e.to_string())?;

    reporter.finish();
    Ok(written)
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
