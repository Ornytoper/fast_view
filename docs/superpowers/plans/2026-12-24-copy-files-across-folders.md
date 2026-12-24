# Копирование файлов между папками — план исправления

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `Ctrl+C` в одной папке → переход в другую папку → `Ctrl+V` должен копировать выбранные файлы/папки так же, как в обычном файловом менеджере, не требуя, чтобы папка-источник была в whitelist.

**Architecture:** жест `Ctrl+C` фиксируется в бэкенде новой командой `copy_paths` (по аналогии с `cut_paths` для `Ctrl+X`): она проверяет, что все источники лежат в текущей папке, и запоминает её в `AppState::copy_dir`. При вставке `paste_paths` для копирования разрешает источники внутри `copy_dir` (и, как раньше, внутри whitelist), а назначение по-прежнему обязано быть текущей папкой. Whitelist навигацией не расширяется — модель безопасности ADR 0002 сохраняется.

**Tech Stack:** Rust/Tauri 2 (`src-tauri/src/state.rs`, `commands.rs`, `lib.rs`), SvelteKit 5 + TypeScript (`src/lib/api.ts`, `src/routes/+page.svelte`), UI-тесты Playwright-стенда (`tests/ui/*.mjs`).

**Spec:** запрос пользователя в чате 2026-12-24: поведение копирования должно совпадать с обычным файловым менеджером. Диагноз: `Ctrl+C` не доходит до бэкенда, а `paste_paths` проверяет источник через `state.is_allowed` (только `current` или `roots`), поэтому после перехода в папку назначения папка-источник «выпадает» из проверки.

## Global Constraints

- Новых зависимостей не добавлять.
- Навигация (`list_dir`) и `open-request` не добавляют папки в whitelist (`roots`) — правило ADR 0002 §1 сохраняется.
- Папка назначения при вставке обязана быть текущей (`is_in_current`), как и раньше.
- Копирование не разрушает источник: исходный файл/папка остаётся на месте.
- Поведение и тексты ошибок `Ctrl+X` / `cut_paths` не меняются.
- Источник копирования разрешён, если он внутри последней папки жеста `Ctrl+C` (`copy_dir`) или внутри whitelist (`roots`) — последнее сохраняет прежнее поведение для уже разрешённых корней.
- Пустой список путей в `copy_paths` — no-op, `copy_dir` не меняется.
- Обязательные проверки перед сдачей: `npm run check`, `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `npm run build`, `npm run test:ui`.

## Review Focus

- `Ctrl+C` в не-whitelist папке A → переход в папку B → `Ctrl+V`: файл копируется в B, исходник и его содержимое остаются в A.
- Новый жест `Ctrl+C` в папке C заменяет `copy_dir`: после этого старые пути из A отклоняются с `path outside opened folder`.
- Повторная вставка копирования в B, а затем в C работает без нового `Ctrl+C` (буфер копирования не очищается после вставки, `copy_dir` сохраняется).
- `Ctrl+X` → переход → `Ctrl+V` работает как раньше; назначение вне текущей папки по-прежнему отклоняется сообщением «вставлять можно только в открытую папку».
- Фронтенд: `Ctrl+C` вызывает бэкенд-команду `copy_paths`, а `Ctrl+V` после перехода в другую папку передаёт исходные пути и новую `destDir` с `cut: false`.

---

### Task 1: Бэкенд — запоминать папку копирования и разрешать её источники при вставке

**Files:**
- Modify: `src-tauri/src/state.rs` (поле `copy_dir`, методы `set_copy_dir`, `copy_source_allowed`, тесты)
- Modify: `src-tauri/src/commands.rs` (`copy_paths`, общий `record_clipboard_dir`, выделение `paste_sources`, тесты)
- Modify: `src-tauri/src/lib.rs` (регистрация `commands::copy_paths`)

**Interfaces:**
- Consumes: существующие `AppState::is_allowed`, `is_in_current`, `cut_source_allowed`, `set_cut_dir`, `current_dir`, `allowed_path`, `transfer_paths`.
- Produces:
  - `AppState::set_copy_dir(&self, dir: &Path)`
  - `AppState::copy_source_allowed(&self, path: &Path) -> bool` — истина, если путь лежит под последней папкой `Ctrl+C`; при `None` — ложь.
  - `#[tauri::command] pub fn copy_paths(state: State<'_, AppState>, paths: Vec<String>) -> Result<(), String>`
  - `fn record_clipboard_dir(state: &AppState, paths: &[String], cut: bool) -> Result<(), String>` (private)
  - `fn paste_sources(state: &AppState, paths: &[String], cut: bool) -> Result<Vec<PathBuf>, String>` (private)

