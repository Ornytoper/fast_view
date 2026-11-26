use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use fastview_core::{
    preview_cache::{CacheKey, PreviewCache},
    render::RenderedPreview,
};

pub const CACHE_BUDGET_BYTES: usize = 32 * 1024 * 1024;

pub struct AppState {
    roots: Mutex<Vec<PathBuf>>,
    cache: Mutex<PreviewCache>,
    cancel: Mutex<Option<Arc<AtomicBool>>>,
    generation: Arc<AtomicU64>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            roots: Mutex::new(Vec::new()),
            cache: Mutex::new(PreviewCache::new(CACHE_BUDGET_BYTES)),
            cancel: Mutex::new(None),
            generation: Arc::new(AtomicU64::new(0)),
        }
    }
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

    pub fn cached(&self, key: &CacheKey) -> Option<RenderedPreview> {
        self.cache.lock().unwrap().get(key)
    }

    pub fn store(&self, key: CacheKey, value: RenderedPreview) {
        self.cache.lock().unwrap().insert(key, value);
    }

    /// Новое превью отменяет предыдущее и поднимает поколение запросов.
    pub fn begin_preview(&self) -> Arc<AtomicBool> {
        let token = Arc::new(AtomicBool::new(false));
        let mut current = self.cancel.lock().unwrap();
        if let Some(previous) = current.take() {
            previous.store(true, Ordering::Relaxed);
        }
        *current = Some(token.clone());
        self.generation.fetch_add(1, Ordering::SeqCst);
        token
    }

    pub fn generation_handle(&self) -> Arc<AtomicU64> {
        self.generation.clone()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::*;

    #[test]
    fn begin_preview_cancels_previous() {
        let state = AppState::default();
        let first = state.begin_preview();
        let second = state.begin_preview();

        assert!(first.load(Ordering::Relaxed));
        assert!(!second.load(Ordering::Relaxed));
    }

    #[test]
    fn generation_grows() {
        let state = AppState::default();
        let handle = state.generation_handle();
        assert_eq!(handle.load(Ordering::SeqCst), 0);
        state.begin_preview();
        state.begin_preview();
        assert_eq!(handle.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn roots_whitelist_children_only() {
        let state = AppState::default();
        let tmp = tempfile::tempdir().unwrap();
        let root = state.allow(tmp.path());
        let child = root.join("child.txt");

        assert!(state.is_allowed(&root));
        assert!(state.is_allowed(&child));
        assert!(!state.is_allowed(Path::new("/definitely/not/allowed")));
    }
}
