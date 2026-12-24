# Полировка тестов и комментариев копирования между папками — план

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Закрыть четыре минорных замечания из финального ревью правки отложенных мелочей: довести тесты до конца по суффиксу ` (1)`, убрать вводящие в заблуждение сообщения/неиспользованный позитивный контроль, актуализировать комментарий `paste_sources` и точно описать fallback `cut_dir` в ADR.

**Architecture:** Поведение продукта не меняется. В `src-tauri/src/commands.rs` уточняются комментарий `paste_sources` и четыре теста в `mod tests` (без изменения кода команд/валидации). В `docs/adr/0002-security-model.md` §2 добавляется оговорка о fallback `cut_source_allowed` на `is_in_current` при незафиксированном `cut_dir`.

**Tech Stack:** Rust (`src-tauri/src/commands.rs`), Markdown (`docs/adr/0002-security-model.md`), `cargo test --workspace`.

**Spec:** отложенные минорные замечания из финального ревью плана `docs/superpowers/plans/2026-12-24-copy-deferred-minors.md`:
1. `repeated_copy_paste_works_without_new_gesture` не проверяет суффикс ` (1)` при повторной вставке в ту же папку.
2. Сообщения/комментарии в `empty_copy_gesture_preserves_copy_dir` и `paste_destination_outside_current_is_rejected` неточны; `allowed_file` в `cut_source_errors_keep_precedence` не используется как позитивный контроль.
3. Комментарий `paste_sources` упоминает `paste_paths` вместо `paste_into`.
4. ADR говорит «строго требует ... папки последнего `Ctrl+X`», не упоминая fallback `cut_source_allowed` на `is_in_current` при `cut_dir == None`.

## Global Constraints

- Поведение продакшен-кода не меняется: меняются только тесты, комментарии и документация.
- Новых зависимостей не добавлять.
- Тексты ошибок и валидация не меняются.
- Тесты должны быть переносимы на macOS/Windows: temp-root канонизируется, пути в аргументах — через `to_string_lossy()`.
- Правило cut не ослаблять и не менять `cut_source_allowed`.
- Обязательные проверки перед сдачей: `npm run check`, `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `npm run build`, `npm run test:ui`.

## Review Focus

- Повторная вставка копии в ту же папку `first` создаёт `a (1).txt`, обе копии имеют содержимое `copy-me`, источник в `from` цел.
- `paste_destination_outside_current_is_rejected` с непустым источником в текущей папке возвращает `вставлять можно только в открытую папку` и не создаёт файл в sibling.
- `cut_source_errors_keep_precedence` подтверждает позитивный случай: источник внутри whitelist и `cut_dir` проходит `paste_sources`.
- Комментарий `paste_sources` ссылается на `paste_into` и упоминает fallback текущей папки без жеста.
- ADR §2 не противоречит `cut_source_allowed`: cut по-прежнему требует whitelist, а без зафиксированного `cut_dir` проверяется текущая папка.

---

### Task 1: Тесты и комментарий в `src-tauri/src/commands.rs`

**Files:**
- Modify: `src-tauri/src/commands.rs` (комментарий `paste_sources`, тесты в `mod tests`)

**Interfaces:**
- Consumes: существующие `paste_into`, `paste_sources`, `record_clipboard_dir`, `unique_target` и поведение `copy_source_allowed`/`cut_source_allowed`.
- Produces: актуализированные тесты и комментарий; публичные сигнатуры не меняются.

- [ ] **Step 1: Актуализировать комментарий `paste_sources`**

Перед `fn paste_sources` заменить комментарий на:

```rust
/// Проверяет источники вставки. Назначение и `is_in_current(dest)`
/// проверяет `paste_into`; здесь:
/// - cut: источник в whitelist и в папке последнего Ctrl+X (без жеста —
///   в текущей папке);
/// - copy: источник в whitelist или в папке последнего Ctrl+C.
```

- [ ] **Step 2: Уточнить тест `empty_copy_gesture_preserves_copy_dir`**

Заменить блок с `fresh` и `state` на:

```rust
        let fresh = AppState::default();
        assert!(
            record_clipboard_dir(&fresh, &[], false).is_ok(),
            "пустой жест не падает без открытой папки"
        );
        assert!(
            record_clipboard_dir(&state, &[], false).is_ok(),
            "пустой жест с открытой папкой тоже no-op"
        );