- [ ] **Step 1: Написать падающие тесты**

В `src-tauri/src/state.rs` в `mod tests` добавить:

```rust
    /// Источник копирования разрешён из папки последнего Ctrl+C, а не из
    /// текущей: пользователь копирует в A, переходит в B и вставляет там.
    #[test]
    fn copy_sources_come_from_copy_dir_not_current() {
        let state = AppState::default();
        let tmp = tempfile::tempdir().unwrap();
        let from = tmp.path().join("from");
        let into = tmp.path().join("into");
        let other = tmp.path().join("other");
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&into).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let copied = from.join("a.zip");

        state.set_current(&from);
        assert!(state.is_allowed(&copied));
        assert!(!state.copy_source_allowed(&copied));

        state.set_copy_dir(&from);
        state.set_current(&into);
        assert!(!state.is_allowed(&copied), "после перехода источник вне current");
        assert!(state.copy_source_allowed(&copied));
        assert!(!state.copy_source_allowed(&other.join("b.zip")));

        state.set_copy_dir(&other);
        assert!(!state.copy_source_allowed(&copied), "новый Ctrl+C меняет папку");
        assert!(state.copy_source_allowed(&other.join("b.zip")));
    }
```

В `src-tauri/src/commands.rs` в `mod tests` расширить импорт из `super`:

```rust
    use super::{
        AppState, PrefetchClass, canonical_future_path, choose_initial_dir, cli, copy_recursive,
        paste_sources, prefetch_class, record_clipboard_dir, sanitize_name, transfer_paths,
        unique_target,
    };
```

и добавить тесты:

```rust
    /// Регрессия: Ctrl+C в папке без whitelist → переход в другую папку →
    /// вставка должен копировать файл, оставляя источник на месте.
    #[test]
    fn copy_from_previous_folder_passes_paste_validation() {
        let tmp = tempfile::tempdir().unwrap();
        let from = tmp.path().join("from");
        let into = tmp.path().join("into");
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&into).unwrap();
        let file = from.join("a.txt");
        std::fs::write(&file, b"copy-me").unwrap();
        let paths = vec![file.to_string_lossy().into_owned()];

        let state = AppState::default();
        state.set_current(&from);
        record_clipboard_dir(&state, &paths, false).unwrap();
        state.set_current(&into);

        // Без жеста Ctrl+C источник вне whitelist отклоняется, как раньше.
        let bare = AppState::default();
        bare.set_current(&into);
        assert_eq!(
            paste_sources(&bare, &paths, false).unwrap_err(),
            "path outside opened folder"
        );

        let sources = paste_sources(&state, &paths, false).unwrap();
        let created = transfer_paths(&into, &sources, false).unwrap();
        assert_eq!(
            created,
            vec![into.join("a.txt").to_string_lossy().into_owned()]
        );
        assert!(file.exists(), "источник остаётся на месте");
        assert_eq!(std::fs::read(into.join("a.txt")).unwrap(), b"copy-me");
    }

    /// Новый Ctrl+C в другой папке заменяет папку копирования: старые
    /// источники из первой папки больше не разрешены.
    #[test]
    fn new_copy_gesture_replaces_copy_source() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        let c = tmp.path().join("c");
        for dir in [&a, &b, &c] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let from_a = a.join("a.txt");
        let from_c = c.join("c.txt");
        std::fs::write(&from_a, b"a").unwrap();
        std::fs::write(&from_c, b"c").unwrap();
        let paths_a = vec![from_a.to_string_lossy().into_owned()];
        let paths_c = vec![from_c.to_string_lossy().into_owned()];

        let state = AppState::default();
        state.set_current(&a);
        record_clipboard_dir(&state, &paths_a, false).unwrap();
        state.set_current(&c);
        record_clipboard_dir(&state, &paths_c, false).unwrap();
        state.set_current(&b);

        assert_eq!(
            paste_sources(&state, &paths_a, false).unwrap_err(),
            "path outside opened folder",
            "старая папка копирования больше не разрешена"
        );
        assert!(paste_sources(&state, &paths_c, false).is_ok());
    }
```

- [ ] **Step 2: Убедиться, что тесты не компилируются/падают**

