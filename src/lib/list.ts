import type { Entry } from "./types";

export type SortKey = "name" | "size" | "modified";

export const SORT_LABELS: Record<SortKey, string> = {
  name: "Имя",
  size: "Размер",
  modified: "Дата",
};

function compareNames(a: Entry, b: Entry): number {
  return a.name.localeCompare(b.name, undefined, {
    sensitivity: "base",
    numeric: true,
  });
}

/** Папки всегда сверху. */
export function sortEntries(
  entries: Entry[],
  key: SortKey,
  desc: boolean,
): Entry[] {
  const sorted = [...entries];
  const direction = desc ? -1 : 1;

  sorted.sort((a, b) => {
    if (a.isDir !== b.isDir) return a.isDir ? -1 : 1;

    let result = 0;
    switch (key) {
      case "size":
        result = a.size - b.size;
        break;
      case "modified":
        result = (a.modifiedMs ?? 0) - (b.modifiedMs ?? 0);
        break;
      default:
        result = compareNames(a, b);
    }

    if (result !== 0) return result * direction;
    return compareNames(a, b);
  });

  return sorted;
}

export function filterEntries(entries: Entry[], query: string): Entry[] {
  const needle = query.trim().toLocaleLowerCase();
  if (!needle) return entries;
  return entries.filter((entry) =>
    entry.name.toLocaleLowerCase().includes(needle),
  );
}

const THUMB_EXTS = new Set([
  "png",
  "jpg",
  "jpeg",
  "gif",
  "webp",
  "bmp",
  "tif",
  "tiff",
]);

export function thumbUrl(entry: Entry): string | null {
  if (!entry.ext || !THUMB_EXTS.has(entry.ext)) return null;
  return `fastview://localhost/?p=${encodeURIComponent(entry.path)}&thumb=48`;
}
