use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

use notify::{EventKind, RecursiveMode, Watcher};
use tauri::{AppHandle, Emitter};

pub const EVENT_DIR_CHANGED: &str = "dir-changed";

/// Чтение файлов и листинг каталога — это тоже события inotify (Access),
/// но содержимое папки они не меняют. Реагируем только на изменения:
/// создание, удаление, переименование, запись и метаданные. Иначе каждое
/// открытое превью запускает перечитывание папки, а оно само снова
/// «открывает» каталог — получается цикл обновлений.
fn interesting(kind: &EventKind) -> bool {
    !matches!(kind, EventKind::Access(_))
}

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
                if let Ok(event) = result
                    && interesting(&event.kind)
                {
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

#[cfg(test)]
mod tests {
    use super::interesting;
    use notify::event::{
        AccessKind, AccessMode, CreateKind, DataChange, EventKind, ModifyKind, RemoveKind,
        RenameMode,
    };

    #[test]
    fn ignores_read_only_events() {
        assert!(!interesting(&EventKind::Access(AccessKind::Open(
            AccessMode::Any
        ))));
        assert!(!interesting(&EventKind::Access(AccessKind::Read)));
        assert!(!interesting(&EventKind::Access(AccessKind::Close(
            AccessMode::Any
        ))));
    }

    #[test]
    fn reacts_to_real_changes() {
        assert!(interesting(&EventKind::Create(CreateKind::File)));
        assert!(interesting(&EventKind::Remove(RemoveKind::File)));
        assert!(interesting(&EventKind::Modify(ModifyKind::Data(
            DataChange::Any
        ))));
        assert!(interesting(&EventKind::Modify(ModifyKind::Name(
            RenameMode::Any
        ))));
    }
}