Run: `cargo test -p fastview copy_sources_come_from_copy_dir_not_current`

Expected: ошибка компиляции `no method named copy_source_allowed` / `cannot find function record_clipboard_dir` — RED.

- [ ] **Step 3: Реализовать состояние в `src-tauri/src/state.rs`**

В `struct AppState` рядом с `cut_dir`:

```rust
    /// Папка, в которой пользователь в последний раз скопировал файлы
    /// (`Ctrl+C`). Фиксируется бэкендом в момент жеста; вставка
    /// копирования разрешает источники из неё после перехода в папку
    /// назначения (аналогично `cut_dir` для переноса).
    copy_dir: Mutex<Option<PathBuf>>,
```

В `impl Default for AppState` инициализировать `copy_dir: Mutex::new(None),`.

После `set_cut_dir` добавить:

```rust
    /// Фиксирует папку копирования. Вызывается только из `copy_paths`,
    /// который заранее проверил, что она текущая и все пути в ней.
    pub fn set_copy_dir(&self, dir: &Path) {
        *self.copy_dir.lock().unwrap() = Some(dir.to_path_buf());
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
```

- [ ] **Step 4: Реализовать команды в `src-tauri/src/commands.rs`**

Заменить тело `cut_paths` на вызов общей функции и добавить `copy_paths` рядом:

```rust
/// Фиксирует жест копирования/вырезания (`Ctrl+C`/`Ctrl+X`): запоминает
/// в бэкенде папку, в которой он был сделан. Вставка затем разрешает
/// источники из этой папки, даже если пользователь уже перешёл в папку
/// назначения — иначе скопировать/перенести файл в другую папку нельзя.
fn record_clipboard_dir(
    state: &AppState,
    paths: &[String],
    cut: bool,
) -> Result<(), String> {
    for raw in paths {
        let source = allowed_path(state, Path::new(raw))?;
        if !state.is_in_current(&source) {
            let verb = if cut { "вырезать" } else { "копировать" };
            return Err(format!(
                "{}: {verb} можно только внутри открытой папки",
                source.display()
            ));
        }
    }
    if paths.is_empty() {
        return Ok(());
    }
    let current = state
        .current_dir()
        .ok_or_else(|| "нет открытой папки".to_string())?;
    if cut {
        state.set_cut_dir(&current);
    } else {
        state.set_copy_dir(&current);
    }
    Ok(())
}

#[tauri::command]
pub fn cut_paths(state: State<'_, AppState>, paths: Vec<String>) -> Result<(), String> {
    record_clipboard_dir(&state, &paths, true)
}

#[tauri::command]
pub fn copy_paths(state: State<'_, AppState>, paths: Vec<String>) -> Result<(), String> {
    record_clipboard_dir(&state, &paths, false)
}
```

Перед `paste_paths` добавить проверку источников:

```rust
/// Проверяет источники вставки. Назначение и `is_in_current(dest)`
/// проверяет `paste_paths`; здесь:
/// - cut: источник в whitelist и в папке последнего Ctrl+X;
/// - copy: источник в whitelist или в папке последнего Ctrl+C.
fn paste_sources(
    state: &AppState,
    paths: &[String],
    cut: bool,
) -> Result<Vec<PathBuf>, String> {
    let mut sources = Vec::new();
    for raw in paths {
        let source = Path::new(raw).canonicalize().map_err(|e| e.to_string())?;
        if cut {
            if !state.is_allowed(&source) {
                return Err("path outside opened folder".into());
            }
            if !state.cut_source_allowed(&source) {
                return Err(format!(
                    "{}: перемещать можно только файлы, вырезанные в открытой папке",
                    source.display()
                ));
            }
        } else if !state.is_allowed(&source) && !state.copy_source_allowed(&source) {
            return Err("path outside opened folder".into());
        }
        sources.push(source);
    }
    Ok(sources)
}
```

В `paste_paths` заменить цикл проверки источников на:

```rust
    let sources = paste_sources(&state, &paths, cut)?;
    transfer_paths(&dest, &sources, cut)
```

В `src-tauri/src/lib.rs` в `tauri::generate_handler!` рядом с `commands::cut_paths` добавить `commands::copy_paths,`.

- [ ] **Step 5: Запустить тесты и проверить GREEN**

Run: `cargo test -p fastview copy_sources_come_from_copy_dir_not_current copy_from_previous_folder_passes_paste_validation new_copy_gesture_replaces_copy_source`

