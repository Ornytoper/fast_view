# Поддержка `.bgb` (base64-PNG) как картинок — план реализации

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** fast_view показывает файлы `.bgb` (PNG, сохранённый в base64-тексте, как в Brothel City) так же, как обычные картинки: классификация как Image, миниатюра в списке, полноэкранный просмотр по Space.

**Architecture:** Повторяем готовый образец проекта — `.rpgmvp` (RPG Maker): новый модуль декодера в `fastview-core`, ветки в классификаторе и в протоколе отдачи контента, плюс расширения `bgb` во фронтенд-списках картинок и миниатюр.

**Tech stack:** Rust (`fastview-core` + `src-tauri`), крейт `base64 = "0.23"` (уже в Cargo.lock), Svelte/TS.

**Spec:** короткий дизайн, согласованный в переписке 2026-12-14 (разделы ниже).

## Дизайн (короткая форма)

- **Почему**: пользователь нашёл 26 файлов `.bgb` — спрайты персонажей Brothel City; формат — PNG в base64-тексте с CRLF и без паддинга. Редкое расширение, его носителем считается эмулятор BGB, но сигнатура совпадает.
- **Опознание**: расширение `bgb` **и** начало файла = `iVBORw0KGgo` (base64-префикс фиксированной PNG-сигнатуры). Без префикса `.bgb` ведёт себя как раньше (текст/бинарь) — случайный текстовый `.bgb` не ломаем.
- **Декодирование**: убрать только пробельные ASCII-символы (` `, `\t`, `\r`, `\n`), отбросить завершающий паддинг `=`, декодировать `STANDARD_NO_PAD`, проверить PNG-сигнатуру `\x89PNG\r\n\x1a\n`. Не-PNG (JPEG и др. в том же контейнере) — не поддерживаем (YAGNI): возвращаем ошибку.
- **Лимиты**: чтение не больше 64 МБ (`MAX_DECODE_BYTES`), ответ протокола — `MAX_INLINE_BYTES`, как у rpgmvp.
- **Не-цели**: конвертация «на диск», поддержка сейвов/скриншотов эмулятора BGB в других форматах, запись `.bgb` обратно.

## Global Constraints

- AGENTS.md: перед сдачей `npm run check`, `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `npm run build` (+ `npm run test:ui` при изменении UI-логики; здесь фронтенд-правка — только списки расширений, UI-тесты не трогаем, достаточно `npm run check`).
- Коммит-префиксы: `feat:`, `chore:` (в этом плане — `feat:`).
- ADR-0002: наружу отдаём только содержимое файла через разрешённые корни — ничего нового, та же ветка протокола, что у rpgmvp.

## Review Focus

- `.bgb` без префикса PNG в начале (текстовый сейв эмулятора) — должен остаться не-картинкой. Тест: `classify.rs::bgb_without_png_prefix_is_text` (Задача 1).
- base64 с паддингом `=` в конце и с пробелами/CRLF — оба декодируются. Тесты: `decode_accepts_padding`, `decode_accepts_whitespace` (Задача 1).
- Ломаный base64 (некорректные символы) — декодер возвращает ошибку, протокол отвечает 415, превью не падает. Тест: `decode_rejects_bad_base64` (Задача 1) + `bad_bgb_serves_415` (Задача 2).
- Гигантский `.bgb` — чтение отсекается лимитом до декодирования. Тест: `decode_rejects_too_large` (Задача 1).

---

### Task 1: модуль `bgb` в core + классификация

**Files:**
- Create: `crates/core/src/bgb.rs`
- Modify: `crates/core/src/lib.rs` (добавить `pub mod bgb;` рядом с `pub mod rpgmvp;`)
- Modify: `crates/core/src/classify.rs:40-49` (комментарий-надпись IMAGE_EXTS не менять — `bgb` туда не добавляем), `classify.rs:156-186` (`mime_for_path`/`detect_mime`), `classify.rs:213` (ветка Image)
- Modify: `crates/core/Cargo.toml` (добавить `base64 = "0.23"`)

**Interfaces:**
- Consumes: `crate::classify::extension`.
- Produces:
  - `bgb::PNG_B64_PREFIX: &[u8]` = `b"iVBORw0KGgo"` — публичный, им пользуются тесты классификации.
  - `bgb::handles(path: &Path, head: &[u8]) -> bool` — расширение `bgb` и `head` начинается с префикса.
  - `bgb::decode(path: &Path) -> Result<Vec<u8>, String>` — PNG-байты или человекочитаемая ошибка на русском.
  - `bgb::decode_bytes(data: &[u8]) -> Result<Vec<u8>, String>` — чистая функция для тестов.

- [ ] **Step 1: Write the failing tests** в `crates/core/src/bgb.rs` (модуль `tests`):
  - `decode_accepts_unpadded` — файл вида `iVBORw0KGgo…` (CRLF внутри), декодированные байты начинаются с PNG-сигнатуры;
  - `decode_accepts_padding` — тот же base64 с `=` в конце;
  - `decode_accepts_whitespace` — пробелы и CRLF произвольно расставлены;
  - `decode_rejects_bad_base64` — невалидный base64 → `Err`;
  - `decode_rejects_not_png` — валидный base64 другого содержимого → `Err` с «не изображение»;
  - `decode_rejects_too_large` — файл больше лимита (64 МБ) → `Err` «слишком большой» (пишем файл-заглушку > лимита через `set_len`);
  - `handles_checks_prefix` — `handles()` истинно только для `bgb` с префиксом; для `txt` с тем же содержимым и для `bgb` без префикса — ложь.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p fastview-core bgb`
