use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

#[derive(Default)]
pub struct AppState {
    roots: Mutex<Vec<PathBuf>>,
}

impl AppState {
    /// Добавляет канонический путь в список разрешённых и возвращает его.
    pub fn allow(&self, path: &Path) -> PathBuf {
        let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let mut roots = self.roots.lock().unwrap();
        if !roots.contains(&canonical) {
            roots.push(canonical.clone());
        }
        canonical
    }

    pub fn is_allowed(&self, path: &Path) -> bool {
        self.roots
            .lock()
            .unwrap()
            .iter()
            .any(|root| path.starts_with(root))
    }
}
