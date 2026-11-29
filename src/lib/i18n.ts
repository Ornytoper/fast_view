import { derived, writable } from "svelte/store";

export type Locale = "ru" | "en";

type Dictionary = Record<string, string>;

const ru: Dictionary = {
  folder: "Папка",
  file: "Файл",
  items: "объектов",
  path: "Путь",
  search: "Поиск (/)",
  up: "Наверх (Backspace)",
  drive: "Диск",
  openFolder: "Открыть папку",
  back: "Назад (Alt+←)",
  forward: "Вперёд (Alt+→)",
  iconSize: "Размер миниатюр",
  iconSmaller: "Уменьшить миниатюры (Ctrl+-)",
  iconLarger: "Увеличить миниатюры (Ctrl+=)",
  extract: "Распаковать",
  extracting: "Распаковка…",
  filesProgress: "Файлов: {done} из {total}",
  extracted: "Извлечено файлов: {files}",
  openExtracted: "Открыть папку",
  open: "Открыть",
  rename: "Переименовать",
  copy: "Копировать",
  cut: "Вырезать",
  paste: "Вставить",
  delete: "Удалить",
  newFolder: "Новая папка",
  save: "Сохранить",
  close: "Закрыть",
  browse: "Обзор…",
  extractTo: "Куда распаковать",
  extractTitle: "Распаковка архива",
  password: "Пароль",
  passwordHint: "Архив защищён паролем",
  wrongPassword: "Неверный пароль",
  createFolder: "Создать папку",
  deleteTitle: "Переместить «{name}» в корзину?",
  deleteHint: "Файл или папку можно восстановить из корзины.",
  deleteTitleMany: "Переместить выбранное в корзину?",
  deleteCount: "Объектов: {count}",
  copiedMany: "Скопировано: {count}",
  cutMany: "Вырезано: {count}",
  selectedCount: "Выбрано: {count}",
  copied: "Скопировано: {name}",
  cutDone: "Вырезано: {name}",
  pasted: "Вставлено файлов: {count}",
  renamed: "Переименовано",
  folderCreated: "Папка создана",
  deleted: "Перемещено в корзину",
  refresh: "Обновить",
  autoplay: "Автоплей",
  autoplayHint: "Запускать видео при переключении стрелками",
  hidden: "Скрытые",
  language: "Язык",
  sortName: "Имя",
  sortSize: "Размер",
  sortModified: "Дата",
  loading: "Загрузка…",
  decoding: "Декодирование…",
  binary: "бинарный файл",
  openExternal: "Открыть в системе",
  cancel: "Отмена",
  remember: "Запомнить выбор до конца сессии",
  truncated: "… файл обрезан",
  hexDump: "hex-дамп",
  hexTruncated: "… показаны первые {bytes} байт из {size}",
  sheet: "Лист",
  tableTruncated: "показаны первые строки",
  entries: "{count} записей",
  archiveTruncated: "список обрезан",
  pageShort: "стр. {number}",
  pdfSummary: "PDF · {pages} стр.",
  showingFirst: "показаны первые {count}",
  pdfLoading: "Открываю PDF…",
  textExtracted: "Текст извлечён без форматирования; для постраничного вида установите LibreOffice",
  pasteShortcutHint: "Вставить текст в поле можно через Cmd+V",
  footer: "Space — закрыть · H — hex · ↑↓ — выбор · PgUp/PgDn — прокрутка · Enter — открыть",
  folderReason: "Папка — Enter, чтобы открыть (сетка превью появится позже)",
};

const en: Dictionary = {
  folder: "Folder",
  file: "File",
  items: "items",
  path: "Path",
  search: "Search (/)",
  up: "Up (Backspace)",
  drive: "Drive",
  openFolder: "Open folder",
  back: "Back (Alt+←)",
  forward: "Forward (Alt+→)",
  iconSize: "Thumbnail size",
  iconSmaller: "Smaller thumbnails (Ctrl+-)",
  iconLarger: "Larger thumbnails (Ctrl+=)",
  extract: "Extract",
  extracting: "Extracting…",
  filesProgress: "Files: {done} of {total}",
  extracted: "Extracted files: {files}",
  openExtracted: "Open folder",
  open: "Open",
  rename: "Rename",
  copy: "Copy",
  cut: "Cut",
  paste: "Paste",
  delete: "Delete",
  newFolder: "New folder",
  save: "Save",
  close: "Close",
  browse: "Browse…",
  extractTo: "Extract to",
  extractTitle: "Extract archive",
  password: "Password",
  passwordHint: "This archive is password-protected",
  wrongPassword: "Wrong password",
  createFolder: "Create folder",
  deleteTitle: "Move “{name}” to trash?",
  deleteHint: "You can restore it from the trash.",
  deleteTitleMany: "Move selected items to trash?",
  deleteCount: "Items: {count}",
  copiedMany: "Copied: {count}",
  cutMany: "Cut: {count}",
  selectedCount: "Selected: {count}",
  copied: "Copied: {name}",
  cutDone: "Cut: {name}",
  pasted: "Files pasted: {count}",
  renamed: "Renamed",
  folderCreated: "Folder created",
  deleted: "Moved to trash",
  refresh: "Refresh",
  autoplay: "Autoplay",
  autoplayHint: "Open and play video when hovering",
  hidden: "Hidden",
  language: "Language",
  sortName: "Name",
  sortSize: "Size",
  sortModified: "Date",
  loading: "Loading…",
  decoding: "Decoding…",
  binary: "binary file",
  openExternal: "Open externally",
  cancel: "Cancel",
  remember: "Remember this choice for the session",
  truncated: "… file truncated",
  hexDump: "hex dump",
  hexTruncated: "… showing first {bytes} of {size} bytes",
  sheet: "Sheet",
  tableTruncated: "showing first rows",
  entries: "{count} entries",
  archiveTruncated: "list truncated",
  pageShort: "p. {number}",
  pdfSummary: "PDF · {pages} pages",
  showingFirst: "showing first {count}",
  pdfLoading: "Opening PDF…",
  textExtracted: "Text extracted without formatting; install LibreOffice for a page-by-page view",
  pasteShortcutHint: "Use Cmd+V to paste text into the field",
  footer: "Space — close · H — hex · ↑↓ — select · PgUp/PgDn — scroll · Enter — open",
  folderReason: "Folder — press Enter to open (grid preview comes later)",
};

const dictionaries: Record<Locale, Dictionary> = { ru, en };

export const locale = writable<Locale>("ru");

export function detectLocale(preferred?: string): Locale {
  const source =
    preferred || (typeof navigator !== "undefined" ? navigator.language : "ru");
  return source.toLowerCase().startsWith("ru") ? "ru" : "en";
}

export function dateLocale(value: Locale): string {
  return value === "ru" ? "ru-RU" : "en-GB";
}

export const t = derived(locale, ($locale) => {
  return (key: string, params?: Record<string, string | number>): string => {
    let text = dictionaries[$locale][key] ?? key;
    if (params) {
      for (const [name, value] of Object.entries(params)) {
        text = text.replaceAll(`{${name}}`, String(value));
      }
    }
    return text;
  };
});