Expected: FAIL — модуля нет (компиляция).

- [ ] **Step 3: Implement `bgb.rs`**

Подход: `fs::metadata` → лимит `const MAX_DECODE_BYTES: u64 = 64 * 1024 * 1024;`; `fs::read`; `data.iter().filter(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))` в строку; `trim_matches('=')` в конце; `base64::engine::general_purpose::STANDARD_NO_PAD.decode`; проверить PNG-сигнатуру; иначе `Err`.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test -p fastview-core bgb`
Expected: PASS.

- [ ] **Step 5: классификация** — `classify.rs`:
  - `mime_for_path`: `Some("bgb") => return "image/png".into();` в существующий `match`;
  - `detect_mime`: та же ветка, но с проверкой — `Some("bgb") if bgb-префикс в head` → `"image/png"`, иначе провал в общий путь;
  - `classify`: перед веткой `IMAGE_EXTS.contains` добавить `else if crate::bgb::handles(path, head) { FileKind::Image }`.
  - Тесты в `classify.rs`: `bgb_is_image` (префикс есть → `Image`, mime `image/png`, `binary`), `bgb_without_png_prefix_is_text` (base64-текст без префикса → не Image).

- [ ] **Step 6: Run tests + проверки**

Run: `cargo test -p fastview-core && cargo clippy -p fastview-core --all-targets -- -D warnings && cargo fmt --all -- --check`
Expected: PASS.

- [ ] **Step 7: Commit**

```bash
git add crates/core
git commit -m "feat: core: декодирование base64-PNG (.bgb)"
```

### Task 2: протокол — полный просмотр и миниатюры

**Files:**
- Modify: `src-tauri/src/protocol.rs:320-332` (ветка полного ответа) и `protocol.rs:403-410` (`thumbnail`)

**Interfaces:**
- Consumes: `fastview_core::bgb::{handles, decode}` из Task 1.
- Produces: изменение поведения HTTP-протокола (тесты проверяют через `thumbnail`).

- [ ] **Step 1: Write the failing test** в `protocol.rs::tests`:
  - `bgb_thumbnail_is_png` — сгенерировать 100×80 PNG (`image::RgbImage::from_fn`), закодировать в base64 **без паддинга**, с `\r\n`, записать `img.bgb`; `thumbnail(&path, 48, None)` возвращает валидный PNG (начинается с `\x89PNG`), размеры ≤ 48.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p fastview protocol_bgb`
Expected: FAIL (компиляция — `bgb` не используется).

- [ ] **Step 3: Implement** в `protocol.rs`:
  - в `handle` после ветки `rpgmvp::is_encrypted_image` добавить аналогичную для `bgb::handles(&canonical, head_first_bytes)` — для проверки префикса читать первые 16 байт файла (`std::fs::read` всего файла не нужен: декодер сам читает файл; префикс проверяем мини-чтением);
  - в `thumbnail` — ветка `bgb`: `bgb::decode(...)` → `thumbnail_from_bytes(&data, size)`.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test -p fastview protocol`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src-tauri
git commit -m "feat: protocol: показ .bgb как изображений"
```

### Task 3: фронтенд — списки картинок и миниатюр

**Files:**
- Modify: `src/lib/list.ts:64-77` (`IMAGE_EXTS`) и `list.ts:130-141` (`THUMB_EXTS`)
- Modify: `src/lib/FileList.svelte:104-118` (case `icon()`)

**Interfaces:**
- Consumes: backend из Task 2 (протокол отдаёт PNG по `?thumb=` и напрямую).

- [ ] **Step 1: добавить `"bgb"`** в `IMAGE_EXTS`, `THUMB_EXTS` и `case "bgb":` к списку `png/jpg/…/rpgmvp` в `icon()`.

- [ ] **Step 2: проверки**

Run: `npm run check`
Expected: PASS.

- [ ] **Step 3: Commit**

```bash
git add src
git commit -m "feat: ui: bgb в списке изображений"
```

### Task 4: сквозная проверка на реальных файлах

**Files:** без изменений кода.

- [ ] **Step 1: полный набор проверок**

Run: `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && npm run check && npm run build`
Expected: всё PASS.

- [ ] **Step 2: ручная проверка** — открыть в fast_view папку `/home/siarhei-lukin/temp/out/Brothel City v1.6/Data/Images/CH`: в списке видны миниатюры, Space показывает картинку (прозрачный фон, зум работает). Если запущенный бинарь старый — собрать/перезапустить `npm run tauri dev` (или debug-билд).
