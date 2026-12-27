export type Entry = {
  name: string;
  path: string;
  isDir: boolean;
  size: number;
  modifiedMs: number | null;
  ext: string | null;
  hasSubdirs: boolean;
};

export type TextPreview = {
  kind: "text";
  text: string;
  encoding: string;
  truncated: boolean;
  size: number;
  mime: string;
  /** Маркер бэкенда (например, extracted-text) — локализуется в UI. */
  note?: string;
};

export type ImagePreview = {
  kind: "image";
  url: string;
  mime: string;
  size: number;
};

export type HexPreview = {
  kind: "hex";
  lines: string;
  truncated: boolean;
  size: number;
  bytesRead: number;
  mime: string;
  binary: boolean;
};

export type TablePreview = {
  kind: "table";
  columns: string[];
  rows: string[][];
  truncated: boolean;
  sheet: string | null;
  mime: string;
  size: number;
};

export type ArchiveEntry = {
  name: string;
  size: number;
  isDir: boolean;
};

export type ArchivePreview = {
  kind: "archive";
  format: string;
  entries: ArchiveEntry[];
  truncated: boolean;
  total: number;
  mime: string;
  size: number;
};

export type HtmlPreview = {
  kind: "html";
  url: string;
  mime: string;
  size: number;
};

export type FontPreview = {
  kind: "font";
  url: string;
  mime: string;
  size: number;
};

export type MediaPreview = {
  kind: "media";
  url: string;
  mime: string;
  size: number;
  video: boolean;
  /** Зацикливать ролик (короткие арт-лупы). */
  loop: boolean;
};

export type MediaUnavailableReason =
  | "ffmpeg_missing"
  | "source_too_large"
  | "source_unavailable"
  | "transcode_failed";

export type MediaUnavailablePreview = {
  kind: "mediaUnavailable";
  mime: string;
  size: number;
  reason: MediaUnavailableReason;
};

export type PdfPreview = {
  kind: "pdf";
  url: string;
  mime: string;
  size: number;
};

export type UnsupportedPreview = {
  kind: "unsupported";
  mime: string;
  binary: boolean;
  size: number;
  reason: string;
};

export type PreviewPayload =
  | TextPreview
  | ImagePreview
  | HexPreview
  | TablePreview
  | ArchivePreview
  | HtmlPreview
  | FontPreview
  | MediaPreview
  | MediaUnavailablePreview
  | PdfPreview
  | UnsupportedPreview;

  export type Settings = {
  sortKey: "name" | "size" | "modified";
  sortDesc: boolean;
  showHidden: boolean;
  locale: string;
  iconSize: number;
  lastExtractDir: string;
  hoverAutoplay: boolean;
  lastDir?: string;
  /**
   * Папки, разрешённые для распаковки (подтверждены нативным диалогом);
   * приходят с бэкенда уже расшифрованными.
   */
  allowedExtractDirs?: string[];
  networkFavorites?: NetworkFavorite[];
};

export type ExtractResult = {
  dest: string;
  files: number;
};

export type Bootstrap = {
  dir: string;
  file: string | null;
  openPreview: boolean;
  /** Сетевой URL из CLI/drag&drop: открыть диалог подключения. */
  networkUrl: string | null;
};

/** Логический диск Windows (для селектора в топ-панели). */
export type DriveInfo = {
  letter: string;
  label: string | null;
  kind: string;
};

export type OpenRequest = {
  path: string;
  openPreview: boolean;
  isDir: boolean;
  isNetwork: boolean;
};

export type NetworkCredentials = {
  username?: string;
  domain?: string;
  password?: string;
};

export type MountOptions = {
  readOnly: boolean;
  insecure: boolean;
};

export type MountHandle = {
  id: string;
  url: string;
  mountPoint: string;
  backend: string;
};

export type NetworkShare = {
  name: string;
  url: string;
};

export type NetworkFavorite = {
  id: string;
  displayName: string;
  url: string;
  username?: string;
  domain?: string;
  options: MountOptions;
};

export type DiscoveredService = {
  name: string;
  scheme: string;
  url: string;
};

export type PreviewState =
  | { status: "closed" }
  | { status: "loading"; entry: Entry }
  | { status: "open"; entry: Entry; payload: PreviewPayload }
  | { status: "confirm"; entry: Entry; payload: UnsupportedPreview }
  | { status: "unavailable"; entry: Entry; payload: MediaUnavailablePreview }
  | { status: "error"; entry: Entry; message: string };

/** Модификаторы клика по строке списка. */
export type SelectModifiers = {
  shift: boolean;
  ctrl: boolean;
};

/** Прогресс распаковки архива (событие extract-progress). */
export type ExtractProgress = {
  done_bytes: number;
  total_bytes: number;
  done_files: number;
  total_files: number;
};

/** Состояние модального диалога. */
export type Dialog =
  | {
      kind: "extract";
      entry: Entry;
      result: ExtractResult | null;
      /// Ресурсы Unity3D распаковываются иначе (ассеты, а не файлы архива).
      unity?: boolean;
    }
  | { kind: "extractFolder"; entry: Entry; parent: string }
  | { kind: "rename"; entry: Entry }
  | { kind: "newFolder" }
  | { kind: "delete"; entries: Entry[] };
