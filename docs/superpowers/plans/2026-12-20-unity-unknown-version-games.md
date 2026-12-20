# Unity-бандлы с неизвестной версией (Addressables «5.x.x») — план исправления

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** распаковка `data.unity3d` игр, где рядом лежат Addressables-бандлы (`StreamingAssets/aa/**/*.bundle`) с ревизией «5.x.x» — сейчас `Studio::open` падает с «GameObject name is 1701060705 bytes, exceeding limit 16777216».

**Architecture:** два точечных исправления в вендоренном `unity-rs-core`: (1) legacy-ветка GameObject (int32-индексы компонентов, до Unity 5.5) включается только при известной версии; для неизвестной версии (0.0.0 у CAB-файлов Addressables) layout определяется по serialized-формату — fmt ≥ 16 (Unity 5.5+) означает современный PPtr-layout; (2) MonoScript при неизвестной версии и fmt ≥ 19 (Unity 2019+) читается по современному layout вместо отказа.

**Tech Stack:** Rust, вендоренный `vendor/unity-rs-core` (локальная копия, правки допустимы — это единственный источник).

**Spec:** это короткий дизайн; корень подтверждён диагностикой на реальном файле (`World Of Sisters v0.56 (Linux)_Data/data.unity3d`, Unity 2022.3.20f1, 414 529 объектов).

## Global Constraints

- Вендоренный `vendor/unity-rs-core` исключён из workspace (root `Cargo.toml:5`), правится напрямую; после правок `cargo test --workspace` должен проходить.
- Кроссплатформенность: изменения не зависят от ОС (чистый Rust, без платформенных cfg).
- Никаких новых зависимостей; `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings` — обязательны.
- Версия проекта в `Cargo.toml` и `package.json` совпадает; релиз — коммит `chore: release X.Y.Z` + тег `v*` (запускает release-CI).

## Review Focus

- CAB-файл с fmt=22 и ver=0.0.0 → GameObject читается по современному layout (не legacy).
- Легаси-файл (fmt < 16, ver < 5.5) → legacy-ветка не сломана (int32-индексы перед PPtr).
- MonoScript с ver=0.0.0 и fmt ≥ 19 → имя/класс/namespace читаются; fmt < 19 → прежняя понятная ошибка.
- Случайная инструментация (SIMDBG/unity_diag) не остаётся в коде.

## Контекст: уже внесённые правки (в рабочем дереве, войдут в Task 1–2)

1. `vendor/unity-rs-core/src/object_name.rs` — функция `legacy_game_object_components(file: &SerializedFile) -> bool` (pub(crate)): при версии (0,0,0) legacy определяется по `file.header.version.0 < 16`; ветка GameObject в `read_object_name_metadata` использует её. Внутри есть временный eprintln-хук `SIMDBG` (Task 2 удаляет).
2. `vendor/unity-rs-core/src/scene.rs` — `read_game_object`: `let legacy_components = crate::object_name::legacy_game_object_components(file);`.
3. `vendor/unity-rs-core/src/monobehaviour.rs` — `read_mono_script`: при `is_stripped()` и `header.version.0 >= 19` синтетическая версия `(2019, 0, 0)` (современный layout: без `is_editor_script`), иначе прежняя ошибка.

---

### Task 1: Регрессионные тесты на неизвестную версию в вендоренном crate

**Files:**
- Modify: `vendor/unity-rs-core/src/loader.rs` (тест-модуль; хелпер `synthetic_v22_file` на строке 4517 уже строит синтетический v22 serialized-файл)

**Interfaces:**
- Consumes: `read_object_name_metadata(file, object_index, ObjectNameReadLimits)` и `read_mono_script(...)` из `object_name.rs`/`monobehaviour.rs`; `legacy_game_object_components` (pub(crate), object_name.rs).
- Produces: тесты `unknown_version_game_object_uses_modern_layout`, `unknown_version_monoscript_reads_modern` в тест-модуле `loader.rs`.

- [ ] **Step 1: Прочитать `synthetic_v22_file` и построить на его основе фикстуру с пустой версией**

Хелпер уже строит v22 serialized-файл с GameObject/MonoScript; фикстура = тот же файл, но `unity_version_string` пуст, а заголовок версии 0.0.0 (имитация CAB из Addressables-бандла).

- [ ] **Step 2: Тест `unknown_version_game_object_uses_modern_layout`**

`read_object_name_metadata` на v22-объекте GameObject при ver=0.0.0 возвращает Ok с именем (не legacy-мусор); `read_game_object` тоже Ok. Тест должен падать без правки из «уже внесённых» № 1–2.

- [ ] **Step 3: Тест `unknown_version_monoscript_reads_modern`**

`read_mono_script` на v22-объекте MonoScript при ver=0.0.0 возвращает Ok с class_name; при fmt < 19 (аналогичная фикстура с заголовком формата 15) — прежняя ошибка «requires a Unity version».

- [ ] **Step 4: Прогнать тесты вендоренного crate**

Run: `cargo test -p unity-rs-core -p fastview-core` (из корня репозитория; unity-rs-core — отдельный workspace в `vendor/`)
Expected: PASS; без правок № 1–2 — FAIL.

