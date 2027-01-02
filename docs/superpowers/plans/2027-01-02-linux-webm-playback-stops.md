# Linux WebM playback stops after rapid browsing — план исправления

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Linux fastview должен продолжать воспроизводить WebM (через H.264-прокси) после долгого быстрого листания и возвратов к предыдущим файлам; сбой воспроизведения должен логироваться и ограниченно восстанавливаться, а не молча блокировать видео до перезапуска.

**Architecture:** В `src-tauri/src/lib.rs` до инициализации WebKit на Linux по умолчанию включается `WEBKIT_GST_USE_PLAYBIN3=1` (с сохранением пользовательских оверрайдов), чтобы WebKitGTK использовал `playbin3` вместо `playbin` и не упирался в исчерпание EGL-контекстов после множества пересозданий видео-пайплайна. В `src/lib/PreviewPane.svelte` добавляется обработчик `error` у `<video>`: подробный `debugLog`, ограниченная перезагрузка источника с `&r=N` и остановка после исчерпания попыток. UI-тесты в Chromium проверяют обработку ошибки и ретраи; реальный Linux/WebKitGTK-стресс — обязательная ручная/скриптовая приёмка.

**Tech Stack:** Rust/Tauri 2, SvelteKit 5 / TypeScript, WebKitGTK 2.52 + GStreamer 1.28, ffmpeg-прокси H.264, `tests/ui` на Playwright/Chromium.

**Spec:** результаты диагностики 2027-01-02, раздел «Диагноз» ниже (отдельного spec-файла нет).

## Диагноз

- Воспроизведено на Linux (Ubuntu 26.04, Wayland, WebKitGTK 2.52.6, GStreamer 1.28.2, NVIDIA open 595.112.13) в реальном приложении: папка `/home/siarhei-lukin/temp/out/111/Natasha_Naughty_Wife_Part2-V0.63-pc/game/images/animation` (69 WebM, H.264-прокси из `~/.cache/fastview/video`), переключение через D-Bus `org.gnome.NautilusPreviewer.ShowFile` каждые 0.75–0.8 с с периодическими возвратами назад.
- Симптом: после ~50–100 успешных переключений новые WebM перестают играть до перезапуска приложения. Backend при этом продолжает отвечать (`media GET` в `FASTVIEW_DEBUG_LOG`), файлы кэша и прокси валидны; значит, это не медиасервер, не токены и не кэш прокси.
- При `GST_DEBUG=3` в момент отказа WebKitWebProcess выдаёт:
  - `gst_gl_base_filter_find_gl_context_unlocked: error: Failed to create a OpenGL context: EGL_BAD_CONTEXT`;
  - `gst_gl_context_create_thread: Failed to create context`;
  - затем `uridecodebin`/`decodebin`: `no suitable plugins found`, `Missing decoder: H.264 (Constrained Baseline Profile)`;
  - WebKit `MediaPlayerPrivateGStreamer ... code=12`/`code=6`; HTMLMediaElement получает `error` (в Chromium-стенде аналогичное состояние — `code=4`, `MEDIA_ERR_SRC_NOT_SUPPORTED`).
- Причина: WebKitGTK по умолчанию создаёт `playbin`; каждое переключение `<video>` на новый H.264-прокси создаёт новый GStreamer-пайплайн и новый GL/EGL-контекст (`nvh264dec` при этом ещё и пытается использовать GL PBO, получает `OpenGL context is not CUDA-compatible` и уходит в system memory). После серии быстрых пересозданий создание очередного EGL-контекста падает с `EGL_BAD_CONTEXT`, после чего `decodebin` не может собрать H.264-декодер, и медиа-состояние WebKitWebProcess остаётся сломанным для следующих роликов до перезапуска.
- Контрольный эксперимент на том же приложении/папке/драйвере с `WEBKIT_GST_USE_PLAYBIN3=1`: 214 переключений за 160.7 с (включая возвраты) — 214 из 214 дали `ui: video playing`, `EGL_BAD_CONTEXT` — 0, GStreamer `ERROR` — 0, число fds/потоков стабильно (129/41–42). Для сравнения: без переменной прогон t086 дал 80 успешных воспроизведений и затем 0 до конца (114 переключений), t081 — 50 успешных и затем 0 на оставшихся ~150 переключениях трёх циклов.
- Почему пользователь видит именно «перестают воспроизводиться»: в `PreviewPane.svelte` нет обработчика `error` у `<video>`; watchdog умеет только повторно вызывать `play()` в узком состоянии (`paused && currentTime < 0.05 && readyState < 3`), не делает полный `load()` нового источника и не логирует ошибку. После первой ошибки пайплайна дальнейшие `src`-загрузки молча падают, а UI не сообщает причину.

