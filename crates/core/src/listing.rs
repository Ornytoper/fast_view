use std::{
    collections::HashMap,
    fs, io,
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::UNIX_EPOCH,
};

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
            has_subdirs: false,
        });
    }

    // `has_subdirs` сканирует содержимое каждой папки — для каталога с
    // тысячами подпапок это доминирующая часть листинга. Сканируем только
    // реальные папки и параллельно, ограничив число потоков, чтобы не
    // порождать поток на каждую запись.
    let dir_indices: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.is_dir)
        .map(|(index, _)| index)
        .collect();

    let next = AtomicUsize::new(0);
    let results = Mutex::new(HashMap::<usize, bool>::new());
    std::thread::scope(|scope| {
        let thread_count = dir_indices.len().min(num_cpus());
        for _ in 0..thread_count {
            scope.spawn(|| {
                loop {
                    let slot = next.fetch_add(1, Ordering::Relaxed);
                    let Some(&index) = dir_indices.get(slot) else {
                        break;
                    };
                    let path = Path::new(&entries[index].path);
                    results.lock().unwrap().insert(index, has_subdirs(path));
                }
            });
        }
    });

    for (index, value) in results.into_inner().unwrap() {
        entries[index].has_subdirs = value;
    }

    // Ключ сортировки считаем один раз на запись: `to_lowercase()` внутри
    // компаратора давал две аллокации на каждое сравнение.
    let mut keyed: Vec<(bool, String, Entry)> = entries
        .into_iter()
        .map(|entry| (entry.is_dir, entry.name.to_lowercase(), entry))
        .collect();
    keyed.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    Ok(keyed.into_iter().map(|(_, _, entry)| entry).collect())
}

fn num_cpus() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(8)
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
