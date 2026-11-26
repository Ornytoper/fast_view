use std::{
    fs::{self, File},
    io,
    path::Path,
};

use crate::{
    classify::extension,
    formats::{ArchiveData, ArchiveEntry, MAX_ARCHIVE_ENTRIES},
    paths::safe_relative,
};

/// Извлечение архивов, поддерживаемых нативно: RPA, ZIP, 7z.
pub fn extract(path: &Path, dest: &Path) -> Result<usize, String> {
    match extension(path).as_deref() {
        Some("rpa") => crate::rpa::RpaArchive::open(path)?.extract(path, dest),
        Some("zip") => extract_zip(path, dest),
        Some("7z") => extract_7z(path, dest),
        other => Err(format!("распаковка {other:?} не поддерживается")),
    }
}

fn extract_zip(path: &Path, dest: &Path) -> Result<usize, String> {
    fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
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
        io::copy(&mut entry, &mut output).map_err(|e| e.to_string())?;
        written += 1;
    }

    Ok(written)
}

fn extract_7z(path: &Path, dest: &Path) -> Result<usize, String> {
    fs::create_dir_all(dest).map_err(|e| e.to_string())?;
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
            io::copy(data, &mut output)?;
            written += 1;
            Ok(true)
        })
        .map_err(|e| e.to_string())?;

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