## Global Constraints

- Изменение окружения — только для Linux (`#[cfg(target_os = "linux")]`); поведение macOS/Windows не меняется.
- Значения по умолчанию выставляются до создания потоков WebKit/GStreamer (в `run()` рядом с текущей настройкой `GST_PLUGIN_FEATURE_RANK`).
- Пользовательские оверрайды сохраняются: если `WEBKIT_GST_USE_PLAYBIN3` уже задан (в том числе `0`), не перезаписывать его; если задан `FASTVIEW_GST_RANK`, не трогать `GST_PLUGIN_FEATURE_RANK` (как и раньше).
- Новых зависимостей не добавлять.
- Не менять API `preview`/`prefetch`, формат `PreviewPayload`, схему кэша `v5`, токены/медиасервер и модель безопасности.
- Обязательные проверки перед сдачей: `npm run check`, `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `npm run build`, `npm run test:ui` (при отсутствии Playwright Chromium — с `CHROME_PATH`), плюс реальный Linux-стресс в приложении.

## Review Focus

- Долгое быстрое листание с возвратами (200+ переключений в одном запуске): после исправления каждый новый WebM снова даёт `ui: video playing`, нет `EGL_BAD_CONTEXT` и `Missing decoder: H.264`.
- Оверрайды окружения: `WEBKIT_GST_USE_PLAYBIN3=0` и `FASTVIEW_GST_RANK=...` действительно сохраняются; без переменных на Linux включаются оба дефолта.
- Обработка `error` у `<video>`: ошибка кода 2/3/4 приводит к ограниченному числу перезагрузок источника (`&r=1..3`), затем к записи `giving up` и остановке ретраев; нет бесконечного цикла и нет ретраев после смены файла/закрытия панели.
- Аудио, циклические короткие ролики, `autoplay=false`, постеры, `mediaUnavailable` и навигация по не-видео файлам не ломаются; `playbin3` не ломает аудио-поток.
- macOS и Windows не получают новых переменных/веток; существующий UI-стенд остаётся зелёным.

---

### Task 1: Linux: включить `playbin3` по умолчанию

**Files:**
- Modify: `src-tauri/src/lib.rs` (около текущей настройки `GST_PLUGIN_FEATURE_RANK`, строки 162–173)

**Interfaces:**
- Produces (private, только Linux):
  - `fn linux_gst_defaults(fastview_gst_rank: Option<&OsStr>, webkit_playbin3: Option<&OsStr>) -> Vec<(&'static str, &'static str)>`
  - возвращает `("GST_PLUGIN_FEATURE_RANK", "nvvp9dec:0,vavp9dec:0,vaapivp9dec:0")`, если `fastview_gst_rank` не задан; и `("WEBKIT_GST_USE_PLAYBIN3", "1")`, если `webkit_playbin3` не задан.
- В `run()` до `tauri::Builder::default()`: прочитать `std::env::var_os("FASTVIEW_GST_RANK")` и `std::env::var_os("WEBKIT_GST_USE_PLAYBIN3")`, для каждой пары из `linux_gst_defaults` выполнить `unsafe { std::env::set_var(key, value) }` (один блок `#[cfg(target_os = "linux")]`, до любых потоков).

- [ ] **Step 1: Написать падающий юнит-тест в `src-tauri/src/lib.rs`**

```rust
#[cfg(all(test, target_os = "linux"))]
mod gst_defaults_tests {
    use super::linux_gst_defaults;
    use std::ffi::OsStr;

    #[test]
    fn linux_defaults_include_vp9_rank_and_playbin3() {
        let got = linux_gst_defaults(None, None);
        assert!(got.contains(&("GST_PLUGIN_FEATURE_RANK", "nvvp9dec:0,vavp9dec:0,vaapivp9dec:0")));
        assert!(got.contains(&("WEBKIT_GST_USE_PLAYBIN3", "1")));
    }

    #[test]
    fn linux_defaults_respect_user_overrides() {
        assert_eq!(
            linux_gst_defaults(Some(OsStr::new("x")), None),
            vec![("WEBKIT_GST_USE_PLAYBIN3", "1")]
        );
        assert_eq!(
            linux_gst_defaults(None, Some(OsStr::new("0"))),
            vec![("GST_PLUGIN_FEATURE_RANK", "nvvp9dec:0,vavp9dec:0,vaapivp9dec:0")]
        );
        assert!(linux_gst_defaults(Some(OsStr::new("x")), Some(OsStr::new("0"))).is_empty());
    }
}
```

