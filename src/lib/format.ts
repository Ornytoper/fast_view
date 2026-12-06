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
 * Корень UNC-пути и остаток после него.
 *
 * Windows отдаёт шару как `\\server\share` или verbatim
 * `\\?\UNC\server\share`. Выше шары в fastview родителя нет.
 */
export function uncRoot(
  path: string,
): { root: string; rest: string } | null {
  const verbatim = /^\\\\\?\\UNC\\([^\\]+)\\([^\\]+)(.*)$/i.exec(path);
  if (verbatim) {
    return {
      root: `\\\\?\\UNC\\${verbatim[1]}\\${verbatim[2]}`,
      rest: verbatim[3] ?? "",
    };
  }
  const plain = /^\\\\([^\\?][^\\]*)\\([^\\]+)(.*)$/.exec(path);
  if (plain) {
    return {
      root: `\\\\${plain[1]}\\${plain[2]}`,
      rest: plain[3] ?? "",
    };
  }
  return null;
}

/**
 * Родительский каталог. Понимает Windows-пути, включая verbatim-форму
 * `\\?\D:\…` (её отдаёт canonicalize в Rust): корень диска — `D:\`,
 * выше которого родителя нет; для UNC родитель — `\\server\share`.
 */
/**
 * Путь для показа человеку и подстановки в диалоги. Rust отдаёт
 * канонические пути в verbatim-форме `\\?\D:\…` (Windows) — префикс
 * нужен файловой системе, но не пользователю; обе формы равнозначны.
 */
export function displayPath(path: string): string {
  if (path.startsWith("\\\\?\\UNC\\")) return `\\\\${path.slice(8)}`;
  if (path.startsWith("\\\\?\\")) return path.slice(4);
  return path;
}

export function parentDir(path: string): string {
  const unc = uncRoot(path);
  if (unc) {
    if (!unc.rest) return path;
    const rest = unc.rest.replace(/^\\/, "");
    const cut = rest.lastIndexOf("\\");
    return cut < 0 ? unc.root : `${unc.root}\\${rest.slice(0, cut)}`;
  }
  // \\server без шары: выше подниматься некуда.
  if (/^\\\\[^\\]+\\?$/.test(path)) return path;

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
