# AGENTS.md

Правила для ИИ-агентов, работающих в этом репозитории.

## Проект

fast_view (fastview) — быстрый просмотрщик файлов по клавише Space: GUI-free ядро на Rust + приложение Tauri 2 + фронтенд SvelteKit 5.

- Документация: `README.md`, `docs/adr/` (ADR 0001 — выбор Tauri 2, ADR 0002 — модель безопасности), `tests/ui/README.md`.
- Крейты: `crates/core` (`fastview-core`, без GUI) и `src-tauri` (бинарник `fastview`).
- Версия проекта задаётся в `Cargo.toml` (workspace) и `package.json` — они должны совпадать.

## Проверки перед сдачей

```bash
npm run check                                  # svelte-check
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm run build                                  # и npm run test:ui, если менялся UI
```

## Граф знаний (MegaMemory)

Граф **не обновляется автоматически**: это ручные заметки-снапшоты в MCP-сервере `megamemory`, а не индексатор кода. Поддерживать его в актуальном состоянии — обязанность агента.

### Когда обновлять

В конце каждой задачи, которая меняет код, архитектуру, конфигурацию, сборку, тесты или документацию, — до финального ответа пользователю. Не обновлять после чисто справочных вопросов, правок форматирования/опечаток и временной отладки.

### Где и как

- База: `~/.dsh-megamemory/knowledge.db` (переопределяется `MEGAMEMORY_DB_PATH`). Она одна на хост: в ней лежат и другие проекты (`doomsday-summit`, `president-game`, `lotteries-unity-belbet`) — их концепты не трогать.
- Корень проекта: `fast-view`. Существующие группы: `architecture`, `frontend`, `core-crate`, `tauri-backend`, `network`, `security`, `features`, `build-and-release`, `testing-and-qa`, `documentation`.
- ID: нижний регистр, дефисы. Вложенные — `<parent-id>/<slug>`, например `documentation/readme-guide`.
- Summary — по-русски и конкретно: имена модулей/команд/полей, пути файлов, значения по умолчанию, и главное — «почему» принято такое решение.

### Порядок

1. Сначала прочитай, что уже есть: `understand("<тема>")` или `get_concept("fast-view")`.
2. Изменившуюся группу обнови через `update_concept` — без дублей и без переписывания того, что не изменилось.
3. Новую сущность создай через `create_concept` с `parent_id`, `summary`, `why` и `file_refs` (пути файлов, при пользе — диапазоны строк).
4. Связи добавляй через `link` (`implements`, `depends_on`, `connects_to`, `configured_by`, `calls`), не дублируя существующие рёбра.
5. Если задача заметно меняет проект — обнови summary корня `fast-view`, включая версию и дату снимка: `Снимок YYYY-MM-DD, версия X.Y.Z`.

### Чего не делать

- Не писать в граф секреты, токены, пароли и содержимое `keys.json`.
- Не дублировать README дословно и не заводить отдельный концепт на каждый файл.
- Не пересказывать очевидное из кода: в графе место тому, что помогает ориентироваться и не переизобретать уже принятые решения.

## Коммиты

Префиксы: `feat:`, `fix:`, `perf:`, `security:`, `test:`, `chore:`. Релиз — `chore: release X.Y.Z`.