- [ ] **Step 2: Запустить тест и убедиться, что он не компилируется**

Run: `cargo test -p fastview linux_defaults`
Expected: FAIL — функция `linux_gst_defaults` ещё не определена.

- [ ] **Step 3: Реализовать `linux_gst_defaults` и применить дефолты в `run()`**

```rust
#[cfg(target_os = "linux")]
fn linux_gst_defaults(
    fastview_gst_rank: Option<&std::ffi::OsStr>,
    webkit_playbin3: Option<&std::ffi::OsStr>,
) -> Vec<(&'static str, &'static str)> {
    let mut defaults = Vec::new();
    if fastview_gst_rank.is_none() {
        defaults.push((
            "GST_PLUGIN_FEATURE_RANK",
            "nvvp9dec:0,vavp9dec:0,vaapivp9dec:0",
        ));
    }
    if webkit_playbin3.is_none() {
        defaults.push(("WEBKIT_GST_USE_PLAYBIN3", "1"));
    }
    defaults
}
```

Заменить существующий блок `if std::env::var("FASTVIEW_GST_RANK").is_err() { ... }` на:

```rust
#[cfg(target_os = "linux")]
{
    let rank = std::env::var_os("FASTVIEW_GST_RANK");
    let playbin3 = std::env::var_os("WEBKIT_GST_USE_PLAYBIN3");
    for (key, value) in linux_gst_defaults(rank.as_deref(), playbin3.as_deref()) {
        // Safety: выполняется до создания любых потоков/WebKit/GStreamer.
        unsafe { std::env::set_var(key, value) };
    }
}
```

Добавить комментарий, объясняющий причину: один `playbin` на каждый H.264-прокси в WebKitGTK 2.52 на этой связке приводит к `EGL_BAD_CONTEXT`/`no suitable plugins found` после серии переключений; `playbin3` устраняет исчерпание.

- [ ] **Step 4: Запустить тесты и проверки Rust**

