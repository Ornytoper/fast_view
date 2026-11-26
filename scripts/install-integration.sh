#!/usr/bin/env bash
# Устанавливает интеграцию fastview для текущего пользователя:
#   * D-Bus-сервис org.gnome.NautilusPreviewer (Space в Nautilus)
#   * ServiceMenu для Dolphin
#
# Использование:
#   ./scripts/install-integration.sh [путь к бинарнику]
#   ./scripts/install-integration.sh --uninstall
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
SERVICE="$DATA_HOME/dbus-1/services/org.gnome.NautilusPreviewer.service"
SERVICEMENU="$DATA_HOME/kio/servicemenus/fastview.desktop"

if [ "${1:-}" = "--uninstall" ]; then
  rm -f "$SERVICE" "$SERVICEMENU"
  echo "Удалено:"
  echo "  $SERVICE"
  echo "  $SERVICEMENU"
  echo "Перезапустите Nautilus: nautilus -q"
  exit 0
fi

BIN="${1:-$ROOT/target/release/fastview}"
BIN="$(readlink -f "$BIN")"

if [ ! -x "$BIN" ]; then
  echo "Бинарник не найден или не исполняемый: $BIN" >&2
  echo "Сначала соберите: npm run tauri build -- --no-bundle" >&2
  exit 1
fi

mkdir -p "$(dirname "$SERVICE")" "$(dirname "$SERVICEMENU")"

sed "s|@BIN@|$BIN|g" "$ROOT/data/org.gnome.NautilusPreviewer.service" > "$SERVICE"
sed "s|@BIN@|$BIN|g" "$ROOT/data/fastview-servicemenu.desktop" > "$SERVICEMENU"

echo "Установлено:"
echo "  $SERVICE"
echo "  $SERVICEMENU"
echo
echo "Nautilus: перезапустите (nautilus -q); Space на файле откроет fastview."
echo "Dolphin: пункт «fastview → Быстрый просмотр» в контекстном меню."
echo "Откат: $0 --uninstall"
