# fast_view

Быстрый просмотр файлов в Linux по клавише Space.

## Статус

Версия 1.8.0: просмотр файлов по Space, каталог, текст/код, изображения,
PDF, офис, таблицы, архивы, шрифты, hex, настройки, ru/en,
интеграция с Nautilus и Dolphin.

## Установка

Готовые пакеты: `.deb` и `.AppImage` (см. релизы GitHub).

    sudo apt install ./fastview_1.0.0_amd64.deb
    # или
    chmod +x fastview_1.0.0_amd64.AppImage
    ./fastview_1.0.0_amd64.AppImage ~/Downloads

Зависимости: `libwebkit2gtk-4.1-0`, `libgtk-3-0`.
Рекомендуются: `ffmpeg` (видео-превью), `libreoffice-core` (офис→PDF) и
`poppler-utils` (PDF-страницы).

Примечания по пакетам:

- `.deb` тянет `libwebkit2gtk-4.1-0` и `libgtk-3-0`; LibreOffice и poppler —
  рекомендации, без них офис/PDF покажут подсказку.
- `.AppImage` несёт WebKit и GStreamer внутри (~85 МБ), поэтому работает на
  любом дистрибутиве; системные `soffice`/`pdftoppm` всё равно нужны.
  Для видео/аудио в AppImage могут понадобиться системные
  `gstreamer1.0-plugins-base/good` — с `.deb` используется системный WebKit.
- D-Bus-сервис намеренно не ставится пакетом, чтобы не перезаписывать файл
  Sushi; интеграция включается пользовательским скриптом ниже.

Интеграция с файловыми менеджерами (Space в Nautilus, меню Dolphin):

    ./scripts/install-integration.sh /usr/bin/fastview
    ./scripts/install-integration.sh --uninstall

## Сборка релиза

    npm run tauri build
    # target/release/bundle/deb/*.deb
    # target/release/bundle/appimage/*.AppImage

Иконка приложения сгенерирована в ComfyUI (FLUX 3 Klein) и лежит в
`data/icon-flux.png`; из неё собираются все размеры через `npm run tauri icon`.

Тег `v*` запускает `.github/workflows/release.yml`: проверки, сборка пакетов
и GitHub-релиз.

    git tag v1.0.0
    git push origin v1.0.0

## Разработка

    sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev \
      libayatana-appindicator3-dev libxdo-dev
    npm install
    ./scripts/gen-fixtures.sh
    FASTVIEW_DIR="$PWD/fixtures" npm run tauri dev

## Запуск собранного бинарника

    npm run tauri build -- --no-bundle   # самодостаточный target/release/fastview
    ./target/release/fastview ~/Downloads

    fastview ~/Downloads                  # папка
    fastview ~/Downloads/file.txt         # папка + выбор файла
    fastview --preview ~/Downloads/a.pdf  # сразу открыть превью

Повторный запуск не создаёт второе окно: путь уходит в уже открытое.

### Важно про `cargo build`

Бинарник из `cargo build -p fastview` (`target/debug/fastview`) собирается в
dev-режиме и **не встраивает** фронтенд: он открывает `http://localhost:1420`.
Без запущенного Vite в окне будет «Could not connect to localhost: Connection
refused». Для такого запуска нужен `npm run tauri dev`; standalone-бинарник
получается только через `tauri build`.

## Клавиши

- `Space` — открыть/закрыть превью
- `Esc` — закрыть превью или диалог
- `←/→` — соседний файл
- `Home/End` — начало/конец списка
- `Enter` — войти в папку или открыть файл системным приложением
- `Backspace` — на уровень выше
- `/` — поиск по имени, `Esc` — выйти из поиска
- `H` — hex-дамп текущего файла
- `PgUp/PgDn` — прокрутка превью

## Офис и тяжёлые форматы

- `doc/docx/odt/rtf/ppt/pptx/odp` → LibreOffice headless → PDF → `pdftoppm`
  (первые 5 страниц). Конвертация сериализована очередью, таймаут 60 с,
  результат кэшируется в `~/.cache/fastview/office`.
