# AVI: конечный stream_loop и префетч видео-прокси — план исправления

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** убрать 120-секундное зависание ffmpeg при склейке AVI и сделать листание по AVI без ожидания транскода, заранее готовя прокси соседей ±1 и сохраняя свежие записи в LRU-кэше.

**Architecture:** `video_proxy::transcode_args` получает конечное число повторов вместо `-stream_loop -1`; `ensure_proxy` обновляет mtime при кэш-хите; `AppState` хранит токен отмены текущей префетч-пачки; существующий `prefetch` из `commands.rs` (фронт уже передаёт соседей ±1) дополнительно готовит видео-прокси через `ensure_proxy` с этим токеном. Архитектура H.264-прокси и фронтенд не меняются.

**Tech Stack:** Rust (Tauri 2), `ffmpeg`/`ffprobe`, `std::sync::atomic`, существующий `TRANSCODE_LOCK` и дисковый кэш `~/.cache/fastview/video`.

**Spec:** короткий дизайн согласован в чате 2026-12-21 (вариант B): фикс конечного `-stream_loop`, префетч видео-прокси соседей ±1, обновление mtime при кэш-хите; лимит `MAX_CACHE_BYTES = 512 МиБ` не меняется.

## Global Constraints

- Новых зависимостей не добавлять.
- Лимит видео-кэша `MAX_CACHE_BYTES` остаётся `512 * 1024 * 1024`.
- `-stream_loop -1` не должен попадать в аргументы `ffmpeg` ни для одного файла.
- Превью текущего файла не отменяет префетч (переход на готовящегося соседа должен переиспользовать результат).
- Фронтенд (`src/`) не меняется: `schedulePrefetch` уже передаёт пути соседей ±1 в `prefetch`.
- Обязательные проверки перед сдачей: `npm run check`, `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `npm run build`, `npm run test:ui`.

## Review Focus

- AVI 2.05–5 с (как `a97.avi`): склейка завершается быстро и даёт прокси ~10 с; в аргументах нет `-stream_loop -1`.
- Отмена префетча во время транскода: `ensure_proxy` возвращает `"cancelled"` и не оставляет `.part.mp4`.
- Повторное открытие файла с готовым прокси: mtime прокси обновляется, чтобы `evict` не удалил только что просмотренный файл.
- Переход на соседа, который сейчас префетчится: `begin_preview` не отменяет токен префетча, `preview` дождётся `TRANSCODE_LOCK` и переиспользует готовый прокси.
- Классификация префетча: `.avi`/`.webm` — видео-префетч, `.mp4` — пропуск (прокси не нужен), `.txt`/`.png` — прежний рендер-префетч.

---

### Task 1: Конечное число повторов при склейке коротких клипов

**Files:**
- Modify: `src-tauri/src/video_proxy.rs` (`transcode_args`, `ensure_proxy`, тест-модуль)

**Interfaces:**
- Consumes: `media_duration`, константы `LOOP_DIRECT_SECONDS`, `CONCAT_THRESHOLD_SECONDS`, `CONCAT_TARGET_SECONDS`.
- Produces:
  - `fn concat_repeats_for(duration: f64) -> u32` — число повторов для `-stream_loop`, чтобы суммарная длительность была ≥ `CONCAT_TARGET_SECONDS`; для некорректной длительности возвращает `1`.
  - `pub fn transcode_args(input: &Path, output: &Path, concat_repeats: Option<u32>) -> Vec<String>` — `None` без склейки; `Some(n)` добавляет `-stream_loop n` и `-t 10` (n никогда не `-1`, `CONCAT_TARGET_SECONDS` передаётся через форматирование как раньше).

- [ ] **Step 1: Добавить падающие тесты в `video_proxy.rs`**

В тест-модуле заменить вызов существующего теста `transcode_targets_h264_with_faststart` на `transcode_args(..., None)` и добавить:

```rust
#[test]
fn concat_loop_count_is_finite() {
    let args = transcode_args(Path::new("in.avi"), Path::new("out.mp4"), Some(2)).join(" ");
    assert!(args.contains("-stream_loop 2"), "{args}");
    assert!(!args.contains("-stream_loop -1"), "{args}");
    assert!(args.contains("-t 10"), "{args}");
    assert_eq!(concat_repeats_for(4.0), 2);
    assert_eq!(concat_repeats_for(2.65), 3);
    assert_eq!(concat_repeats_for(4.666_667), 2);
    assert_eq!(concat_repeats_for(0.0), 1);
}