```

Остальные строки теста не менять.

- [ ] **Step 3: Усилить тест `paste_destination_outside_current_is_rejected`**

Заменить тело теста на версию с реальным источником и проверкой отсутствия копии:

```rust
    #[test]
    fn paste_destination_outside_current_is_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let current = root.join("current");
        let sibling = root.join("sibling");
        std::fs::create_dir_all(&current).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        let source = current.join("a.txt");
        std::fs::write(&source, b"copy-me").unwrap();
        let paths = vec![source.to_string_lossy().into_owned()];

        let state = AppState::default();
        state.allow(&root);
        state.set_current(&current);
        assert_eq!(
            paste_into(&state, &paths, &sibling.to_string_lossy(), false).unwrap_err(),
            "вставлять можно только в открытую папку"
        );
        assert!(
            !sibling.join("a.txt").exists(),
            "файл в sibling не создаётся при отклонённой вставке"
        );
    }
```

- [ ] **Step 4: Расширить тест `repeated_copy_paste_works_without_new_gesture` суффиксом ` (1)`**

После проверки `created_second` и до `assert!(file.exists(), ...)` добавить:

```rust
        // Ещё одна вставка в первую папку получает суффикс ` (1)`.
        state.set_current(&first);
        let created_again = paste_into(&state, &paths, &first.to_string_lossy(), false).unwrap();
        assert_eq!(
            created_again,
            vec![first.join("a (1).txt").to_string_lossy().into_owned()]
        );
```

А после проверок содержимого `first/a.txt`/`second/a.txt` добавить:

```rust
        assert_eq!(std::fs::read(first.join("a (1).txt")).unwrap(), b"copy-me");
```

- [ ] **Step 5: Использовать `allowed_file` как позитивный контроль в `cut_source_errors_keep_precedence`**

После `state.set_current(&other);` и до блока про `outside_dir` добавить:

```rust
        let allowed_paths = vec![allowed_file.to_string_lossy().into_owned()];
        assert!(
            paste_sources(&state, &allowed_paths, true).is_ok(),
            "источник из whitelist и cut_dir проходит проверку"
        );
```

- [ ] **Step 6: Запустить тесты и проверить GREEN**

Run: `cargo fmt --all && cargo test --workspace`

Expected: все Rust-тесты passed (132 в `fastview`, `fastview-core`, интеграционные), изменённые тесты входят в прогон; поведение продакшена не менялось, поэтому новые проверки — характеризующие и должны проходить сразу.

- [ ] **Step 7: Commit**

```bash
git add src-tauri/src/commands.rs
git commit -m "test: polish copy paste edge case coverage and comments"
```

---

### Task 2: Точная формулировка fallback в ADR 0002

**Files:**
- Modify: `docs/adr/0002-security-model.md` (§2)

**Interfaces:**
- Consumes: фактическое поведение `AppState::cut_source_allowed` (`Some(dir) => starts_with(dir)`, `None => is_in_current(path)`) и `paste_sources` (`cut`: `is_allowed && cut_source_allowed`).
- Produces: описание, совпадающее с кодом, включая fallback без жеста.

- [ ] **Step 1: Уточнить абзац ADR про перенос**

Заменить в `docs/adr/0002-security-model.md` фрагмент:

```markdown
Источник переноса строго
требует и whitelist (или текущей папки), и папки последнего жеста
`Ctrl+X`: перенос из не-whitelist папки в соседнюю после перехода
по-прежнему отклоняется, это правило не ослаблено.
```

на:

```markdown
Источник переноса требует и whitelist
(или текущей папки), и папки последнего жеста `Ctrl+X`; если жест
`Ctrl+X` ещё не зафиксирован (`cut_dir` пуст), действует прежний
fallback — источник обязан быть в текущей папке. Перенос из
не-whitelist папки в соседнюю после перехода по-прежнему отклоняется,
это правило не ослаблено.
```

- [ ] **Step 2: Проверить соответствие коду**

Run: `grep -n "fallback\|cut_dir\|Ctrl+X" docs/adr/0002-security-model.md | head -12`

Expected: в §2 есть явная оговорка про fallback на текущую папку при пустом `cut_dir`, и нет утверждения, что без жеста `Ctrl+X` перенос запрещён всегда.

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
git add docs/adr/0002-security-model.md
git commit -m "docs: document cut_dir fallback in security model"
```
