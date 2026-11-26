export type Entry = {
  name: string;
  path: string;
  isDir: boolean;
  size: number;
  modifiedMs: number | null;
  ext: string | null;
};

export type TextPreview = {
  kind: "text";
  text: string;
  encoding: string;
  truncated: boolean;
  size: number;
  mime: string;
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
  | UnsupportedPreview;

export type Bootstrap = {
  dir: string;
  file: string | null;
  openPreview: boolean;
};

export type OpenRequest = {
  path: string;
  openPreview: boolean;
  isDir: boolean;
};

export type PreviewState =
  | { status: "closed" }
  | { status: "loading"; entry: Entry }
  | { status: "open"; entry: Entry; payload: PreviewPayload }
  | { status: "confirm"; entry: Entry; payload: UnsupportedPreview }
  | { status: "error"; entry: Entry; message: string };
