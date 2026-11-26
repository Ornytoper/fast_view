export type Entry = {
  name: string;
  path: string;
  isDir: boolean;
  size: number;
  modifiedMs: number | null;
  ext: string | null;
};

export type PreviewPayload =
  | {
      kind: "text";
      text: string;
      encoding: string;
      truncated: boolean;
      size: number;
      mime: string;
    }
  | { kind: "image"; url: string; mime: string; size: number }
  | {
      kind: "unsupported";
      mime: string;
      binary: boolean;
      size: number;
      reason: string;
    };