Run: `cargo test -p fastview linux_defaults && cargo test --workspace`
Expected: PASS, 0 failed.

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/lib.rs
git commit -m "fix: default to playbin3 for media on Linux"
```

---

### Task 2: Frontend: обработка ошибок `<video>` и ограниченный retry

**Files:**
- Modify: `src/lib/PreviewPane.svelte` (эффект запуска видео)
- Modify: `package.json` (`test:ui`)
- Create: `tests/ui/media-error-test.mjs`
- Modify: `tests/ui/README.md`

**Interfaces:**
- Потребляет существующие `reloadSource()`, `attempts`, `cancelled`, `debugLog`, `url`, `starting` в `PreviewPane.svelte`.
- Поведение: на `error` у `<video>` вызвать `debugLog("video error code=... message=... ready=... url=...")`; если `attempts < 3` — `attempts += 1; reloadSource();`; иначе выставить локальный флаг `mediaFailed = true`, `starting = false`, залогировать `video error, giving up url=...` и больше не перезагружать/не вызывать `tryPlay` для этого источника.
- В `tryPlay`, `revive`, `progressTimer` и watchdog добавить ранний выход при `mediaFailed` или `element.error` (чтобы ошибка не запускала параллельные `play()`-ретраи).
- Слушатель `error` навешивается один раз на эффект и снимается в его cleanup вместе с остальными (`removeEventListener("error", onError)`).

- [ ] **Step 1: Создать `tests/ui/media-error-test.mjs` с падающей проверкой**

В тесте открыть `formats`, кликнуть `clip.mp4`, дождаться `video playing`, затем подменить `window.__TAURI_INTERNALS__.invoke`, чтобы складывать сообщения `debug_log` в `window.__logs`, и смоделировать ошибку:

```js
const v = page.locator(".preview video");
await v.evaluate((video) => {
  Object.defineProperty(video, "error", { configurable: true, value: { code: 4, message: "decode" } });
  video.dispatchEvent(new Event("error"));
});
await page.waitForFunction(() => (document.querySelector(".preview video")?.getAttribute("src") ?? "").includes("&r=1"));
```

Повторить `error` ещё два раза и проверить `&r=2`, `&r=3`; на четвёртый раз проверить, что `src` не изменился, а в `window.__logs` есть `video error, giving up`. Затем переключиться на другой ролик и убедиться, что новый `src` не содержит `r=` и ошибки старого ролика не вызывают ретраев. Запуск: `node tests/ui/make-preview.mjs && npm run build && CHROME_PATH=... node tests/ui/media-error-test.mjs`; до реализации ожидается FAIL (нет обработчика/логов/`&r=1`).

Добавить `node tests/ui/media-error-test.mjs` в `package.json` `test:ui` перед `stale-test.mjs` (stale-test перезаписывает `.site`). Описать тест в `tests/ui/README.md`.

- [ ] **Step 2: Реализовать обработчик `error` и флаг `mediaFailed` в `PreviewPane.svelte`**

В эффекте после объявления `let attempts = 0;` добавить `let mediaFailed = false;`; рядом с `armWatchdog`/`startPipeline` определить `onError` с логикой выше и зарегистрировать `element.addEventListener("error", onError)` (снимать в cleanup). В `tryPlay`, `revive`, `progressTimer`, `armWatchdog` добавить проверки `if (mediaFailed || element.error) return;` (для watchdog — не планировать новый таймер). `reloadSource` не должен перезапускать ретраи после `mediaFailed`.

- [ ] **Step 3: Запустить новый и все UI-тесты**

Run: `npm run build && CHROME_PATH=/home/siarhei-lukin/.cache/ms-playwright/chromium-1248/chrome-linux64/chrome npm run test:ui`
Expected: все проверки `OK`, `FAIL` — 0; в `media-error-test.mjs` видны `&r=1`, `&r=2`, `&r=3`, `giving up`.

- [ ] **Step 4: Commit**

```bash
git add src/lib/PreviewPane.svelte package.json tests/ui/media-error-test.mjs tests/ui/README.md
git commit -m "fix: retry and log video element errors"
```

---

### Task 3: Документация, полная проверка и реальный Linux-стресс

**Files:**
- Modify: `README.md` (раздел про видео/проверки)
- Modify (после реализации): граф MegaMemory (`fast-view`, `features/media-playback`, `frontend/preview-pane`, `testing-and-qa/ui-test-harness`, `architecture/versioning-and-toolchain` при необходимости)

- [ ] **Step 1: Обновить `README.md`**

В разделе конвейера превью/видео указать: на Linux по умолчанию включён `WEBKIT_GST_USE_PLAYBIN3=1` (обход `EGL_BAD_CONTEXT` и «Missing decoder: H.264» после многократных переключений WebM через H.264-прокси в WebKitGTK 2.52/NVIDIA); пользователь может переопределить `WEBKIT_GST_USE_PLAYBIN3=0` или задать своё значение; ошибки `<video>` логируются в `FASTVIEW_DEBUG_LOG` (`video error code=...`) и источник до трёх раз перезагружается с `&r=N`.

- [ ] **Step 2: Полный набор проверок**

Run:
```bash
npm run check
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm run build
CHROME_PATH=/home/siarhei-lukin/.cache/ms-playwright/chromium-1248/chrome-linux64/chrome npm run test:ui
```
Expected: все команды завершаются с кодом 0; UI-тесты: 0 `FAIL`.

- [ ] **Step 3: Реальный Linux/WebKitGTK-стресс**

Запустить собранное приложение на папке с 69 WebM (`.../game/images/animation`) с `FASTVIEW_DEBUG_LOG=/tmp/fv-media.log`; прогнать не менее 3 циклов быстрого переключения (~200+ переключений, с возвратами к предыдущим файлам — через стрелки или D-Bus `ShowFile` каждые ~0.75 с). Ориентир из диагностики: 214 переключений за 160 с, все 214 с `ui: video playing`. Проверить:
- в логе число `ui: video playing` растёт на каждом новом ролике до конца прогона; нет серии пропусков после ~50–100 переключений;
- при `GST_DEBUG=3` в stderr нет `EGL_BAD_CONTEXT`, `Failed to create context`, `no suitable plugins found`, `Missing decoder: H.264`;
- `WEBKIT_GST_USE_PLAYBIN3=0` (оверрайд) запускает приложение и проигрывает видео как раньше;
- аудио (mp3/ogg) и короткие зацикленные WebM работают.
Если реальный стресс ещё воспроизводит сбой, остановиться и не считать задачу выполненной: план требует доработать обход (не отключать проверку).

- [ ] **Step 4: Обновить MegaMemory и закоммитить документацию**

Обновить концепты `fast-view`, `features/media-playback`, `frontend/preview-pane`, `testing-and-qa/ui-test-harness` (playbin3-дефолт, обработка ошибок/reload, новый UI-тест, Linux-стресс). Закоммитить документацию отдельно:

```bash
git add README.md
git commit -m "docs: describe Linux playbin3 video fix"
```
