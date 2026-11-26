use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

use notify::{RecursiveMode, Watcher};
use tauri::{AppHandle, Emitter};

pub const EVENT_DIR_CHANGED: &str = "dir-changed";

/// Следит ровно за одной открытой папкой и шлёт `dir-changed` при изменениях.
#[derive(Default)]
pub struct DirWatcher {
    watcher: Mutex<Option<notify::RecommendedWatcher>>,
    current: Mutex<Option<PathBuf>>,
}

impl DirWatcher {
    pub fn watch(&self, app: &AppHandle, dir: &Path) -> Result<(), String> {
        {
            let current = self.current.lock().unwrap();
            if current.as_deref() == Some(dir) {
                return Ok(());
            }
        }

        let app = app.clone();
        let mut watcher =
            notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
                if result.is_ok() {
                    let _ = app.emit(EVENT_DIR_CHANGED, ());
                }
            })
            .map_err(|e| e.to_string())?;

        watcher
            .watch(dir, RecursiveMode::NonRecursive)
            .map_err(|e| e.to_string())?;

        *self.watcher.lock().unwrap() = Some(watcher);
        *self.current.lock().unwrap() = Some(dir.to_path_buf());
        Ok(())
    }
}
