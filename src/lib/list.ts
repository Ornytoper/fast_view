import type { Entry } from "./types";
import { protocolUrl } from "./api";

export type SortKey = "name" | "size" | "modified";

export const SORT_LABELS: Record<SortKey, string> = {
  name: "Имя",
  size: "Размер",
  modified: "Дата",
};

/// Один Collator на весь модуль: `localeCompare` с опциями создаёт
/// сравнение заново на каждый вызов, а в сортировке это десятки тысяч
/// вызовов на большом каталоге.
const nameCollator = new Intl.Collator(undefined, {
  sensitivity: "base",
  numeric: true,
});

function compareNames(a: Entry, b: Entry): number {
  return nameCollator.compare(a.name, b.name);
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
        return compareNames(a, b) * direction;
    }

    if (result !== 0) return result * direction;
    return compareNames(a, b);
  });

  return sorted;
}

/// Имена в нижнем регистре считаются один раз на запись: при вводе запроса
/// `filterEntries` перебирает весь каталог, и повторный `toLocaleLowerCase`
/// на каждый символ создавал бы тысячи строк.
const lowerNames = new WeakMap<Entry, string>();

function lowerName(entry: Entry): string {
  let name = lowerNames.get(entry);
  if (name === undefined) {
    name = entry.name.toLocaleLowerCase();
    lowerNames.set(entry, name);
  }
  return name;
}

export function filterEntries(entries: Entry[], query: string): Entry[] {
  const needle = query.trim().toLocaleLowerCase();
  if (!needle) return entries;
  return entries.filter((entry) => lowerName(entry).includes(needle));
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
  "bgb",
]);

export function isImage(entry: Entry): boolean {
  return !entry.isDir && !!entry.ext && IMAGE_EXTS.has(entry.ext);
}

/// Форматы, для которых есть «Распаковать»: RPA/ZIP/7z/RAR/PCK.
const EXTRACTABLE_EXTS = new Set(["rpa", "zip", "7z", "pck", "rar"]);

export function isExtractable(entry: Entry): boolean {
  return !entry.isDir && !!entry.ext && EXTRACTABLE_EXTS.has(entry.ext);
}

/// Ресурсы Unity: бандлы, serialized-файлы и папки `*_Data` сборки.
const UNITY_EXTS = new Set([
  "unity3d",
  "unityweb",
  "unityraw",
  "bundle",
  "assets",
]);

export function isUnity(entry: Entry): boolean {
  if (entry.isDir) return /_data$/i.test(entry.name);
  return !!entry.ext && UNITY_EXTS.has(entry.ext);
}

/// Тип архива для иконки в списке. У каждого своя форма и цвет: на 20 px
/// подпись не читается, а силуэт и оттенок — да.
export type ArchiveKind = "zip" | "rar" | "7z" | "pck" | "rpa" | "unity" | "tar" | null;

const ARCHIVE_ICONS: Record<string, Exclude<ArchiveKind, null>> = {
  zip: "zip",
  rar: "rar",
  "7z": "7z",
  pck: "pck",
  rpa: "rpa",
  tar: "tar",
  tgz: "tar",
  gz: "tar",
  bz2: "tar",
  xz: "tar",
  zst: "tar",
  "7z.001": "7z",
};

/// null — рисовать обычный символ (`icon()` в списке).
export function archiveKind(entry: Entry): ArchiveKind {
  if (entry.isDir) return null;
  if (isUnity(entry)) return "unity";
  return entry.ext ? (ARCHIVE_ICONS[entry.ext] ?? null) : null;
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
  "bgb",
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
