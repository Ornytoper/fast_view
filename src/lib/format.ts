export function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 ** 2) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 ** 3) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
  return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
}

const dateFormats = new Map<string, Intl.DateTimeFormat>();

function formatter(locale: string): Intl.DateTimeFormat {
  let instance = dateFormats.get(locale);
  if (!instance) {
    instance = new Intl.DateTimeFormat(locale, {
      day: "2-digit",
      month: "short",
      year: "numeric",
      hour: "2-digit",
      minute: "2-digit",
    });
    dateFormats.set(locale, instance);
  }
  return instance;
}

export function formatDate(ms: number | null, locale = "ru-RU"): string {
  if (ms === null) return "—";
  return formatter(locale).format(new Date(ms));
}

/**
 * Родительский каталог. Понимает Windows-пути, включая verbatim-форму
 * `\\?\D:\…` (её отдаёт canonicalize в Rust): корень диска — `D:\`,
 * выше которого родителя нет.
 */
export function parentDir(path: string): string {
  const winRoot = /^(\\\\\?\\[A-Za-z]:\\|[A-Za-z]:\\)/.exec(path);
  if (winRoot) {
    const root = winRoot[0];
    const rest = path.slice(root.length);
    if (!rest) return path;
    const cut = rest.lastIndexOf("\\");
    return cut < 0 ? root : root + rest.slice(0, cut);
  }
  const cut = path.lastIndexOf("/");
  if (cut <= 0) return "/";
  return path.slice(0, cut);
}
