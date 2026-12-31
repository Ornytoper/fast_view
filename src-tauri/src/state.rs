use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use fastview_core::{
    preview_cache::{CacheKey, PreviewCache},
    render::RenderedPreview,
};

use crate::media_server::MediaServer;
use crate::network::{MountHandle, NetworkManager};

pub const CACHE_BUDGET_BYTES: usize = 32 * 1024 * 1024;

pub struct AppState {
    roots: Mutex<Vec<PathBuf>>,
    current: Mutex<Option<PathBuf>>,
    /// Папка, в которой пользователь в последний раз вырезал файлы
    /// (`Ctrl+X`). Фиксируется бэкендом в момент вырезания — там папка
    /// была текущей и видимой на экране. Вставка переноса разрешает
    /// источник из неё, иначе перенести файл в другую папку было бы
    /// невозможно: после навигации в папку назначения текущей
    /// оказывается уже она, и источник «выпадает» из проверки.
    cut_dir: Mutex<Option<PathBuf>>,
    /// Папка, в которой пользователь в последний раз скопировал файлы
    /// (`Ctrl+C`). Фиксируется бэкендом в момент жеста; вставка
    /// копирования разрешает источники из неё после перехода в папку
    /// назначения (аналогично `cut_dir` для переноса).
    copy_dir: Mutex<Option<PathBuf>>,
    cache: Mutex<PreviewCache>,
    cancel: Mutex<Option<Arc<AtomicBool>>>,
    prefetch_cancel: Mutex<Option<Arc<AtomicBool>>>,
    generation: Arc<AtomicU64>,
    // Sushi-семантика закрытия по повторному Space — только на Linux.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    last_shown: Mutex<Option<PathBuf>>,
    cache_dir: PathBuf,
    office_lock: Arc<Mutex<()>>,
    media: OnceLock<Option<MediaServer>>,
    network: Arc<NetworkManager>,
}

/// Канонизирует путь, если он существует: сравнения `starts_with` везде
/// идут по каноническим путям, а macOS `TMPDIR` — симлинк `/var`.
fn canonical_or_self(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn default_cache_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_CACHE_HOME") {
        return PathBuf::from(dir).join("fastview");
    }
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("fastview")
}

impl Default for AppState {
    fn default() -> Self {
        let cache_dir = default_cache_dir();
        let _ = std::fs::create_dir_all(&cache_dir);

        Self {
            roots: Mutex::new(vec![cache_dir.clone()]),
            current: Mutex::new(None),
            cut_dir: Mutex::new(None),
            copy_dir: Mutex::new(None),
            cache: Mutex::new(PreviewCache::new(CACHE_BUDGET_BYTES)),
            cancel: Mutex::new(None),
            prefetch_cancel: Mutex::new(None),
            generation: Arc::new(AtomicU64::new(0)),
            last_shown: Mutex::new(None),
            cache_dir,
            office_lock: Arc::new(Mutex::new(())),
            media: OnceLock::new(),
            network: Arc::new(NetworkManager::new()),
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
        // Папка на экране и её поддерево всегда разрешены: пользователь
        // видит их в интерфейсе.
        if self.is_in_current(path) {
            return true;
        }
        self.roots
            .lock()
            .unwrap()
            .iter()
            .any(|root| path.starts_with(root))
    }

    /// Все разрешённые предки пути — от самых глубоких к корневым.
    /// Поиск служебных файлов (`System.json` игры) должен подниматься
    /// через ВСЕ посещённые корни: открытая подпапка (`www/img/pictures`)
    /// не должна отрезать путь к ключу расшифровки в корне игры.
    pub fn allowed_ancestors(&self, path: &Path) -> Vec<PathBuf> {
        // Файл может ещё не существовать (превью только запрошено):
        // канонизируем существующего предка, иначе на macOS симлинк
        // /var → /private/var ломает сравнение с каноническими корнями.
        let canonical = match path.canonicalize() {
            Ok(canonical) => canonical,
            Err(_) => {
                let parent = path.parent().and_then(|parent| parent.canonicalize().ok());
                match parent {
                    Some(parent) => parent.join(path.file_name().unwrap_or_default()),
                    None => path.to_path_buf(),
                }
            }
        };
        // Порядок блокировок везде одинаковый: сначала `current`, потом
        // `roots` (иначе возможен дедлок с `is_allowed`).
        let current = self.current.lock().unwrap().clone();
        let roots = self.roots.lock().unwrap();
        let mut matched: Vec<PathBuf> = roots
            .iter()
            .filter(|root| canonical.starts_with(*root))
            .cloned()
            .collect();
        if let Some(current) = current {
            let current = current.canonicalize().unwrap_or(current);
            if canonical.starts_with(&current) {
                matched.push(current);
            }
        }
        matched.sort_by_key(|root| std::cmp::Reverse(root.as_os_str().len()));
        matched.dedup();
        matched
    }

    /// Опасные операции (удаление, переименование, вставка) разрешены
    /// только внутри текущей папки — так compromised webview не может
    /// трогать файлы в ранее посещённых местах.
    pub fn is_in_current(&self, path: &Path) -> bool {
        self.current
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|current| path.starts_with(current))
    }