#[test]
fn avi_concat_proxy_completes_with_finite_loops() {
    if !ffmpeg_available() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("loop.avi");
    let made = Command::new("ffmpeg")
        .args([
            "-hide_banner", "-loglevel", "error", "-y",
            "-f", "lavfi", "-i", "testsrc=size=160x120:rate=12:duration=3",
            "-c:v", "mpeg4", "-bf", "2", "-q:v", "5",
        ])
        .arg(&source)
        .status();
    if !made.is_ok_and(|status| status.success()) {
        return;
    }

    let cancel = AtomicBool::new(false);
    let media = ensure_proxy(&source, tmp.path(), &cancel)
        .unwrap()
        .expect("прокси создан");
    assert!(media.loop_hint, "клип 3 с зацикливается");
    let duration = media_duration(&media.path).expect("длительность прокси");
    assert!(duration >= 9.0, "ожидалось ~10 с, получено {duration}");
}

#[test]
fn cancelled_proxy_leaves_no_partial() {
    if !ffmpeg_available() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("clip.avi");
    fs::write(&source, b"RIFF").unwrap();
    let cancel = AtomicBool::new(true);
    let error = ensure_proxy(&source, tmp.path(), &cancel).unwrap_err();
    assert_eq!(error, "cancelled");
    let partials: Vec<_> = fs::read_dir(tmp.path().join("video"))
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .filter(|entry| entry.file_name().to_string_lossy().contains(".part."))
                .collect()
        })
        .unwrap_or_default();
    assert!(partials.is_empty(), "{partials:?}");
}
```

- [ ] **Step 2: Запустить тесты и убедиться, что они не компилируются/падают**

Run: `cargo test -p fastview --lib video_proxy::tests::concat_loop_count_is_finite`
Expected: FAIL — у `transcode_args` ещё старая сигнатура / нет `concat_repeats_for`.

- [ ] **Step 3: Реализовать `concat_repeats_for` и обновить `transcode_args`/`ensure_proxy`**

В `video_proxy.rs`:

```rust
fn concat_repeats_for(duration: f64) -> u32 {
    if !duration.is_finite() || duration <= 0.0 {
        return 1;
    }
    ((CONCAT_TARGET_SECONDS / duration).ceil() as u32)
        .saturating_sub(1)
        .max(1)
}
```

`transcode_args` принимает `concat_repeats: Option<u32>`; если `Some(repeats)` — дописывает в начало `-stream_loop repeats` (вместо `-1`) и в конец `-t 10`; если `None` — без них.

В `ensure_proxy` заменить `let concat = ...bool` на:

```rust
let concat_repeats = loop_hint
    .then(|| {
        duration
            .filter(|d| *d > LOOP_DIRECT_SECONDS + 0.05 && *d < CONCAT_THRESHOLD_SECONDS)
            .map(concat_repeats_for)
    })
    .flatten();
```

и вызывать `.args(transcode_args(source, &partial, concat_repeats))`.

- [ ] **Step 4: Прогнать тесты `video_proxy`**

Run: `cargo test -p fastview --lib video_proxy::tests`
Expected: PASS, включая `short_source_is_concatenated_for_smooth_looping` и `avi_concat_proxy_completes_with_finite_loops`.

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/video_proxy.rs
git commit -m "fix: use finite stream loop count when concatenating short clips"
```

---

### Task 2: Обновлять mtime прокси при кэш-хите

**Files:**
- Modify: `src-tauri/src/video_proxy.rs` (`ensure_proxy`, тест-модуль)

**Interfaces:**
- Consumes: `VIDEO_PROXY_VERSION`, `file_key`, `ensure_proxy`.
- Produces: приватная `fn touch(path: &Path)` — пытается обновить mtime файла на текущее время, ошибки игнорирует.

- [ ] **Step 1: Добавить падающий тест**

