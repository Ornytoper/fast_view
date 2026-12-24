# Правка отложенных мелочей после копирования между папками — план

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Устранить две отложенные мелочи из ревью фикса копирования между папками: привести формулировки README/ADR к фактическому правилу `paste_sources` и закрепить тестами пустой `copy_paths`, повторную вставку, запрет вставки вне текущей папки и приоритет ошибок `cut`.

**Architecture:** Нового поведения нет. В `commands.rs` выделяется внутренняя функция `paste_into(state, paths, dest_dir, cut)`, в которую переезжает тело `paste_paths` (включая проверку назначения `is_in_current`); сама Tauri-команда становится тонкой обёрткой, а тесты получают прямой доступ к полной проверке вставки без `State`. Остальные тесты вызывают уже существующие внутренние функции. Формулировки ADR 0002 и README приводятся в соответствие с кодом: copy разрешает источник из whitelist или `copy_dir`, cut по-прежнему требует whitelist **и** `cut_dir`.

**Tech Stack:** Rust (`src-tauri/src/commands.rs`), Markdown (`README.md`, `docs/adr/0002-security-model.md`), `cargo test --workspace`.

**Spec:** отложенные мелочи из финального ревью плана `docs/superpowers/plans/2026-12-24-copy-files-across-folders.md` (записаны в его ledger): (1) ADR/README говорят о полной симметрии copy/cut, хотя `paste_sources` для cut требует `is_allowed && cut_source_allowed`; (2) нет прямых тестов на пустой `copy_paths`, повторную вставку, назначение вне текущей папки и приоритет ошибок cut.

## Global Constraints

- Поведение продукта не меняется: только выделение внутренней функции без изменения логики и добавление тестов/документации.
- Новых зависимостей не добавлять.
- Тексты ошибок не менять: `path outside opened folder`, `вставлять можно только в открытую папку`, `{path}: перемещать можно только файлы, вырезанные в открытой папке`, `{path}: копировать можно только внутри открытой папки`, `{path}: вырезать можно только внутри открытой папки`.
- Правило cut не ослаблять: источник переноса обязан проходить и `is_allowed`, и `cut_source_allowed`.
- Whitelist навигацией не расширяется (ADR 0002 §1).
- Обязательные проверки перед сдачей: `npm run check`, `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `npm run build`, `npm run test:ui`.

## Review Focus

- `paste_paths` с назначением вне текущей папки, но внутри whitelist возвращает ровно `вставлять можно только в открытую папку`, а не `path outside opened folder`.
- Повторная вставка одного и того же скопированного файла в две разные папки без нового `Ctrl+C` проходит обе (вторая получает суффикс ` (1)` при совпадении имён, если папка та же).
- Пустой `copy_paths` после уже зафиксированного `Ctrl+C` не сбрасывает `copy_dir` и не падает без открытой папки.
- Cut с источником вне whitelist даёт `path outside opened folder` (сначала `is_allowed`), а с источником внутри whitelist, но не из `cut_dir` — сообщение `перемещать можно только файлы, вырезанные в открытой папке`.
- Формулировки README/ADR не обещают перенос cut из не-whitelist папки.

---

### Task 1: Тесты вставки/жестов и выделение `paste_into`

**Files:**
- Modify: `src-tauri/src/commands.rs` (выделить `paste_into`, добавить 4 теста в `mod tests`)
- Test: `src-tauri/src/commands.rs` (`mod tests`)

**Interfaces:**
- Consumes: существующие `AppState::is_allowed`, `is_in_current`, `copy_source_allowed`, `cut_source_allowed`, `set_copy_dir`, `set_cut_dir`, `current_dir`, `allowed_path`, `allowed_dir`, `paste_sources`, `transfer_paths`, `record_clipboard_dir`.
- Produces:
  - `fn paste_into(state: &AppState, paths: &[String], dest_dir: &str, cut: bool) -> Result<Vec<String>, String>` (private) — полное тело прежнего `paste_paths`.
  - `#[tauri::command] pub fn paste_paths(state: State<'_, AppState>, paths: Vec<String>, dest_dir: String, cut: bool) -> Result<Vec<String>, String>` — делегирует в `paste_into(&state, &paths, &dest_dir, cut)`.

- [ ] **Step 1: Написать падающие тесты**

В `src-tauri/src/commands.rs` в `mod tests` расширить импорт из `super`:

```rust
    use super::{
        AppState, PrefetchClass, canonical_future_path, choose_initial_dir, cli, copy_recursive,
        paste_into, paste_sources, prefetch_class, record_clipboard_dir, sanitize_name,
        transfer_paths, unique_target,
    };
```

Добавить тесты рядом с тестами copy/cut:

```rust
    /// Пустой список путей — no-op: уже зафиксированная папка копирования
    /// не сбрасывается, и открытая папка для этого не требуется.
    #[test]
    fn empty_copy_gesture_preserves_copy_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let from = tmp.path().join("from");
        let into = tmp.path().join("into");
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&into).unwrap();
        let file = from.join("a.txt");
        std::fs::write(&file, b"a").unwrap();
        let paths = vec![file.to_string_lossy().into_owned()];

        let state = AppState::default();
        state.set_current(&from);
        record_clipboard_dir(&state, &paths, false).unwrap();
        state.set_current(&into);

        let fresh = AppState::default();
        assert!(record_clipboard_dir(&fresh, &[], false).is_ok());
        assert!(
            record_clipboard_dir(&state, &[], false).is_ok(),
            "пустой жест не падает даже без смены current"
        );
        let sources = paste_sources(&state, &paths, false).unwrap();
        assert_eq!(sources, vec![file.canonicalize().unwrap()]);
    }

    /// Повторная вставка одного и того же скопированного файла без нового
    /// Ctrl+C работает и в первой, и во второй папке назначения.
    #[test]
    fn repeated_copy_paste_works_without_new_gesture() {
        let tmp = tempfile::tempdir().unwrap();
        let from = tmp.path().join("from");
        let first = tmp.path().join("first");
        let second = tmp.path().join("second");
        for dir in [&from, &first, &second] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let file = from.join("a.txt");
        std::fs::write(&file, b"copy-me").unwrap();
        let paths = vec![file.to_string_lossy().into_owned()];

        let state = AppState::default();
        state.set_current(&from);
        record_clipboard_dir(&state, &paths, false).unwrap();

        state.set_current(&first);
        let created_first = paste_into(&state, &paths, first.to_str().unwrap(), false).unwrap();
        assert_eq!(
            created_first,
            vec![first.join("a.txt").to_string_lossy().into_owned()]
        );

        state.set_current(&second);
        let created_second = paste_into(&state, &paths, second.to_str().unwrap(), false).unwrap();
        assert_eq!(
            created_second,
            vec![second.join("a.txt").to_string_lossy().into_owned()]
        );
        assert!(file.exists(), "источник остаётся на месте");
        assert_eq!(std::fs::read(first.join("a.txt")).unwrap(), b"copy-me");
        assert_eq!(std::fs::read(second.join("a.txt")).unwrap(), b"copy-me");
    }

    /// Назначение внутри whitelist, но не текущая папка, отклоняется
    /// отдельным сообщением до любых операций с файлами.
    #[test]
    fn paste_destination_outside_current_is_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let current = root.join("current");
        let sibling = root.join("sibling");
        std::fs::create_dir_all(&current).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();

        let state = AppState::default();
        state.allow(&root);
        state.set_current(&current);
        assert_eq!(
            paste_into(&state, &[], sibling.to_str().unwrap(), false).unwrap_err(),
            "вставлять можно только в открытую папку"
        );
    }

    /// Приоритет ошибок cut: сначала whitelist (`path outside opened folder`),
    /// затем принадлежность папке последнего Ctrl+X.
    #[test]
    fn cut_source_errors_keep_precedence() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let from = root.join("from");
        let other = root.join("other");
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let allowed_file = from.join("a.txt");
        std::fs::write(&allowed_file, b"a").unwrap();

        let state = AppState::default();
        state.allow(&root);
        state.set_current(&from);
        state.set_cut_dir(&from);
        state.set_current(&other);

        // Отдельный tempdir вне whitelist `root`.
        let outside_dir = tempfile::tempdir().unwrap();
        let outside = outside_dir.path().join("outside.txt");
        std::fs::write(&outside, b"x").unwrap();
        let outside_paths = vec![outside.to_string_lossy().into_owned()];
        assert_eq!(
            paste_sources(&state, &outside_paths, true).unwrap_err(),
            "path outside opened folder",
            "источник вне whitelist отклоняется первым"
        );

        let other_file = other.join("b.txt");
        std::fs::write(&other_file, b"b").unwrap();
        let wrong_cut_dir = vec![other_file.to_string_lossy().into_owned()];
        assert_eq!(
            paste_sources(&state, &wrong_cut_dir, true).unwrap_err(),
            format!(
                "{}: перемещать можно только файлы, вырезанные в открытой папке",
                other_file.canonicalize().unwrap().display()
            ),
            "источник из whitelist вне cut_dir даёт сообщение о вырезании"
        );
    }
```

- [ ] **Step 2: Убедиться, что тесты падают (RED)**

Run: `cargo test -p fastview paste_into`

Expected: ошибка компиляции `cannot find function paste_into` — RED (остальные новые тесты тоже не соберутся из-за импорта).

- [ ] **Step 3: Выделить `paste_into` в `src-tauri/src/commands.rs`**

Заменить команду `paste_paths` на внутреннюю функцию и тонкую обёртку, не меняя ни одной проверки и текста ошибок:

```rust
/// Полная проверка и выполнение вставки: назначение (`allowed_dir` +
/// `is_in_current`), источники (`paste_sources`), затем перенос/копирование.
fn paste_into(
    state: &AppState,
    paths: &[String],
    dest_dir: &str,
    cut: bool,
) -> Result<Vec<String>, String> {
    let dest = allowed_dir(state, Path::new(dest_dir))?;
    if !state.is_in_current(&dest) {
        return Err("вставлять можно только в открытую папку".into());
    }
    let sources = paste_sources(state, paths, cut)?;
    transfer_paths(&dest, &sources, cut)
}

#[tauri::command]
pub fn paste_paths(
    state: State<'_, AppState>,
    paths: Vec<String>,
    dest_dir: String,
    cut: bool,
) -> Result<Vec<String>, String> {
    paste_into(&state, &paths, &dest_dir, cut)
}
```

- [ ] **Step 4: Проверить GREEN**

Run: `cargo test --workspace`

Expected: все Rust-тесты passed, включая `empty_copy_gesture_preserves_copy_dir`, `repeated_copy_paste_works_without_new_gesture`, `paste_destination_outside_current_is_rejected`, `cut_source_errors_keep_precedence`; прежние тесты не изменились.

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/commands.rs
git commit -m "test: cover copy paste edge cases and cut error precedence"
```

---

### Task 2: Документация — точное правило copy vs cut

**Files:**
- Modify: `docs/adr/0002-security-model.md` (§2)
- Modify: `README.md` (пункт про `Ctrl+C`/`Ctrl+X`/`Ctrl+V`)

**Interfaces:**
- Consumes: фактическое поведение `paste_sources` из Task 1 (`copy`: `is_allowed || copy_source_allowed`; `cut`: `is_allowed && cut_source_allowed`).
- Produces: описание правил, совпадающее с кодом.

- [ ] **Step 1: Исправить §2 ADR 0002**

Заменить абзац про вставку (от «`trash_paths`, `rename_path`, `paste_paths`...» до конца абзаца про «навигация whitelist не расширяет.») на:

```markdown
`trash_paths`, `rename_path`, `paste_paths` проверяют
`AppState::is_in_current(path)`: удалять/переименовывать/вставлять можно
только внутри папки, которая прямо сейчас показана пользователю. Папки,
посещённые ранее и разрешённые через whitelist, не считаются безопасными —
пользователь их уже не видит. Для вставки: папка назначения обязана быть
в текущей. Источник копирования — либо из whitelist (или текущей папки),
либо из папки последнего жеста `Ctrl+C`. Источник переноса строго
требует и whitelist (или текущей папки), и папки последнего жеста
`Ctrl+X`: перенос из не-whitelist папки в соседнюю после перехода
по-прежнему отклоняется, это правило не ослаблено.

Жест копирования фиксирует бэкенд-команда `copy_paths` в момент `Ctrl+C`
(`AppState::set_copy_dir`), жест вырезания — `cut_paths` в момент `Ctrl+X`
(`AppState::set_cut_dir`): там папка обязательна текущая, и проверка
`is_in_current` сохранена. Вставка разрешает источники из запомненной
папки даже после перехода в папку назначения (`AppState::copy_source_allowed`
/ `cut_source_allowed`) — иначе скопировать или перенести файл в другую
папку невозможно: после навигации текущей становится она, и источник
«выпадает» из проверки. Для копирования `copy_dir` достаточно вместо
членства в whitelist; для переноса `cut_dir` лишь дополняет проверку
whitelist. Смена папки копирования/вырезания — только новый жест
`Ctrl+C`/`Ctrl+X` в новой текущей папке; навигация whitelist не
расширяет.
```

- [ ] **Step 2: Исправить README**

Заменить пункт про `Ctrl+C`/`Ctrl+X`/`Ctrl+V` на:

```markdown
- `Ctrl+C` / `Ctrl+X` / `Ctrl+V` — копировать/вырезать/вставить,
  совпадения имён получают суффикс ` (1)`. Скопированные файлы можно
  вставить в другой папке после перехода (например, в подпапку): бэкенд
  запоминает папку копирования, вставка разрешает источники из неё.
  Вырезанные файлы переносятся после перехода, если исходная папка
  входит в разрешённые (whitelist)
```

- [ ] **Step 3: Проверить, что описания совпадают с кодом**

Run: `grep -n "источник\|Источник" docs/adr/0002-security-model.md | head -20`

Expected: в §2 явно сказано, что copy разрешает `copy_dir` вместо whitelist, а cut требует whitelist и `cut_dir`.

- [ ] **Step 4: Полный гейт проверок**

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

- [ ] **Step 5: Commit**

```bash
git add README.md docs/adr/0002-security-model.md
git commit -m "docs: clarify copy_dir vs cut_dir whitelist rule"
```
