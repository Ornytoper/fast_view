import type { Entry } from "./types";
import { protocolUrl } from "./api";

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

const VIDEO_EXTS = new Set(["mp4", "webm", "mkv", "mov", "avi", "m4v"]);

export function isVideo(entry: Entry): boolean {
  return !entry.isDir && !!entry.ext && VIDEO_EXTS.has(entry.ext);
}

const IMAGE_EXTS = new Set([
  "png",
  "jpg",
  "jpeg",
  "gif",
  "webp",
  "bmp",
  "avif",
  "tif",
  "tiff",
  "ico",
  "svg",
  "rpgmvp",
]);

export function isImage(entry: Entry): boolean {
  return !entry.isDir && !!entry.ext && IMAGE_EXTS.has(entry.ext);
}

/// Форматы, для которых есть «Распаковать»: RPA/ZIP/7z/RAR/PCK.
const EXTRACTABLE_EXTS = new Set(["rpa", "zip", "7z", "pck", "rar"]);

export function isExtractable(entry: Entry): boolean {
  return !entry.isDir && !!entry.ext && EXTRACTABLE_EXTS.has(entry.ext);
}

const THUMB_EXTS = new Set([
  "png",
  "jpg",
  "jpeg",
  "gif",
  "webp",
  "bmp",
  "avif",
  "tif",
  "tiff",
  "rpgmvp",
]);

export function thumbUrl(entry: Entry, size = 48): string | null {
  if (!entry.ext || !THUMB_EXTS.has(entry.ext)) return null;
  const pixels = Math.min(512, Math.max(16, Math.round(size)));
  return protocolUrl(entry.path, `&thumb=${pixels}`);
}

export const ICON_SIZES = [20, 28, 36, 48, 64, 80, 96] as const;

export function nearestIconSize(value: number): number {
  return ICON_SIZES.reduce((best, size) =>
    Math.abs(size - value) < Math.abs(best - value) ? size : best,
  );
}