```rust
#[test]
fn cache_hit_refreshes_proxy_mtime() {
    if !ffmpeg_available() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("clip.avi");
    fs::write(&source, b"RIFF").unwrap();
    let dir = tmp.path().join("video");
    fs::create_dir_all(&dir).unwrap();
    let target = dir.join(format!("{VIDEO_PROXY_VERSION}-{}.mp4", file_key(&source)));
    fs::write(&target, b"x").unwrap();
    fs::File::options()
        .write(true)
        .open(&target)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH)
        .unwrap();

    let cancel = AtomicBool::new(false);
    let media = ensure_proxy(&source, tmp.path(), &cancel).unwrap().unwrap();
    assert_eq!(media.path, target);
    let modified = fs::metadata(&target).unwrap().modified().unwrap();
    assert!(modified > SystemTime::UNIX_EPOCH, "mtime не обновлён");
}
```

- [ ] **Step 2: Запустить тест и убедиться, что он падает**

Run: `cargo test -p fastview --lib video_proxy::tests::cache_hit_refreshes_proxy_mtime`
Expected: FAIL — `modified > UNIX_EPOCH` ложно (mtime остался эпохой).

- [ ] **Step 3: Реализовать `touch` и вызывать при попадании в кэш**

```rust
fn touch(path: &Path) {
    if let Ok(file) = fs::File::open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
}
```

В `ensure_proxy` в обеих ветках `if target.exists()` (до блокировки и после взятия `TRANSCODE_LOCK`) перед возвратом `ProxyMedia` вызвать `touch(&target)`.

- [ ] **Step 4: Прогнать тесты**

Run: `cargo test -p fastview --lib video_proxy::tests`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/video_proxy.rs
git commit -m "fix: refresh video proxy cache timestamp on hit"
```

---

### Task 3: Токен отмены префетч-пачки в `AppState`

**Files:**
- Modify: `src-tauri/src/state.rs` (`AppState`, `Default`, методы, тест-модуль)

**Interfaces:**
- Consumes: `Arc`, `AtomicBool`, `Mutex`.
- Produces:
  - поле `prefetch_cancel: Mutex<Option<Arc<AtomicBool>>>` в `AppState`;
  - `pub fn begin_prefetch(&self) -> Arc<AtomicBool>` — создаёт новый токен, отменяет предыдущий (`store(true)`), сохраняет новый, возвращает его копию. `generation` не меняет и токен `cancel` (превью) не трогает.

- [ ] **Step 1: Добавить падающие тесты в `state.rs`**

```rust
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
```

- [ ] **Step 2: Запустить и убедиться, что тесты не компилируются**

Run: `cargo test -p fastview --lib state::tests::begin_prefetch_cancels_previous`
Expected: FAIL — метода `begin_prefetch` нет.

- [ ] **Step 3: Реализовать поле и метод**

Добавить в `AppState` поле `prefetch_cancel: Mutex<Option<Arc<AtomicBool>>>`, инициализировать `Mutex::new(None)` в `Default`. Метод:

```rust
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
```

- [ ] **Step 4: Прогнать тесты**

Run: `cargo test -p fastview --lib state::tests`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/state.rs
git commit -m "feat: cancel previous prefetch batch on new prefetch"
```

---

### Task 4: Готовить видео-прокси соседей в `prefetch`

**Files:**
- Modify: `src-tauri/src/commands.rs` (`prefetch`, `is_prefetchable` → `prefetch_class`, тест-модуль)

**Interfaces:**
- Consumes: `state.begin_prefetch()`, `state.generation_handle()`, `state.cached`, `state.cache_dir()`, `video_proxy::needs_proxy`, `video_proxy::ensure_proxy`.
- Produces:
  - `enum PrefetchClass { Render, Video }` (внутри модуля `commands.rs`);
  - `fn prefetch_class(path: &Path) -> Option<PrefetchClass>` — `Text | Image | Table => Some(Render)`, `Video` при `video_proxy::needs_proxy(path) => Some(Video)`, остальное `None`;
  - `prefetch` в начале вызывает `let prefetch_cancel = state.begin_prefetch();`, для видео-задач в `spawn_blocking` вызывает `video_proxy::ensure_proxy(&path, &prefetch_cache, &prefetch_cancel)` и игнорирует ошибку (в т.ч. `"cancelled"`).

- [ ] **Step 1: Обновить импорт тест-модуля и тест классификации префетча**

В `use super::{...}` тест-модуля заменить `is_prefetchable` на `prefetch_class, PrefetchClass`. Заменить `prefetchable_is_light_formats_only` на:

```rust
#[test]
fn prefetch_class_accepts_rendered_formats_and_video_proxies() {
    let tmp = tempfile::tempdir().unwrap();

    let text = tmp.path().join("note.txt");
    std::fs::write(&text, "hello").unwrap();
    assert_eq!(prefetch_class(&text), Some(PrefetchClass::Render));

    let png = tmp.path().join("pixel.png");
    std::fs::write(&png, b"\x89PNG\r\n\x1a\n").unwrap();
    assert_eq!(prefetch_class(&png), Some(PrefetchClass::Render));

    for name in ["clip.avi", "clip.webm"] {
        let path = tmp.path().join(name);
        std::fs::write(&path, b"RIFF").unwrap();
        assert_eq!(prefetch_class(&path), Some(PrefetchClass::Video), "{name}");
    }

    for name in ["doc.docx", "movie.mp4", "archive.zip", "font.ttf"] {
        let path = tmp.path().join(name);
        std::fs::write(&path, b"PK\x03\x04").unwrap();
        assert_eq!(prefetch_class(&path), None, "{name} не предзагружается");
    }
}
```

- [ ] **Step 2: Запустить тест и убедиться, что он не компилируется**

Run: `cargo test -p fastview --lib commands::tests::prefetch_class_accepts_rendered_formats_and_video_proxies`
Expected: FAIL — нет `prefetch_class`/`PrefetchClass`.

- [ ] **Step 3: Реализовать `prefetch_class` и видео-ветку `prefetch`**

Заменить `is_prefetchable` на:

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PrefetchClass {
    Render,
    Video,
}

fn prefetch_class(path: &Path) -> Option<PrefetchClass> {
    use fastview_core::classify::FileKind;
    let head = read_head(path, 8192).ok()?;
    match fastview_core::classify::classify(path, &head, false).kind {
        FileKind::Text | FileKind::Image | FileKind::Table => Some(PrefetchClass::Render),
        FileKind::Video if video_proxy::needs_proxy(path) => Some(PrefetchClass::Video),
        _ => None,
    }
}
```

В `prefetch`:

1. В начале функции: `let prefetch_cancel = state.begin_prefetch();`.
2. При отборе путей: для `Some(PrefetchClass::Video)` класть путь в `video_jobs: Vec<PathBuf>`; для `Some(PrefetchClass::Render)` — как сейчас в `jobs` (с проверкой `state.cached` и ключом). Если оба списка пусты — `return Ok(())`.
3. В `spawn_blocking` после рендер-джобов (или в общем цикле с отдельными ветками): для каждого `path` из `video_jobs`, если `!prefetch_cancel.load(Ordering::Relaxed)`, вызвать `let _ = video_proxy::ensure_proxy(&path, &prefetch_cache, &prefetch_cancel);`. Порядок: сначала `video_jobs`, затем `jobs` не критичен; важно проверять токен перед стартом каждого файла.

- [ ] **Step 4: Прогнать тесты `commands` и весь workspace**

Run: `cargo test --workspace`
Expected: PASS (все прежние + новые тесты).

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/commands.rs
git commit -m "feat: prefetch video proxies for neighbouring files"
```

---

### Task 5: Общая проверка и ручной прогон на реальных AVI

**Files:**
- Modify: нет (только проверка)

- [ ] **Step 1: Полный набор проверок**

Run:
```bash
npm run check
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm run build
npm run test:ui
```
Expected: все команды завершаются с кодом 0; UI-тесты — столько же `OK`, сколько до изменений (44).

- [ ] **Step 2: Ручная проверка на папке `~/temp/out/111/images/animations`**

Собрать бинарник (`npm run tauri build -- --no-bundle` или `cargo build --release`), запустить с `FASTVIEW_DEBUG_LOG=/tmp/fv-avi.log` и `FASTVIEW_DIR=~/temp/out/111/images/animations`.
Проверить:
- открытие `a45.avi`, `a97.avi`, `a102.avi` — `ui: video playing` в логе через ~1–2 с (не через 120 с), в `~/.cache/fastview/video` нет оставшихся `.part.mp4`;
- листание стрелками по соседним AVI (`a95 → a96 → a97`): после 180 мс префетча следующий файл открывается из готового прокси, без длительного спиннера;
- в кэше `v2-*.mp4` mtime недавно просмотренных файлов свежее старых.

- [ ] **Step 3: Commit (если ручной прогон что-то выявил и потребовал правок — отдельным коммитом; иначе коммит не нужен)**

План готов к исполнению.