- [ ] **Step 5: Commit**

```bash
git add vendor/unity-rs-core/src
git commit -m "test: unknown Unity version CAB files parse with modern layouts"
```

---

### Task 2: Уборка диагностики и перенос diag в регрессионный тест

**Files:**
- Modify: `vendor/unity-rs-core/src/object_name.rs` (удалить 2 eprintln-хука `SIMDBG`)
- Create: `crates/core/tests/unity_real_bundle.rs`
- Delete: `crates/core/examples/unity_diag.rs`
- Modify: `crates/core/src/unity.rs` (`open_studio` → `pub fn`, вызывается из теста)

**Interfaces:**
- Consumes: `fastview_core::unity::{data_bundle, open_studio}` (открыть Studio на папке `_Data`), `unity_rs_core::scene::read_game_object`, `unity_rs_core::object_name::read_object_name_metadata`.
- Produces: интеграционный тест, автоматически пропускаемый при отсутствии реального файла.

- [ ] **Step 1: Удалить SIMDBG-хуки**

Оба `eprintln!("SIMDBG ...")` в `object_name.rs` — вернуть чистый `?`.

- [ ] **Step 2: Опубликовать `open_studio`**

`fn open_studio` → `pub fn open_studio` в `crates/core/src/unity.rs:224` (уже сделано в рабочем дереве).

- [ ] **Step 3: Перенести диаг в `crates/core/tests/unity_real_bundle.rs`**

Тест: открыть Studio на `_Data`-папке реальной игры; путь — константа с guard `if !path.exists() { return; }` (файл на съёмном диске, в CI его нет). Проверки: `studio.objects()` содержит ≥ 400 000 объектов; class_id 1 ≥ 130 000; ни один объект не вызывает ошибку чтения имени.

- [ ] **Step 4: Удалить `crates/core/examples/unity_diag.rs`**

- [ ] **Step 5: Прогнать**

Run: `cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings && cargo fmt --all -- --check`
Expected: PASS; клапп без предупреждений.

- [ ] **Step 6: Commit**

```bash
git add crates/core vendor/unity-rs-core
git commit -m "fix: Unity bundles with unknown version (Addressables 5.x.x) open and extract"
```

---

### Task 3: E2E-верификация распаковки на реальной игре

**Files:**
- Modify (временно): `crates/core/examples/unity_diag.rs` — скрипт `unity::extract` на реальном `data.unity3d` в `/tmp`-заменитель на не-symlink диске (`/Volumes/ADATA SD810/temp/fv-unity-out`; `/tmp` на macOS — симлинк, экспортёр отказывает).

- [ ] **Step 1: Запустить extract с текущим лимитом и дождаться результата**

Фоновый прогон уже запущен (лог: `grep -E "EXTRACT" <log файл из уведомления фона>`). Ожидание: `EXTRACT OK: N файлов` (N > 1000), либо `EXTRACT FAILED` с причиной, не связанной с GameObject/MonoScript.

- [ ] **Step 2: При успехе — удалить временный каталог распаковки**

```bash
rm -rf /Volumes/ADATA SD810/temp/fv-unity-out
```

- [ ] **Step 3: Удалить временный example**

```bash
git checkout -- crates/core/examples 2>/dev/null || rm -f crates/core/examples/unity_diag.rs
```

- [ ] **Step 4: Commit, если были изменения**

---

### Task 4: Релиз 1.23.8 и деплой

**Files:**
- Modify: `Cargo.toml` (workspace version), `package.json`, `src-tauri/tauri.conf.json` (версии → 1.23.8)

- [ ] **Step 1: Поднять версии и обновить Cargo.lock**

```bash
sed -i '' 's/^version = "1.23.7"/version = "1.23.8"/' Cargo.toml
sed -i '' 's/"version": "1.23.7"/"version": "1.23.8"/' package.json src-tauri/tauri.conf.json
cargo update -w --offline
```

- [ ] **Step 2: Commit, тег, пуш**

```bash
git add -A
git commit -m "chore: release 1.23.8"
git tag -a v1.23.8 -m "fastview 1.23.8 — Unity bundles with unknown version (Addressables) extract"
git push origin develop v1.23.8
```

- [ ] **Step 3: Установить локально и проверить CI**

```bash
npm run tauri build
rm -rf /Applications/fastview.app && cp -R target/release/bundle/macos/fastview.app /Applications/
```
Проверить `actions` на GitHub (release для v1.23.8, mac dmg).

---

## Self-review

- Спека (корень бага) покрыта: Task 1 — регрессионные тесты обоих layout-вопросов; Task 2 — чистка и интеграционный тест; Task 3 — E2E; Task 4 — релиз.
- Каждый шаг — одно действие; тела функций не переписываются (фиксы уже в дереве, план их фиксирует тестами).
- Типы согласованы: `legacy_game_object_components` определена в object_name.rs, используется в scene.rs через `crate::object_name::`.
- Review Focus: четыре пункта, каждый прикрыт тестом Task 1 (первые два) или Task 1+3 (MonoScript), симлинк-/tmp — Task 3 (замена пути на не-symlink диск).
