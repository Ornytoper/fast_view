# UI-проверки (Chromium + мок Tauri API)

Стенд собирает сайт приложения (`build/`) с подменой `window.__TAURI_INTERNALS__`
и гоняет сценарии в настоящем браузере. Нужен `ffmpeg` для тестовых роликов
(создаются один раз, лежат в `fixtures/`) и Chromium из Playwright.

## Запуск

    npm install                 # playwright-core в devDependencies
    npm run build               # сайт с последним фронтендом
    npm run test:ui             # сайт + все проверки

Или по шагам:

    node tests/ui/make-preview.mjs     # собрать стенд в tests/ui/.site
    node tests/ui/media-test.mjs       # видео, навигация, диалоги
    node tests/ui/media-unavailable-test.mjs  # ошибка подготовки видео
    node tests/ui/media-error-test.mjs # ошибка <video>: логи и ограниченный retry
    node tests/ui/unity-test.mjs       # Unity-архивы
    node tests/ui/page-keys-test.mjs   # PgUp/PgDn из поиска/видео/iframe

## Переменные

- `CHROME_PATH` — путь к Chromium (по умолчанию — Chromium из Playwright
  в `~/.cache/ms-playwright`).

## Что проверяется

Навигация (вверх/назад/история), запуск видео (клик/Space/стрелки,
наведение не запускает), зацикливание коротких клипов, мультивыбор
(Shift/Ctrl/Ctrl+A), корзина, диалоги (удаление/распаковка/пароль),
прогресс распаковки, поиск с дебаунсом, AVIF-перекодирование,
сохранение последней папки, PgUp/PgDn при фокусе в поиске, на нативных
контролах видео и внутри HTML-iframe, а также состояние недоступного видео
с объяснением, скрытием старого ролика и открытием файла системным приложением.
`media-error-test.mjs` проверяет обработку `error` у `<video>`: запись причины
в `debug_log`, перезагрузку источника с `&r=1..3`, остановку после исчерпания
попыток (`giving up`) и сброс ретраев при переходе на другой ролик.

Сайт пишется в `tests/ui/.site` (в git не попадает).