    /// Запоминает папку, которую сейчас показывает приложение.
    pub fn set_current(&self, path: &Path) {
        *self.current.lock().unwrap() = Some(canonical_or_self(path));
    }

    pub fn current_dir(&self) -> Option<PathBuf> {
        self.current.lock().unwrap().clone()
    }

    /// Фиксирует папку вырезания. Вызывается только из `cut_paths`,
    /// который заранее проверил, что она текущая и все пути в ней.
    pub fn set_cut_dir(&self, dir: &Path) {
        *self.cut_dir.lock().unwrap() = Some(canonical_or_self(dir));
    }

    /// Перенос разрешён из папки, где файлы были вырезаны: она была
    /// текущей в момент жеста `Ctrl+X` и пользователь видел её. Если
    /// бэкенд-жест вырезания ещё не зафиксирован (старое поведение,
    /// например прямой вызов `paste_paths` в тестах), проверяем как
    /// раньше — по текущей папке.
    pub fn cut_source_allowed(&self, path: &Path) -> bool {
        match &*self.cut_dir.lock().unwrap() {
            Some(dir) => path.starts_with(dir),
            None => self.is_in_current(path),
        }
    }

    /// Фиксирует папку копирования. Вызывается только из `copy_paths`,
    /// который заранее проверил, что она текущая и все пути в ней.
    pub fn set_copy_dir(&self, dir: &Path) {
        *self.copy_dir.lock().unwrap() = Some(canonical_or_self(dir));
    }