- PDF открывается сразу страницами-картинками (110 dpi), кэш в
  `~/.cache/fastview/pdf`.
- `csv/tsv/xlsx/xls/ods` → таблица (первый лист, до 200 строк × 50 колонок,
  ячейки обрезаются до 200 символов). XLSX/ODS читаются нативно (calamine).
- `zip/tar/tar.gz/tgz/7z/rar` → список содержимого (до 2000 записей);
  zip и 7z читаются и распаковываются нативно (Rust), rar — через CLI `7z`
  (пакет `7zip`, добавлен в рекомендации).
- `.rpa` (Ren'Py 2.0/3.0/3.2/4.0), `.zip` и `.7z` распаковываются нативно,
  без внешних утилит: двойной клик или кнопка «Распаковать» открывает диалог
  выбора папки (нативный GTK-пикер) с кнопкой «Создать папку».
  Последний путь распаковки запоминается в `settings.json` и предлагается
  по умолчанию в следующий раз. Пути проверяются от path traversal.
- `html/htm` → iframe с `sandbox` и собственной CSP (скрипты запрещены).
- `ttf/otf/woff/woff2` → образец шрифта через `@font-face`.
- Тяжёлые форматы (офис, архивы, PDF, шрифты, медиа) не участвуют в prefetch,
  чтобы листание не запускало конвертацию соседей.

Системные зависимости: `libreoffice-writer/calc/impress`, `poppler-utils`.

## Конвейер превью

- Рендереры выбираются по классификации: текст, картинка, fallback.
  Реестр живёт в `fastview-core`, поэтому тестируется без GUI.
- LRU-кэш на 32 МБ: ключ — путь + mtime + размер, поэтому правка файла
  автоматически сбрасывает устаревшее превью.
- Новый запрос превью отменяет предыдущий (кооперативная отмена через
  `AtomicBool`), а prefetch прекращается при смене поколения запросов.
- После открытия превью приложение в фоне готовит соседей ±1 — листание
  стрелками идёт из кэша.
- Протокол поддерживает `Range: bytes=…` (206 + `Content-Range`) для файлов;
  ответ ограничен 16 МБ на диапазон.
- Видео и аудио отдаются не через `fastview://`, а через локальный
  HTTP-сервер на `127.0.0.1` (WebKitGTK не проигрывает медиа с кастомной
  схемы). Сервер слушает только loopback, доступ — по случайному токену,
  поддерживает Range и seeking; лимита 64 МБ для медиа нет.
- Видео, кроме MP4, играется через H.264-прокси: WebKitGTK на этой связке
  (WebKit + GStreamer + VP9) примерно в половине случаев не выдаёт кадры для
  WebM (`readyState=2`, `currentTime=0`, без ошибок), поэтому приложение
  заранее перекодирует клип `ffmpeg`-ом в `~/.cache/fastview/video`
  (`libx264 -preset veryfast -crf 23`, аудио AAC, `+faststart`) и отдаёт
  плееру готовый MP4. Кэш ограничен 512 МБ, старые прокси вытесняются.
  Без `ffmpeg` или для файлов больше 256 МБ играется исходный файл, как
  раньше. Транскод отменяется, если пользователь ушёл к другому файлу.
- Пока готовится прокси или не пришёл первый кадр, вместо чёрного
  прямоугольника панель показывает кадр-подложку (`ffmpeg -ss 0.5 -frames:v 1`,
  кэш `~/.cache/fastview/video/posters`, лимит 128 МБ) и спиннер
  «Декодирование…»; подложка исчезает, когда видео реально пошло.
- Лимиты: текст — 2 МБ, hex — 32 КБ, инлайн-картинка — 64 МБ,
  запись в кэш — не больше его бюджета.

## Бинарники и hex

- Тип определяется по расширению, магии (`infer`) и эвристике NUL/UTF-16;
  ISO и образы дисков с нулевого начала больше не принимаются за текст.
- Бинарный файл (ELF, ISO, .bin, PDF, архивы, медиа) открывает диалог:
  «Открыть в системе / Hex / Отмена».
- Галочка «Запомнить выбор» держит решение до конца сессии
  (`sessionStorage`), тогда диалог для таких файлов больше не появляется.
- Hex-дамп: смещение, 16 байт, ASCII-колонка; первые 32 КБ, остальное
  помечается как обрезанное. Доступен и напрямую по `H`.

## Файловый менеджер

- У папок в списке — иконка папки; если внутри есть подпапки, показывается
  стопка из трёх папок. Клик по иконке входит в папку
- Кнопка «Автоплей» в тулбаре включает/выключает автоплей видео (по умолчанию
  включён, настройка сохраняется)
- Наведение на видеофайл открывает правую панель и запускает видео без звука;
  перебор видео курсором или стрелками (при включённом автоплее) переключает
  панель и перезапускает плеер.
  Курсор можно увести в панель (controls), уход из панели закрывает hover-превью;
  клик внутри панели закрепляет её, наведение при этом продолжает
  переключать видео
- Правый клик по файлу — контекстное меню
- `F2` — переименовать, `Delete` — в корзину (с подтверждением)
- `Ctrl+C` / `Ctrl+X` / `Ctrl+V` — копировать/вырезать/вставить,
  совпадения имён получают суффикс ` (1)`
- `Ctrl+Shift+N` — новая папка, `F5` — обновить
- Перемещение папки в саму себя блокируется, удаление открытой корневой
  папки запрещено; всё остальное — под контролем разрешённых корней

## Производительность

- Список виртуализирован: в DOM ~40 строк при любом размере папки.
- Обход 20 000 файлов ядром — ~25 мс (`cargo run --release -p fastview-core
  --example bench_list -- fixtures/edge/many-files`).
- Изменения в открытой папке приходят через `notify`/inotify и обновляют
  список без F5 (с дебаунсом 200 мс).
- Миниатюры картинок отдаются протоколом `fastview://…&thumb=48`
  (декодирование и resize на стороне Rust).

## Интеграция с файловыми менеджерами

    npm run tauri build -- --no-bundle
    ./scripts/install-integration.sh

Скрипт ставит в `~/.local/share`:

- `dbus-1/services/org.gnome.NautilusPreviewer.service` с `Exec=<bin> --daemon`
  (D-Bus сам запустит fastview при первом Space в Nautilus);
- `kio/servicemenus/fastview.desktop` — пункт «fastview → Быстрый просмотр»
  в Dolphin.

Поведение: Space открывает наше окно на выбранном файле, повторный Space
(`closeIfShown=true`) скрывает его. `--daemon` стартует скрыто и показывает
окно только по вызову ShowFile.

Откат: `./scripts/install-integration.sh --uninstall` (возвращает системный
Sushi — user-level сервис имеет приоритет над `/usr/share`).

## Настройки

`~/.config/fastview/settings.json`:

- `sortKey` / `sortDesc` — сортировка списка;
- `showHidden` — показывать скрытые файлы (кнопка «Скрытые»);
- `locale` — `ru`/`en` (кнопка EN/RU), пусто — по языку системы;
- `lastExtractDir` — последняя папка распаковки RPA.

Изменения сохраняются автоматически. Язык влияет на интерфейс, подсказки,
даты и формат размеров. Drag&drop файла или папки в окно открывает её.

## D-Bus

Пока fastview запущен, он занимает имя `org.gnome.NautilusPreviewer`,
поэтому Space в Nautilus должен открывать наше окно вместо Sushi.
Если fastview не запущен, D-Bus активирует штатный Sushi — постоянный
перехват потребует установки своего `.service`-файла (шаг выпуска).

Окно помечается transient-for к родителю Nautilus через `WM_TRANSIENT_FOR`
на X11/XWayland. На чистом Wayland `parent_xid` равен нулю, и эта привязка
не применяется.

Проверка сервиса вручную:

    gdbus call --session --dest org.gnome.NautilusPreviewer \
      --object-path /org/gnome/NautilusPreviewer \
      --method org.gnome.NautilusPreviewer.ShowFile \
      "file://$PWD/fixtures/images/pixel.png" 0 false

## Проверки

    npm run check
    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets -- -D warnings
    cargo test --workspace

## Лицензия

GPL-2.0 (см. `LICENSE`).
