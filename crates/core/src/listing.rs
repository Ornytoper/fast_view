use std::{fs, io, path::Path, time::UNIX_EPOCH};

use serde::Serialize;

use crate::classify::extension;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified_ms: Option<u64>,
    pub ext: Option<String>,
    pub has_subdirs: bool,
}

const MAX_SUBDIR_SCAN: usize = 500;

fn has_subdirs(path: &Path) -> bool {
    let Ok(entries) = fs::read_dir(path) else {
        return false;
    };
    entries
        .take(MAX_SUBDIR_SCAN)
        .any(|entry| entry.is_ok_and(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir())))
}

pub fn list_dir(dir: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();

    for item in fs::read_dir(dir)? {
        let Ok(item) = item else { continue };
        let path = item.path();
        let Ok(file_type) = item.file_type() else {
            continue;
        };

        // Для симлинков берём метаданные цели, ошибку — как есть.
        let meta = fs::metadata(&path).or_else(|_| item.metadata()).ok();
        let is_dir = meta
            .as_ref()
            .map(|m| m.is_dir())
            .unwrap_or(file_type.is_dir());
        let size = meta
            .as_ref()
            .map(|m| if m.is_file() { m.len() } else { 0 })
            .unwrap_or(0);
        let modified_ms = meta
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64);

        entries.push(Entry {
            name: item.file_name().to_string_lossy().into_owned(),
            path: path.to_string_lossy().into_owned(),
            is_dir,
            size,
            modified_ms,
            ext: extension(&path),
            has_subdirs: is_dir && has_subdirs(&path),
        });
    }

    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_directories_with_children() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("with-child")).unwrap();
        std::fs::create_dir(tmp.path().join("with-child/nested")).unwrap();
        std::fs::create_dir(tmp.path().join("leaf")).unwrap();
        std::fs::write(tmp.path().join("leaf/file.txt"), b"x").unwrap();

        let entries = list_dir(tmp.path()).unwrap();
        let with_child = entries
            .iter()
            .find(|entry| entry.name == "with-child")
            .unwrap();
        let leaf = entries.iter().find(|entry| entry.name == "leaf").unwrap();

        assert!(with_child.has_subdirs);
        assert!(!leaf.has_subdirs);
    }

    #[test]
    fn dirs_come_first() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("zdir")).unwrap();
        std::fs::write(tmp.path().join("afile.txt"), b"x").unwrap();

        let entries = list_dir(tmp.path()).unwrap();
        assert!(entries[0].is_dir);
        assert_eq!(entries[0].name, "zdir");
        assert_eq!(entries[1].name, "afile.txt");
    }
}
