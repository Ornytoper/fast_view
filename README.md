# fast_view

Быстрый просмотр файлов в Linux по клавише Space.

## Статус

Шаг 3: виртуальный список (20 000 файлов), поиск, сортировка, миниатюры
и отслеживание изменений папки без перезагрузки.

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
- `PgUp/PgDn` — прокрутка превью

## Производительность

- Список виртуализирован: в DOM ~40 строк при любом размере папки.
- Обход 20 000 файлов ядром — ~25 мс (`cargo run --release -p fastview-core
  --example bench_list -- fixtures/edge/many-files`).
- Изменения в открытой папке приходят через `notify`/inotify и обновляют
  список без F5 (с дебаунсом 200 мс).
- Миниатюры картинок отдаются протоколом `fastview://…&thumb=48`
  (декодирование и resize на стороне Rust).

## D-Bus

Пока fastview запущен, он занимает имя `org.gnome.NautilusPreviewer`,
поэтому Space в Nautilus должен открывать наше окно вместо Sushi.
Если fastview не запущен, D-Bus активирует штатный Sushi — постоянный
перехват потребует установки своего `.service`-файла (шаг выпуска).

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
