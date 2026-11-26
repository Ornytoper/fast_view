import type { Entry } from "./types";

export function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 ** 2) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 ** 3) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
  return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
}

const dateFormat = new Intl.DateTimeFormat("ru-RU", {
  day: "2-digit",
  month: "short",
  year: "numeric",
  hour: "2-digit",
  minute: "2-digit",
});

export function formatDate(ms: number | null): string {
  if (ms === null) return "—";
  return dateFormat.format(new Date(ms));
}

export function describeType(entry: Entry | undefined): string {
  if (!entry) return "—";
  if (entry.isDir) return "Папка";
  if (!entry.ext) return "Файл";
  return entry.ext.toUpperCase();
}

export function parentDir(path: string): string {
  const cut = path.lastIndexOf("/");
  if (cut <= 0) return "/";
  return path.slice(0, cut);
}