Expected: 3 passed. Затем `cargo test --workspace` — все тесты зелёные, `cut`-тесты не изменились.

- [ ] **Step 6: Commit**

```bash
git add src-tauri/src/state.rs src-tauri/src/commands.rs src-tauri/src/lib.rs
git commit -m "fix: remember copy source folder for paste across folders"
```

---

### Task 2: Фронтенд — `Ctrl+C` сообщает бэкенду о жесте копирования

**Files:**
- Modify: `src/lib/api.ts` (экспорт `copyPaths`)
- Modify: `src/routes/+page.svelte` (импорт `copyPaths`, вызов в `copySelection`)
- Modify: `tests/ui/make-preview.mjs` (мок `copy_paths`, захват аргументов `paste_paths`)
- Modify: `tests/ui/media-test.mjs` (проверка `Ctrl+C` и вставки после перехода в другую папку)

**Interfaces:**
- Consumes: backend-команду `copy_paths` из Task 1; существующие `pastePaths(paths, destDir, cut)`, `cutPaths(paths)`.
- Produces: `export const copyPaths = (paths: string[]) => invoke<void>("copy_paths", { paths });`

- [ ] **Step 1: Обновить UI-стенд и написать падающую проверку**

В `tests/ui/make-preview.mjs` заменить строки мока `cut_paths`/`paste_paths`:

```js
      if (cmd === "cut_paths") { window.__cut = args.paths; return null; }
      if (cmd === "copy_paths") { window.__copy = args.paths; return null; }
      if (cmd === "paste_paths") { window.__pasted = args; return args.paths; }
```

В конец `tests/ui/media-test.mjs` перед `console.log("page errors:", ...)` добавить:

```js
// копирование из другой папки: Ctrl+C фиксируется в бэкенде, а вставка
// после перехода в другую папку передаёт исходный путь и новую папку
await (await row("tone.mp3")).click();
await page.keyboard.press("Control+c");
await page.waitForTimeout(250);
const copiedPaths = await page.evaluate(() => window.__copy ?? []);
check(
  "Ctrl+C фиксирует копирование в бэкенде",
  copiedPaths.length === 1 && copiedPaths[0].includes("tone.mp3"),
  JSON.stringify(copiedPaths),
);
await page.keyboard.press("Backspace");
await page.waitForTimeout(500);
await (await row("images")).locator("button.folder-toggle").click();
await page.waitForTimeout(500);
await page.keyboard.press("Control+v");
await page.waitForTimeout(400);
const pastedCopy = await page.evaluate(() => window.__pasted ?? null);
check(
  "скопированный файл вставляется после перехода в другую папку",
  pastedCopy !== null &&
    pastedCopy.cut === false &&
    pastedCopy.paths.length === 1 &&
    pastedCopy.paths[0].includes("tone.mp3") &&
    pastedCopy.destDir.includes("images"),
  JSON.stringify(pastedCopy),
);
check(
  "после вставки показано уведомление",
  (await page.locator(".notice").innerText()).includes("1"),
  await page.locator(".notice").innerText(),
);
```

- [ ] **Step 2: Убедиться, что проверка падает**

Run: `npm run build && CHROME_PATH=/home/siarhei-lukin/.cache/ms-playwright/chromium-1248/chrome-linux64/chrome node tests/ui/make-preview.mjs && CHROME_PATH=/home/siarhei-lukin/.cache/ms-playwright/chromium-1248/chrome-linux64/chrome node tests/ui/media-test.mjs`

Expected: `FAIL  Ctrl+C фиксирует копирование в бэкенде — []` (frontend ещё не вызывает `copy_paths`).

- [ ] **Step 3: Реализовать `copyPaths` в `src/lib/api.ts`**

Рядом с `cutPaths`:

```ts
/// Жест копирования бэкенд запоминает сам: папку копирования он проверит
/// при вставке, даже если пользователь уже перешёл в другую папку.
export const copyPaths = (paths: string[]) =>
  invoke<void>("copy_paths", { paths });
```

- [ ] **Step 4: Вызвать `copyPaths` из `copySelection` в `src/routes/+page.svelte`**

Добавить `copyPaths` в импорт из `#lib/api.ts` (рядом с `cutPaths`) и заменить `copySelection` на:

```ts
  async function copySelection(cut: boolean) {
    const entries = selectedEntries;
    if (!entries.length) return;
    const paths = entries.map((entry) => entry.path);
    clipboard = { paths, cut };
    // Папку копирования/вырезания фиксирует бэкенд: вставка затем работает
    // и после перехода в папку назначения, а не только там, где выбрали.
    try {
      await (cut ? cutPaths(paths) : copyPaths(paths));
    } catch (error) {
      clipboard = null;
      showNotice(String(error));
      return;
    }
    showNotice(
      entries.length === 1
        ? $t(cut ? "cutDone" : "copied", { name: entries[0].name })
        : $t(cut ? "cutMany" : "copiedMany", { count: entries.length }),
    );
  }
```

- [ ] **Step 5: Проверить GREEN**

Run: `npm run check && npm run build && CHROME_PATH=/home/siarhei-lukin/.cache/ms-playwright/chromium-1248/chrome-linux64/chrome node tests/ui/make-preview.mjs && CHROME_PATH=/home/siarhei-lukin/.cache/ms-playwright/chromium-1248/chrome-linux64/chrome node tests/ui/media-test.mjs`

Expected: `svelte-check found 0 errors`, все проверки `media-test` — OK, `page errors: none`.

- [ ] **Step 6: Commit**

```bash
git add src/lib/api.ts src/routes/+page.svelte tests/ui/make-preview.mjs tests/ui/media-test.mjs
git commit -m "fix: record copy gesture in backend for cross-folder paste"
```

---

### Task 3: Документация и полный гейт проверок

**Files:**
- Modify: `README.md` (раздел про `Ctrl+C`/`Ctrl+X`/`Ctrl+V`)
- Modify: `docs/adr/0002-security-model.md` (§2, правило вставки)

**Interfaces:**
- Consumes: поведение из Task 1–2 (`copy_paths`, `AppState::copy_dir`, `copy_source_allowed`).
- Produces: обновлённое описание модели безопасности и пользовательской документации.

- [ ] **Step 1: Обновить `README.md`**

В списке возможностей заменить абзац про `Ctrl+C`/`Ctrl+X`/`Ctrl+V` на:

```markdown
- `Ctrl+C` / `Ctrl+X` / `Ctrl+V` — копировать/вырезать/вставить,
  совпадения имён получают суффикс ` (1)`. Скопированные или вырезанные
  файлы можно вставить в другой папке после перехода (например, в
  подпапку): бэкенд запоминает папку-источник жеста, вставка разрешает
  источники из неё
```

- [ ] **Step 2: Обновить `docs/adr/0002-security-model.md` §2**

Абзац про вставку переписать так, чтобы правило было симметричным для copy и cut:

```markdown
`trash_paths`, `rename_path`, `paste_paths` проверяют
`AppState::is_in_current(path)`: удалять/переименовывать/вставлять можно
только внутри папки, которая прямо сейчас показана пользователю. Папки,
посещённые ранее и разрешённые через whitelist, не считаются безопасными —
пользователь их уже не видит. Для вставки: папка назначения обязана быть
в текущей, а источник — либо из whitelist, либо из папки последнего жеста
`Ctrl+C` (копирование) / `Ctrl+X` (перенос).

Жест копирования фиксирует бэкенд-команда `copy_paths` в момент `Ctrl+C`
(`AppState::set_copy_dir`), жест вырезания — `cut_paths` в момент `Ctrl+X`
(`AppState::set_cut_dir`): там папка обязательна текущая, и проверка
`is_in_current` сохранена. Вставка разрешает источники из запомненной
папки даже после перехода в папку назначения (`AppState::copy_source_allowed`
/ `cut_source_allowed`) — иначе скопировать или перенести файл в другую
папку невозможно: после навигации текущей становится она, и источник
«выпадает» из проверки. Смена папки копирования/вырезания — только новый
жест `Ctrl+C`/`Ctrl+X` в новой текущей папке; навигация whitelist не
расширяет.
```

- [ ] **Step 3: Полный гейт проверок**

Run:

```bash
npm run check
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm run build
CHROME_PATH=/home/siarhei-lukin/.cache/ms-playwright/chromium-1248/chrome-linux64/chrome npm run test:ui
```

Expected: `svelte-check` 0 errors/0 warnings; `cargo fmt` без изменений; `clippy` без предупреждений; все Rust-тесты passed; `vite build` успешен; UI-тесты `FAIL=0`, `page errors: none`.

- [ ] **Step 4: Commit**

```bash
git add README.md docs/adr/0002-security-model.md
git commit -m "docs: describe copy gesture source folder rule"
```