    /// Источник копирования разрешён, если он лежит в папке последнего
    /// жеста `Ctrl+C`; без жеста — ложь (действует только whitelist).
    pub fn copy_source_allowed(&self, path: &Path) -> bool {
        self.copy_dir
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|dir| path.starts_with(dir))
    }

    /// Нельзя удалить открытую папку и её предков: это сломало бы текущее
    /// состояние. Просто посещённые ранее папки (`roots`) не защищаются.
    pub fn is_protected(&self, path: &Path) -> bool {
        self.current
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|current| current.starts_with(path))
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

    /// Новый запрос префетча отменяет предыдущую пачку, но не превью:
    /// переход на уже готовящегося соседа должен переиспользовать его прокси.
    pub fn begin_prefetch(&self) -> Arc<AtomicBool> {
        let token = Arc::new(AtomicBool::new(false));
        let mut current = self.prefetch_cancel.lock().unwrap();
        if let Some(previous) = current.take() {
            previous.store(true, Ordering::Relaxed);
        }
        *current = Some(token.clone());
        token
    }

    pub fn generation_handle(&self) -> Arc<AtomicU64> {
        self.generation.clone()
    }

    /// Sushi-семантика: Space на уже показанном файле закрывает окно.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn should_close_instead(&self, path: &Path, close_if_shown: bool) -> bool {
        let mut last = self.last_shown.lock().unwrap();

        if close_if_shown && last.as_deref() == Some(path) {
            *last = None;
            return true;
        }

        *last = Some(path.to_path_buf());
        false
    }

    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    pub fn office_lock(&self) -> Arc<Mutex<()>> {
        self.office_lock.clone()
    }

    /// URL для медиа через локальный HTTP-сервер (WebKit не играет видео
    /// с кастомной схемы).
    pub fn media_url(&self, path: &Path) -> Option<String> {
        self.media
            .get_or_init(|| MediaServer::start().ok())
            .as_ref()
            .map(|server| server.url_for(path))
    }

    pub fn network(&self) -> &Arc<NetworkManager> {
        &self.network
    }

    /// Добавляет mount-point сетевого ресурса в whitelist.
    pub fn allow_mount(&self, handle: &MountHandle) {
        // Канонизируем: is_allowed сравнивает канонические пути.
        let point = handle
            .mount_point
            .canonicalize()
            .unwrap_or_else(|_| handle.mount_point.clone());
        let mut roots = self.roots.lock().unwrap();
        if !roots.contains(&point) {
            roots.push(point);
        }
    }

    /// Убирает mount-point из whitelist.
    pub fn remove_mount(&self, mount_point: &Path) {
        let canonical = mount_point
            .canonicalize()
            .unwrap_or_else(|_| mount_point.to_path_buf());
        let mut roots = self.roots.lock().unwrap();
        roots.retain(|root| root != &canonical && root != mount_point);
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
    fn begin_prefetch_cancels_previous() {
        let state = AppState::default();
        let first = state.begin_prefetch();
        let second = state.begin_prefetch();
        assert!(first.load(Ordering::Relaxed));
        assert!(!second.load(Ordering::Relaxed));
    }

    #[test]
    fn begin_preview_does_not_cancel_prefetch() {
        let state = AppState::default();
        let prefetch = state.begin_prefetch();
        let preview = state.begin_preview();
        assert!(!prefetch.load(Ordering::Relaxed));
        assert!(!preview.load(Ordering::Relaxed));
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
    fn second_show_request_closes_the_window() {
        let state = AppState::default();
        let path = Path::new("/tmp/photo.png");

        assert!(!state.should_close_instead(path, false));
        assert!(state.should_close_instead(path, true));

        // После закрытия следующий Space снова открывает.
        assert!(!state.should_close_instead(path, true));
    }

    #[test]
    fn different_file_is_not_closed() {
        let state = AppState::default();
        assert!(!state.should_close_instead(Path::new("/tmp/a.png"), false));
        assert!(!state.should_close_instead(Path::new("/tmp/b.png"), true));
    }

    #[test]
    fn only_the_current_directory_is_protected() {
        let state = AppState::default();
        let tmp = tempfile::tempdir().unwrap();
        let root = state.allow(tmp.path());
        let child = root.join("child");
        let sibling = root.join("other");
        std::fs::create_dir(&child).unwrap();

        state.set_current(&child);
        assert!(state.is_protected(&child), "открытая папка защищена");
        assert!(state.is_protected(&root), "предок открытой папки тоже");
        assert!(!state.is_protected(&sibling), "соседняя папка удаляемая");

        state.set_current(&root);
        assert!(
            !state.is_protected(&child),
            "посещённая папка больше не защищена"
        );
    }

    #[test]
    fn dangerous_operations_only_inside_current_dir() {
        let state = AppState::default();
        let tmp = tempfile::tempdir().unwrap();
        let root = state.allow(tmp.path());
        let current = root.join("current");
        let elsewhere = root.join("elsewhere");
        std::fs::create_dir(&current).unwrap();
        std::fs::create_dir(&elsewhere).unwrap();

        state.set_current(&current);
        assert!(state.is_in_current(&current));
        assert!(state.is_in_current(&current.join("x.txt")));
        assert!(!state.is_in_current(&elsewhere), "соседняя папка защищена");

        state.set_current(&root);
        assert!(state.is_in_current(&elsewhere));
    }

    /// Перенос (cut+paste) разрешён из папки вырезания, а не из текущей:
    /// пользователь вырезает файлы в одной папке и вставляет их в другую.
    #[test]
    fn cut_sources_come_from_cut_dir_not_current() {
        let state = AppState::default();
        let tmp = tempfile::tempdir().unwrap();
        let root = state.allow(tmp.path());
        let from = root.join("out");
        let into = root.join("out").join("111");
        std::fs::create_dir_all(&into).unwrap();

        // Пока вырезание не зафиксировано, действует старое правило.
        state.set_current(&from);
        assert!(state.cut_source_allowed(&from.join("images.rpa")));

        // Ctrl+X фиксирует папку вырезания; пользователь перешёл в 111.
        state.set_cut_dir(&from);
        state.set_current(&into);
        assert!(
            state.cut_source_allowed(&from.join("images.rpa")),
            "источник из папки вырезания разрешён"
        );
        assert!(
            !state.cut_source_allowed(&root.join("elsewhere").join("x.rpa")),
            "чужая папка не разрешена"
        );

        // Вставить скопированное из любого разрешённого корня по-прежнему
        // можно: копирование не разрушает источник.
        assert!(state.is_in_current(&into.join("z.txt")));
    }

    /// Источник копирования разрешён из папки последнего Ctrl+C, а не из
    /// текущей: пользователь копирует в A, переходит в B и вставляет там.
    #[test]
    fn copy_sources_come_from_copy_dir_not_current() {
        let state = AppState::default();
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let from = base.join("from");
        let into = base.join("into");
        let other = base.join("other");
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&into).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let copied = from.join("a.zip");

        state.set_current(&from);
        assert!(state.is_allowed(&copied));
        assert!(!state.copy_source_allowed(&copied));

        state.set_copy_dir(&from);
        state.set_current(&into);
        assert!(
            !state.is_allowed(&copied),
            "после перехода источник вне current"
        );
        assert!(state.copy_source_allowed(&copied));
        assert!(!state.copy_source_allowed(&other.join("b.zip")));

        state.set_copy_dir(&other);
        assert!(
            !state.copy_source_allowed(&copied),
            "новый Ctrl+C меняет папку"
        );
        assert!(state.copy_source_allowed(&other.join("b.zip")));
    }

    #[cfg(unix)]
    #[test]
    fn non_canonical_current_is_matched_against_canonical_sources() {
        let state = AppState::default();
        let tmp = tempfile::tempdir().unwrap();
        // На macOS TMPDIR — симлинк /var → /private/var: берём канонический
        // базовый путь, иначе сам tmp и его symlink выглядят разными путями.
        let base = tmp.path().canonicalize().unwrap();
        let real = base.join("real");
        let from = real.join("from");
        let into = real.join("into");
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&into).unwrap();
        let link = base.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        state.set_current(&link.join("from"));
        state.set_copy_dir(&link.join("from"));
        assert!(state.is_in_current(&from.join("a.txt")));
        state.set_current(&into);
        assert!(state.copy_source_allowed(&from.join("b.txt")));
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

    #[test]
    fn current_subtree_is_previewable_without_whitelist() {
        let state = AppState::default();
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        assert!(
            !state.is_allowed(&base),
            "до навигации посторонняя папка не разрешена"
        );

        // Навигация делает папку текущей — её поддерево можно показывать.
        state.set_current(&base);
        assert!(state.is_allowed(&base));
        assert!(state.is_allowed(&base.join("file.txt")));
        assert!(
            !state.is_allowed(&base.parent().unwrap().join("elsewhere")),
            "соседняя папка остаётся неразрешённой"
        );
    }

    #[test]
    fn allowed_ancestors_prefers_current() {
        let state = AppState::default();
        let tmp = tempfile::tempdir().unwrap();
        let child = tmp.path().join("child");
        std::fs::create_dir(&child).unwrap();

        state.set_current(&child);
        let child_canonical = child.canonicalize().unwrap();
        assert_eq!(
            state.allowed_ancestors(&child).first().cloned(),
            Some(child_canonical.clone())
        );
        assert_eq!(
            state
                .allowed_ancestors(&child.join("file.txt"))
                .first()
                .cloned(),
            Some(child_canonical)
        );
    }

    #[test]
    fn allowed_ancestors_reach_visited_game_root() {
        // Ключ расшифровки RPG Maker может лежать в корне игры, который
        // пользователь открывал раньше: список корней-предков должен
        // подниматься сквозь открытую подпапку.
        let state = AppState::default();
        let game = tempfile::tempdir().unwrap();
        let pictures = game.path().join("www/img/pictures");
        std::fs::create_dir_all(&pictures).unwrap();
        let pictures_canonical = pictures.canonicalize().unwrap();
        let game_canonical = game.path().canonicalize().unwrap();

        state.allow(game.path()); // корень игры был посещён
        state.allow(&pictures); // затем открыли подпапку

        let roots = state.allowed_ancestors(&pictures.join("file.rpgmvp"));
        assert!(roots.contains(&game_canonical), "{roots:?}");
        assert!(roots.contains(&pictures_canonical), "{roots:?}");
        assert!(
            roots[0] == pictures_canonical,
            "самый глубокий первым: {roots:?}"
        );
    }
}
