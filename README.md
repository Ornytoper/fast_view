# fast_view

Быстрый просмотр файлов в Linux по клавише Space.

## Статус

Шаг 1: список файлов + превью текста и картинок.

## Разработка

    sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev \
      libayatana-appindicator3-dev libxdo-dev
    npm install
    ./scripts/gen-fixtures.sh
    FASTVIEW_DIR="$PWD/fixtures" npm run tauri dev

## Клавиши

- Space — открыть/закрыть превью
- Esc — закрыть
- ↑/↓ — выбор
- Enter — открыть системным приложением

## Проверки

    npm run check
    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets -- -D warnings
    cargo test -p fastview-core

## Лицензия

GPL-2.0 (см. `LICENSE`).
